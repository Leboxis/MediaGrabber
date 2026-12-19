use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

use serde::Serialize;
use serde_json::{json, Value};
use tokio::sync::{mpsc, Semaphore};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use crate::chunk_engine::{part_path, ChunkEngine, RefreshFn};
use crate::config::AppConfig;
use crate::error::{AppError, AppResult};
use crate::http_client::HttpSession;
use crate::logging::LogManager;
use crate::models::{MediaItem, TaskStatus};
use crate::presets::{chunk_mb_for, has_preset, preset_for};
use crate::sites::{find_extractor, ExtractOptions, SiteExtractor};
use crate::state::StateDB;

pub type EventCb = Arc<dyn Fn(&str, Option<&MediaItem>, Value) + Send + Sync>;

#[derive(Debug, Clone, Default, Serialize)]
pub struct Summary {
    pub found: usize,
    pub downloaded: usize,
    pub skipped: usize,
    pub failed: usize,
    pub bytes_downloaded: u64,
    pub duration_s: f64,
    #[serde(skip)]
    pub failures: Vec<(String, String)>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TrackSnapshot {
    pub key: String,
    pub media_id: String,
    #[serde(rename = "type")]
    pub media_type: String,
    pub title: String,
    pub rel_path: String,
    pub status: String,
    pub bytes: u64,
    pub speed_bps: f64,
    pub total_bytes: Option<u64>,
    pub quality: String,
    pub chunks_done: usize,
    pub chunks_total: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct ManagerSnapshot {
    pub phase: String,
    pub scanning: bool,
    pub active: usize,
    pub done: usize,
    pub failed: usize,
    pub skipped: usize,
    pub planned: usize,
    pub found: usize,
    pub bytes: u64,
    pub speed_bps: f64,
    pub last_error: String,
    pub items: Vec<TrackSnapshot>,
}

struct RateSample {
    since: Instant,
    bytes: u64,
    bps: f64,
}

impl Default for RateSample {
    fn default() -> Self {
        Self {
            since: Instant::now(),
            bytes: 0,
            bps: 0.0,
        }
    }
}

fn refresh_rate(rate: &mut RateSample) {
    let elapsed = rate.since.elapsed().as_secs_f64();
    if elapsed >= 1.0 {
        rate.bps = rate.bytes as f64 / elapsed;
        rate.bytes = 0;
        rate.since = Instant::now();
    }
}

struct RuntimeState {
    items: Vec<MediaItem>,
    index_by_key: HashMap<String, usize>,
    active_indices: Vec<usize>,
    recent_terminal: VecDeque<usize>,
    phase: String,
    active: usize,
    done: usize,
    failed: usize,
    skipped: usize,
    planned: usize,
    bytes: u64,
    scanning: bool,
    speed: RateSample,
    rates: HashMap<String, RateSample>,
    last_err: String,
}

const RECENT_TERMINAL_MAX: usize = 4;

impl Default for RuntimeState {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            index_by_key: HashMap::new(),
            active_indices: Vec::new(),
            recent_terminal: VecDeque::with_capacity(RECENT_TERMINAL_MAX),
            phase: "idle".to_string(),
            active: 0,
            done: 0,
            failed: 0,
            skipped: 0,
            planned: 0,
            bytes: 0,
            scanning: false,
            speed: RateSample::default(),
            rates: HashMap::new(),
            last_err: String::new(),
        }
    }
}

impl RuntimeState {
    fn set_status(&mut self, idx: usize, status: TaskStatus) {
        let Some(item) = self.items.get_mut(idx) else {
            return;
        };
        if item.status == status {
            return;
        }
        item.status = status;
        self.track_status(idx, status);
    }

    fn track_status(&mut self, idx: usize, status: TaskStatus) {
        match status {
            TaskStatus::Downloading => {
                self.recent_terminal.retain(|&i| i != idx);
                if !self.active_indices.contains(&idx) {
                    self.active_indices.push(idx);
                }
            }
            TaskStatus::Done | TaskStatus::Failed | TaskStatus::Skipped => {
                self.active_indices.retain(|&i| i != idx);
                self.recent_terminal.retain(|&i| i != idx);
                self.recent_terminal.push_back(idx);
                while self.recent_terminal.len() > RECENT_TERMINAL_MAX {
                    self.recent_terminal.pop_front();
                }
            }
            TaskStatus::Pending => {
                self.active_indices.retain(|&i| i != idx);
                self.recent_terminal.retain(|&i| i != idx);
            }
        }
    }
}

fn track_snapshot(it: &MediaItem, speed_bps: f64) -> TrackSnapshot {
    let resumed = it.meta_u64("resumed_bytes").unwrap_or(0);
    let combined = resumed.saturating_add(it.downloaded_bytes);
    let shown_bytes = match it.total_bytes {
        Some(tb) if tb > 0 => combined.min(tb),
        _ => combined,
    };
    TrackSnapshot {
        key: it.task_key(),
        media_id: it.media_id.clone(),
        media_type: it.media_type.as_str().to_string(),
        title: if it.title.is_empty() {
            it.filename.clone()
        } else {
            it.title.clone()
        },
        rel_path: it.rel_path(),
        status: it.status.as_str().to_string(),
        bytes: shown_bytes,
        speed_bps,
        total_bytes: it.total_bytes,
        quality: it.meta_str("quality").unwrap_or("").to_string(),
        chunks_done: it.meta_u64("chunks_done").unwrap_or(0) as usize,
        chunks_total: it.meta_u64("chunks_total").unwrap_or(0) as usize,
    }
}

pub struct DownloadManager {
    pub cfg: Mutex<AppConfig>,
    pub base_dir: PathBuf,
    pub data_dir: PathBuf,
    pub state: Arc<StateDB>,
    pub logs: Arc<LogManager>,
    pub session: Arc<HttpSession>,
    runtime: Arc<Mutex<RuntimeState>>,
    on_event: Option<EventCb>,
}

impl DownloadManager {
    pub fn new(
        cfg: AppConfig,
        base_dir: PathBuf,
        data_dir: PathBuf,
        state: Arc<StateDB>,
        logs: Arc<LogManager>,
        on_event: Option<EventCb>,
    ) -> AppResult<Self> {
        let session = Arc::new(HttpSession::new(cfg.clone(), true)?);
        Ok(Self {
            cfg: Mutex::new(cfg),
            base_dir,
            data_dir,
            state,
            logs,
            session,
            runtime: Arc::new(Mutex::new(RuntimeState::default())),
            on_event,
        })
    }

    pub fn set_phase(&self, phase: &str) {
        if let Ok(mut rt) = self.runtime.lock() {
            rt.phase = phase.to_string();
        }
    }

    pub fn set_error(&self, err: &str) {
        if let Ok(mut rt) = self.runtime.lock() {
            rt.phase = "error".to_string();
            rt.last_err = err.to_string();
        }
    }

    pub fn phase(&self) -> String {
        self.runtime
            .lock()
            .map(|rt| rt.phase.clone())
            .unwrap_or_else(|_| "idle".to_string())
    }

    pub fn reset_run(&self) {
        if let Ok(mut rt) = self.runtime.lock() {
            *rt = RuntimeState::default();
        }
    }

    pub fn state_snapshot(&self) -> ManagerSnapshot {
        let mut rt = lock(&self.runtime);
        refresh_rate(&mut rt.speed);
        for rate in rt.rates.values_mut() {
            refresh_rate(rate);
        }

        let items = rt
            .active_indices
            .iter()
            .chain(rt.recent_terminal.iter())
            .filter_map(|&idx| rt.items.get(idx))
            .map(|it| {
                let speed_bps = if it.status == TaskStatus::Downloading {
                    rt.rates
                        .get(&it.task_key())
                        .map(|rate| rate.bps)
                        .unwrap_or(0.0)
                } else {
                    0.0
                };
                track_snapshot(it, speed_bps)
            })
            .collect();

        ManagerSnapshot {
            phase: rt.phase.clone(),
            scanning: rt.scanning,
            active: rt.active,
            done: rt.done,
            failed: rt.failed,
            skipped: rt.skipped,
            planned: rt.planned,
            found: rt.items.len(),
            bytes: rt.bytes,
            speed_bps: rt.speed.bps,
            last_error: rt.last_err.clone(),
            items,
        }
    }

    fn emit(&self, kind: &str, item: Option<&MediaItem>, data: Value) {
        {
            let mut rt = lock(&self.runtime);
            match kind {
                "extract_start" => rt.phase = "scanning".to_string(),
                "extract_done" => {
                    if rt.phase == "scanning" {
                        rt.phase = "ready".to_string();
                    }
                }
                "item_start" => rt.phase = "downloading".to_string(),
                "item_done" => rt.done += 1,
                "item_fail" => {
                    rt.failed += 1;
                    if let Some(e) = data.get("error").and_then(|v| v.as_str()) {
                        rt.last_err = e.to_string();
                    }
                }
                "item_skip" => rt.skipped += 1,
                _ => {}
            }
        }
        if let Some(ref cb) = self.on_event {
            cb(kind, item, data);
        }
    }

    fn apply_presets(&self, extractors: &[Arc<dyn SiteExtractor>]) {
        let mut cfg = lock(&self.cfg);
        let d = &mut cfg.download;
        let (base_t, base_s, base_c) = d.snapshot_base();
        if !d.overrides.contains("max_concurrent_downloads") {
            d.max_concurrent_downloads = base_t;
        }
        if !d.overrides.contains("max_chunks_per_file") {
            d.max_chunks_per_file = base_s;
        }
        if !d.overrides.contains("chunk_size_mb") {
            d.chunk_size_mb = base_c;
        }

        let mut unique_sids = Vec::new();
        for ex in extractors {
            let sid = ex.site_id();
            if has_preset(sid) && !unique_sids.contains(&sid) {
                unique_sids.push(sid);
            }
        }
        if unique_sids.is_empty() {
            return;
        }

        let (transfers, segments, chunk_mb, tag) = if unique_sids.len() == 1 {
            let sid = unique_sids[0];
            let (t, s) = preset_for(sid);
            (t, s, chunk_mb_for(sid, base_c), format!("preset {sid}"))
        } else {
            let t = unique_sids
                .iter()
                .map(|s| preset_for(s).0)
                .min()
                .unwrap_or(base_t);
            let s = unique_sids
                .iter()
                .map(|s| preset_for(s).1)
                .min()
                .unwrap_or(base_s);
            let c = unique_sids
                .iter()
                .map(|s| chunk_mb_for(s, base_c))
                .fold(f64::INFINITY, f64::min);
            (
                t,
                s,
                c,
                format!("preset mixte ({})", unique_sids.join(", ")),
            )
        };

        if !d.overrides.contains("max_concurrent_downloads") {
            d.max_concurrent_downloads = transfers;
        }
        if !d.overrides.contains("max_chunks_per_file") {
            d.max_chunks_per_file = segments;
        }
        if !d.overrides.contains("chunk_size_mb") {
            d.chunk_size_mb = chunk_mb;
        }
        self.logs.log_global(
            "INFO",
            None,
            &format!(
                "{tag} : {} fichiers × {} morceaux × {} Mo",
                d.max_concurrent_downloads, d.max_chunks_per_file, d.chunk_size_mb
            ),
        );
    }

    fn already_present(&self, it: &mut MediaItem) -> Option<String> {
        let dedupe = lock(&self.cfg).storage.dedupe;
        if let Ok(Some(row)) = self.state.get_media(&it.site, &it.media_id) {
            if !row.rel_path.is_empty() {
                let hist = self.base_dir.join(&row.rel_path);
                let hist_name = hist.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if (hist.exists() || part_path(&hist, ".part").exists())
                    && (row.status == "partial" || hist_name == it.filename)
                {
                    it.rel_path_override = row.rel_path.clone();
                }
            }
            if !dedupe {
                return None;
            }
            if row.status == "done" {
                let rel = if row.rel_path.is_empty() {
                    it.rel_path()
                } else {
                    row.rel_path
                };
                if self.base_dir.join(&rel).exists() {
                    return Some(rel);
                }
            }
        }
        if !dedupe {
            return None;
        }
        let dest = self.base_dir.join(it.rel_path());
        if fs::metadata(&dest).is_ok_and(|m| m.len() > 0) {
            return Some(it.rel_path());
        }
        None
    }

    pub async fn collect(
        &self,
        urls: &[String],
        options: &ExtractOptions,
    ) -> AppResult<Vec<MediaItem>> {
        let mut extractors = Vec::new();
        for url in urls {
            let ex = find_extractor(url).ok_or_else(|| {
                AppError::UnsupportedUrl(format!("aucun extracteur ne gère : {url}"))
            })?;
            extractors.push(ex);
        }
        self.apply_presets(&extractors);

        let mut items = Vec::new();
        let mut seen = HashSet::new();
        for (url, extractor) in urls.iter().zip(extractors.iter()) {
            self.emit(
                "extract_start",
                None,
                json!({ "url": url, "site": extractor.site_id() }),
            );
            let res = extractor.extract(url, &self.session, options).await?;
            self.emit(
                "extract_done",
                None,
                json!({
                    "url": url,
                    "found": res.items.len(),
                    "note": res.note,
                    "pages": res.pages_scanned
                }),
            );
            for it in res.items {
                let key = it.task_key();
                if seen.insert(key.clone()) {
                    {
                        let mut rt = lock(&self.runtime);
                        let idx = rt.items.len();
                        rt.index_by_key.insert(key, idx);
                        rt.items.push(it.clone());
                    }
                    items.push(it);
                }
            }
        }
        Ok(items)
    }

    pub async fn download_streaming(
        self: &Arc<Self>,
        urls: Vec<String>,
        options: ExtractOptions,
        limit: Option<usize>,
        cancel: CancellationToken,
    ) -> AppResult<Summary> {
        let t_start = Instant::now();
        {
            let mut rt = lock(&self.runtime);
            rt.bytes = 0;
            rt.scanning = true;
            rt.speed = RateSample::default();
            rt.rates.clear();
            rt.phase = "scanning".to_string();
        }

        let mut extractors = Vec::new();
        for url in &urls {
            let ex = find_extractor(url).ok_or_else(|| {
                AppError::UnsupportedUrl(format!("aucun extracteur ne gère : {url}"))
            })?;
            extractors.push(ex);
        }
        self.apply_presets(&extractors);

        let download_cfg = lock(&self.cfg).download.clone();
        let n_workers = download_cfg.max_concurrent_downloads.max(1);
        let sem = Arc::new(Semaphore::new(n_workers));

        let (tx, mut rx) = mpsc::unbounded_channel::<MediaItem>();
        let seen = Arc::new(Mutex::new(HashSet::<String>::new()));
        let enqueued_count = Arc::new(Mutex::new(0usize));
        let extract_cancel = cancel.child_token();

        let manager_offer = Arc::clone(self);
        let seen_offer = Arc::clone(&seen);
        let enqueued_offer = Arc::clone(&enqueued_count);
        let extract_cancel_offer = extract_cancel.clone();
        let tx_offer = tx.clone();

        let offer_fn: Arc<dyn Fn(Vec<MediaItem>) + Send + Sync> = Arc::new(move |batch| {
            for mut it in batch {
                if let Some(lim) = limit {
                    if *lock(&enqueued_offer) >= lim {
                        extract_cancel_offer.cancel();
                        break;
                    }
                }
                let key = it.task_key();
                {
                    let mut s = lock(&seen_offer);
                    if !s.insert(key.clone()) {
                        continue;
                    }
                }
                {
                    let mut rt = lock(&manager_offer.runtime);
                    let idx = rt.items.len();
                    rt.index_by_key.insert(key.clone(), idx);
                    rt.items.push(it.clone());
                }
                if let Some(rel) = manager_offer.already_present(&mut it) {
                    it.status = TaskStatus::Skipped;
                    {
                        let mut rt = lock(&manager_offer.runtime);
                        if let Some(&idx) = rt.index_by_key.get(&key) {
                            rt.items[idx].rel_path_override = it.rel_path_override.clone();
                            rt.set_status(idx, TaskStatus::Skipped);
                        }
                    }
                    manager_offer.emit("item_skip", Some(&it), json!({ "rel_path": rel }));
                    continue;
                }
                let next_enqueued = {
                    let mut c = lock(&enqueued_offer);
                    *c += 1;
                    *c
                };
                {
                    let mut rt = lock(&manager_offer.runtime);
                    rt.planned = next_enqueued;
                }
                let _ = tx_offer.send(it);
                if let Some(lim) = limit {
                    if next_enqueued >= lim {
                        extract_cancel_offer.cancel();
                        break;
                    }
                }
            }
        });

        let summary_shared = Arc::new(Mutex::new(Summary::default()));

        let prod_mgr = Arc::clone(self);
        let prod_offer = Arc::clone(&offer_fn);
        let prod_cancel = cancel.clone();
        let prod_extract_cancel = extract_cancel.clone();
        let producer = tokio::spawn(async move {
            let mut result: AppResult<()> = Ok(());
            for (url, extractor) in urls.iter().zip(extractors.iter()) {
                if prod_cancel.is_cancelled() {
                    result = Err(AppError::Cancelled);
                    break;
                }
                if prod_extract_cancel.is_cancelled() {
                    break;
                }
                prod_mgr.emit(
                    "extract_start",
                    None,
                    json!({ "url": url, "site": extractor.site_id() }),
                );
                let mut opts = options.clone();
                opts.on_items = Some(Arc::clone(&prod_offer));
                let extract_res = tokio::select! {
                    _ = prod_extract_cancel.cancelled() => {
                        if prod_cancel.is_cancelled() {
                            Err(AppError::Cancelled)
                        } else {
                            break;
                        }
                    }
                    r = extractor.extract(url, &prod_mgr.session, &opts) => r,
                };
                match extract_res {
                    Ok(res) => {
                        let found_n = res.items.len();
                        (prod_offer)(res.items);
                        prod_mgr.emit(
                            "extract_done",
                            None,
                            json!({
                                "url": url,
                                "found": found_n,
                                "note": res.note,
                                "pages": res.pages_scanned
                            }),
                        );
                    }
                    Err(e) => {
                        result = Err(e);
                        break;
                    }
                }
            }
            drop(tx);
            drop(prod_offer);
            result
        });
        drop(offer_fn);

        let mut workers = JoinSet::new();
        let mut started = 0usize;

        while let Some(item) = tokio::select! {
            _ = cancel.cancelled() => None,
            it = rx.recv() => it,
        } {
            let permit = tokio::select! {
                _ = cancel.cancelled() => break,
                p = Arc::clone(&sem).acquire_owned() => match p {
                    Ok(p) => p,
                    Err(_) => break,
                }
            };
            started += 1;
            let total_planned = *lock(&enqueued_count);
            let mgr = Arc::clone(self);
            let sum = Arc::clone(&summary_shared);
            let w_cancel = cancel.clone();
            let dcfg = download_cfg.clone();
            let idx_num = started;

            workers.spawn(async move {
                mgr.download_one(item, idx_num, total_planned, dcfg, permit, sum, w_cancel)
                    .await;
            });
        }

        let prod_join = producer.await;
        {
            let mut rt = lock(&self.runtime);
            rt.scanning = false;
            if rt.phase == "scanning" {
                rt.phase = if rt.active > 0 {
                    "downloading".to_string()
                } else {
                    "ready".to_string()
                };
            }
        }
        let prod_res =
            prod_join.map_err(|e| AppError::Download(format!("panique producteur : {e}")))?;

        while let Some(_joined) = workers.join_next().await {}

        if cancel.is_cancelled() {
            self.set_phase("stopped");
            return Err(AppError::Cancelled);
        }
        prod_res?;

        self.set_phase("finished");
        let mut summary = lock(&summary_shared).clone();
        {
            let rt = lock(&self.runtime);
            summary.found = rt.items.len();
            summary.skipped = rt.skipped;
        }
        summary.duration_s = t_start.elapsed().as_secs_f64();
        Ok(summary)
    }

    #[allow(clippy::too_many_arguments)]
    async fn download_one(
        self: &Arc<Self>,
        mut item: MediaItem,
        index: usize,
        total: usize,
        download_cfg: crate::config::DownloadConfig,
        permit: tokio::sync::OwnedSemaphorePermit,
        summary: Arc<Mutex<Summary>>,
        cancel: CancellationToken,
    ) {
        let task_key = item.task_key();
        let t0 = Instant::now();
        {
            let mut rt = lock(&self.runtime);
            rt.active += 1;
            if let Some(idx) = rt.index_by_key.get(&task_key).copied() {
                rt.set_status(idx, TaskStatus::Downloading);
            }
        }
        item.status = TaskStatus::Downloading;
        self.emit(
            "item_start",
            Some(&item),
            json!({ "index": index, "total": total }),
        );

        let task_log = self.logs.task_logger(&task_key);

        let rt_progress = Arc::clone(&self.runtime);
        let on_progress = Arc::new(move |tk: &str, delta: i64| {
            let mut rt = lock(&rt_progress);
            if delta >= 0 {
                rt.bytes = rt.bytes.saturating_add(delta as u64);
                rt.speed.bytes = rt.speed.bytes.saturating_add(delta as u64);
            } else {
                let rollback = delta.unsigned_abs();
                rt.bytes = rt.bytes.saturating_sub(rollback);
                rt.speed.bytes = rt.speed.bytes.saturating_sub(rollback);
            }
            if let Some(&idx) = rt.index_by_key.get(tk) {
                let cur = rt.items[idx].downloaded_bytes;
                rt.items[idx].downloaded_bytes = if delta >= 0 {
                    cur.saturating_add(delta as u64)
                } else {
                    cur.saturating_sub(delta.unsigned_abs())
                };
                let rate = rt.rates.entry(tk.to_string()).or_default();
                if delta >= 0 {
                    rate.bytes = rate.bytes.saturating_add(delta as u64);
                } else {
                    rate.bytes = rate.bytes.saturating_sub(delta.unsigned_abs());
                }
            }
        });

        let rt_chunk = Arc::clone(&self.runtime);
        let on_chunk = Arc::new(move |tk: &str, done: usize, tot: usize| {
            let mut rt = lock(&rt_chunk);
            if let Some(&idx) = rt.index_by_key.get(tk) {
                rt.items[idx]
                    .metadata
                    .insert("chunks_done".to_string(), json!(done));
                rt.items[idx]
                    .metadata
                    .insert("chunks_total".to_string(), json!(tot));
            }
        });

        let rt_meta = Arc::clone(&self.runtime);
        let on_meta = Arc::new(move |updated: &MediaItem| {
            let mut rt = lock(&rt_meta);
            let tk = updated.task_key();
            if let Some(&idx) = rt.index_by_key.get(&tk) {
                rt.items[idx].title = updated.title.clone();
                rt.items[idx].filename = updated.filename.clone();
                rt.items[idx].subdir = updated.subdir.clone();
                rt.items[idx].rel_path_override = updated.rel_path_override.clone();
                rt.items[idx].total_bytes = updated.total_bytes;
                for (k, v) in &updated.metadata {
                    rt.items[idx].metadata.insert(k.clone(), v.clone());
                }
                if !updated.metadata.contains_key("resumed_bytes") {
                    rt.items[idx].metadata.remove("resumed_bytes");
                }
            }
        });

        let hash_dedupe = lock(&self.cfg).storage.dedupe;
        let engine = ChunkEngine {
            cfg: download_cfg,
            session: Arc::clone(&self.session),
            state: Arc::clone(&self.state),
            base_dir: self.base_dir.clone(),
            fallback_dir: Some(self.data_dir.clone()),
            hash_dedupe,
            on_progress,
            on_chunk,
            on_meta,
        };

        let session_ref = Arc::clone(&self.session);
        let refresh_cb: RefreshFn = Arc::new(move |it: &mut MediaItem| {
            let sess = Arc::clone(&session_ref);
            Box::pin(async move {
                let ex = find_extractor(&it.page_url).ok_or_else(|| {
                    AppError::UnsupportedUrl(format!("plus d'extracteur pour {}", it.page_url))
                })?;
                ex.refresh_item(it, &sess).await
            })
        });

        let permit_slot = Arc::new(Mutex::new(Some(permit)));
        let permit_release = Arc::clone(&permit_slot);
        let on_transfer_done: Box<dyn FnOnce() + Send> = Box::new(move || {
            let _ = lock(&permit_release).take();
        });

        let result = engine
            .download(
                &mut item,
                Some(refresh_cb),
                Some(on_transfer_done),
                cancel,
                &task_log,
            )
            .await;

        let _ = lock(&permit_slot).take();

        match result {
            Ok(dest) => {
                let bytes_dl = {
                    let mut rt = lock(&self.runtime);
                    rt.active = rt.active.saturating_sub(1);
                    match rt.index_by_key.get(&task_key).copied() {
                        Some(idx) => {
                            rt.items[idx].rel_path_override = item.rel_path_override.clone();
                            rt.items[idx].filename = item.filename.clone();
                            rt.items[idx].total_bytes = item.total_bytes;
                            rt.set_status(idx, TaskStatus::Done);
                            rt.items[idx].downloaded_bytes
                        }
                        None => item.downloaded_bytes,
                    }
                };
                item.status = TaskStatus::Done;
                {
                    let mut s = lock(&summary);
                    s.downloaded += 1;
                    s.bytes_downloaded += bytes_dl;
                }
                self.emit(
                    "item_done",
                    Some(&item),
                    json!({
                        "index": index,
                        "total": total,
                        "dest": dest.to_string_lossy(),
                        "duration_s": t0.elapsed().as_secs_f64(),
                        "bytes": bytes_dl,
                    }),
                );
            }
            Err(AppError::DuplicateContent(known)) => {
                {
                    let mut rt = lock(&self.runtime);
                    rt.active = rt.active.saturating_sub(1);
                    rt.planned = rt.planned.saturating_sub(1);
                    if let Some(idx) = rt.index_by_key.get(&task_key).copied() {
                        rt.set_status(idx, TaskStatus::Skipped);
                    }
                }
                item.status = TaskStatus::Skipped;
                task_log.info(&format!("DOUBLON ignoré : {task_key} (déjà en {known})"));
                self.emit(
                    "item_skip",
                    Some(&item),
                    json!({ "index": index, "total": total, "rel_path": known }),
                );
            }
            Err(AppError::Cancelled) => {
                {
                    let mut rt = lock(&self.runtime);
                    rt.active = rt.active.saturating_sub(1);
                    if let Some(idx) = rt.index_by_key.get(&task_key).copied() {
                        rt.set_status(idx, TaskStatus::Pending);
                    }
                }
                task_log.warn(&format!("INTERROMPU : {task_key} (sera repris)"));
            }
            Err(exc) => {
                let err_str = exc.to_string();
                {
                    let mut rt = lock(&self.runtime);
                    rt.active = rt.active.saturating_sub(1);
                    if let Some(idx) = rt.index_by_key.get(&task_key).copied() {
                        rt.set_status(idx, TaskStatus::Failed);
                    }
                }
                item.status = TaskStatus::Failed;
                let _ = self.state.mark_failed(&item.site, &item.media_id, &err_str);
                {
                    let mut s = lock(&summary);
                    s.failed += 1;
                    s.failures.push((task_key.clone(), err_str.clone()));
                }
                task_log.error(&format!("ÉCHEC {task_key} : {err_str}"));
                self.emit(
                    "item_fail",
                    Some(&item),
                    json!({ "index": index, "total": total, "error": err_str }),
                );
            }
        }
    }
}
