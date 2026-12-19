use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::future::Future;
use std::io::SeekFrom;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, OnceLock};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use reqwest::StatusCode;
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncSeekExt, AsyncWriteExt, BufWriter};
use tokio::sync::{Mutex, Semaphore};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use crate::config::DownloadConfig;
use crate::error::{AppError, AppResult};
use crate::hashing::sha256_file;
use crate::http_client::HttpSession;
use crate::logging::TaskLogger;
use crate::models::MediaItem;
use crate::presets::{min_chunk_mb_for, should_segment};
use crate::state::StateDB;
use crate::utils::sanitize_filename;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chunk {
    pub idx: usize,
    pub start: u64,
    pub end: u64,
}

impl Chunk {
    pub fn size(&self) -> u64 {
        self.end - self.start + 1
    }
}

pub fn plan_chunks(total: u64, chunk_size: u64) -> AppResult<Vec<Chunk>> {
    if chunk_size == 0 {
        return Err(AppError::Download(format!(
            "taille de morceau invalide : {chunk_size}"
        )));
    }
    let mut plan = Vec::new();
    let mut pos = 0u64;
    let mut idx = 0usize;
    while pos < total {
        let end = (pos.saturating_add(chunk_size)).min(total) - 1;
        plan.push(Chunk {
            idx,
            start: pos,
            end,
        });
        pos = end + 1;
        idx += 1;
    }
    Ok(plan)
}

pub fn part_path(dest: &Path, suffix: &str) -> PathBuf {
    let mut name = dest
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    name.push(suffix);
    dest.with_file_name(name)
}

fn write_all_at(file: &File, offset: u64, data: &[u8]) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileExt;
        let mut written = 0usize;
        while written < data.len() {
            let n = file.seek_write(&data[written..], offset + written as u64)?;
            if n == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::WriteZero,
                    "write_all_at wrote 0 bytes",
                ));
            }
            written += n;
        }
        Ok(())
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileExt;
        file.write_all_at(data, offset)
    }
}

const FLUSH_THRESHOLD: usize = 1024 * 1024;
const PROGRESS_STEP: u64 = 64 * 1024;

static WRITABLE_DIRS: OnceLock<StdMutex<HashSet<PathBuf>>> = OnceLock::new();
static PROBE_SEQ: AtomicU64 = AtomicU64::new(0);

fn writable_dirs() -> &'static StdMutex<HashSet<PathBuf>> {
    WRITABLE_DIRS.get_or_init(|| StdMutex::new(HashSet::new()))
}

fn probe_dir(parent: &Path) -> std::io::Result<()> {
    let seq = PROBE_SEQ.fetch_add(1, Ordering::Relaxed);
    let probe = parent.join(format!(".mg_probe_{}_{seq}", std::process::id()));
    let res = fs::write(&probe, b"").and_then(|_| fs::remove_file(&probe));
    if res.is_err() {
        let _ = fs::remove_file(&probe);
    }
    res
}

fn ensure_parent_writable(dest: &Path) -> std::io::Result<()> {
    let Some(parent) = dest.parent() else {
        return Ok(());
    };
    fs::create_dir_all(parent)?;
    let Ok(mut dirs) = writable_dirs().lock() else {
        return probe_dir(parent);
    };
    if dirs.contains(parent) {
        return Ok(());
    }
    probe_dir(parent)?;
    dirs.insert(parent.to_path_buf());
    Ok(())
}

async fn flush_chunk_buf(
    file: &Arc<File>,
    offset: u64,
    buf: &mut Vec<u8>,
    room: u64,
) -> AppResult<u64> {
    if buf.is_empty() || room == 0 {
        buf.clear();
        return Ok(0);
    }
    let mut slice = std::mem::replace(buf, Vec::with_capacity(FLUSH_THRESHOLD));
    if slice.len() as u64 > room {
        slice.truncate(room as usize);
    }
    let n = slice.len() as u64;
    if n == 0 {
        return Ok(0);
    }
    let file_clone = Arc::clone(file);
    tokio::task::spawn_blocking(move || write_all_at(&file_clone, offset, &slice))
        .await
        .map_err(|e| AppError::Download(format!("join write_at : {e}")))??;
    Ok(n)
}

pub type RefreshFuture<'a> = Pin<Box<dyn Future<Output = AppResult<String>> + Send + 'a>>;
pub type RefreshFn = Arc<dyn for<'a> Fn(&'a mut MediaItem) -> RefreshFuture<'a> + Send + Sync>;
pub type ProgressCb = Arc<dyn Fn(&str, i64) + Send + Sync>;
pub type ChunkCb = Arc<dyn Fn(&str, usize, usize) + Send + Sync>;
pub type MetaCb = Arc<dyn Fn(&MediaItem) + Send + Sync>;

struct UrlBox {
    url: Option<String>,
    gen: usize,
}

#[derive(Default)]
struct PhaseTimings {
    open_s: f64,
    write_s: f64,
    other_s: f64,
}

pub struct ChunkEngine {
    pub cfg: DownloadConfig,
    pub session: Arc<HttpSession>,
    pub state: Arc<StateDB>,
    pub base_dir: PathBuf,
    pub fallback_dir: Option<PathBuf>,
    pub hash_dedupe: bool,
    pub on_progress: ProgressCb,
    pub on_chunk: ChunkCb,
    pub on_meta: MetaCb,
}

impl ChunkEngine {
    pub async fn download(
        &self,
        item: &mut MediaItem,
        refresh_cb: Option<RefreshFn>,
        on_transfer_done: Option<Box<dyn FnOnce() + Send>>,
        cancel: CancellationToken,
        log: &TaskLogger,
    ) -> AppResult<PathBuf> {
        let task_key = item.task_key();
        let url_box = Arc::new(Mutex::new(UrlBox {
            url: item.url.clone(),
            gen: 0,
        }));
        let refresh_lock = Arc::new(Mutex::new(()));
        let item_shared = Arc::new(Mutex::new(item.clone()));

        if url_box.lock().await.url.is_none() {
            self.fresh_url(&url_box, &refresh_lock, &item_shared, &refresh_cb, log)
                .await?;
            *item = item_shared.lock().await.clone();
            (self.on_meta)(item);
        }

        let declared = item.meta_u64("declared_bytes").filter(|&v| v > 0);
        let from_declared = declared.is_some();
        let (total, accepts_ranges) = if let Some(d) = declared {
            item.total_bytes = Some(d);
            item_shared.lock().await.total_bytes = Some(d);
            (self.on_meta)(item);
            log.info(&format!(
                "fichier={} | taille déjà annoncée par l'API ({d} octets) — sonde évitée",
                item.rel_path()
            ));
            (Some(d), true)
        } else {
            let probe = loop {
                if cancel.is_cancelled() {
                    return Err(AppError::Cancelled);
                }
                let current_url = url_box
                    .lock()
                    .await
                    .url
                    .clone()
                    .ok_or_else(|| AppError::Download("URL directe absente".to_string()))?;
                let referer = item.referer.clone();
                let probe_res = tokio::select! {
                    _ = cancel.cancelled() => return Err(AppError::Cancelled),
                    res = self.session.probe_range(&current_url, &referer) => res,
                };
                match probe_res {
                    Ok(p) => break p,
                    Err(AppError::MediaForbidden(_)) => {
                        log.warn("403 à la sonde -> rafraîchissement du token");
                        item_shared
                            .lock()
                            .await
                            .metadata
                            .insert("last_refresh_error".to_string(), json!("403"));
                        self.fresh_url(&url_box, &refresh_lock, &item_shared, &refresh_cb, log)
                            .await?;
                        *item = item_shared.lock().await.clone();
                        (self.on_meta)(item);
                    }
                    Err(exc) => {
                        if refresh_cb.is_none() {
                            return Err(AppError::Download(format!(
                                "sonde impossible pour {} : {exc}",
                                item.rel_path()
                            )));
                        }
                        let prev = current_url;
                        let next = self
                            .fresh_url(&url_box, &refresh_lock, &item_shared, &refresh_cb, log)
                            .await
                            .map_err(|_| {
                                AppError::Download(format!(
                                    "sonde impossible pour {} : {exc}",
                                    item.rel_path()
                                ))
                            })?;
                        *item = item_shared.lock().await.clone();
                        (self.on_meta)(item);
                        if next.is_empty() || next == prev {
                            return Err(AppError::Download(format!(
                                "sonde impossible pour {} : {exc}",
                                item.rel_path()
                            )));
                        }
                        log.warn(&format!(
                            "sonde échouée ({exc}) -> repli sur une URL alternative"
                        ));
                    }
                }
            };
            item.total_bytes = probe.total_size;
            item_shared.lock().await.total_bytes = probe.total_size;
            (self.on_meta)(item);
            let sz_label = probe
                .total_size
                .map(|n| format!("{n} octets"))
                .unwrap_or_else(|| "inconnue".to_string());
            log.info(&format!(
                "fichier={} | ranges={} | taille={sz_label}",
                item.rel_path(),
                probe.accepts_ranges
            ));
            (probe.total_size, probe.accepts_ranges)
        };

        if let Some(ref u) = url_box.lock().await.url {
            log.debug(&format!("URL directe : {u}"));
        }

        let mut dest = self.base_dir.join(item.rel_path());
        let parent_ok = ensure_parent_writable(&dest);

        if parent_ok.is_err() {
            let flat = sanitize_filename(
                Path::new(&item.rel_path())
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("sans_nom"),
                120,
            );
            item.rel_path_override = flat.clone();
            let root = self.fallback_dir.as_deref().unwrap_or(&self.base_dir);
            let _ = fs::create_dir_all(root);
            dest = root.join(&flat);
            log.warn(&format!(
                "destination inaccessible — écriture de repli : {}",
                dest.display()
            ));
        }

        if let Some(t) = total {
            if t > 0 {
                if let Ok(meta) = fs::metadata(&dest) {
                    if meta.len() == t {
                        log.info(&format!(
                            "déjà complet sur disque ({t} octets) — transfert évité"
                        ));
                        self.finish_direct(item, &dest, Some(t), log)?;
                        if let Some(cb) = on_transfer_done {
                            cb();
                        }
                        return Ok(dest);
                    }
                }
            }
            if t == 0 {
                let _ = File::create(&dest);
                self.finish_direct(item, &dest, Some(0), log)?;
                if let Some(cb) = on_transfer_done {
                    cb();
                }
                return Ok(dest);
            }
        }

        let min_bytes = (min_chunk_mb_for(&item.site, self.cfg.min_size_mb_for_chunks)
            * 1024.0
            * 1024.0) as u64;

        let use_chunks = accepts_ranges
            && total.is_some_and(|t| t >= min_bytes)
            && should_segment(&item.site, item.media_type.as_str());

        if !use_chunks {
            item.metadata.insert("chunks_total".to_string(), json!(1));
            item.metadata.insert("chunks_done".to_string(), json!(0));
            (self.on_chunk)(&task_key, 0, 1);
            return self
                .download_single(
                    item,
                    &url_box,
                    &refresh_lock,
                    &item_shared,
                    &refresh_cb,
                    total,
                    &dest,
                    on_transfer_done,
                    None,
                    from_declared,
                    accepts_ranges,
                    cancel,
                    log,
                )
                .await;
        }

        let total = total.unwrap();
        let chunk_size = self.cfg.chunk_size_bytes();
        let plan = plan_chunks(total, chunk_size)?;
        let part = part_path(&dest, ".part");

        let row = self.state.get_media(&item.site, &item.media_id)?;
        let recorded = if row.is_some() {
            self.state.done_chunks(&item.site, &item.media_id)?
        } else {
            Vec::new()
        };

        let can_resume = row.as_ref().is_some_and(|r| {
            r.total_bytes == Some(total)
                && r.chunk_size == Some(chunk_size)
                && !recorded.is_empty()
                && fs::metadata(&part).is_ok_and(|m| m.len() == total)
        });

        let mut done: HashSet<usize> = if can_resume {
            let set: HashSet<usize> = recorded
                .iter()
                .map(|(idx, _, _)| *idx)
                .filter(|&idx| idx < plan.len())
                .collect();
            log.info(&format!(
                "REPRISE : {}/{} morceaux déjà téléchargés",
                set.len(),
                plan.len()
            ));
            set
        } else {
            let _ = fs::remove_file(&part);
            let f = File::create(&part)?;
            f.set_len(total)?;
            drop(f);
            self.state.clear_chunks(&item.site, &item.media_id)?;
            HashSet::new()
        };

        let initial_done = done.clone();
        if can_resume {
            let resumed: u64 = done.iter().map(|&idx| plan[idx].size()).sum();
            item.metadata
                .insert("resumed_bytes".to_string(), json!(resumed));
        } else {
            item.metadata.remove("resumed_bytes");
        }

        self.state.set_media(
            &item.site,
            &item.media_id,
            "partial",
            &item.page_url,
            &item.rel_path(),
            Some(total),
            Some(chunk_size),
        )?;

        let total_chunks = plan.len();
        item.metadata
            .insert("chunks_total".to_string(), json!(total_chunks));
        item.metadata
            .insert("chunks_done".to_string(), json!(done.len()));
        (self.on_meta)(item);
        (self.on_chunk)(&task_key, done.len(), total_chunks);
        log.info(&format!(
            "{total_chunks} morceaux de {chunk_size} octets | {} à télécharger | {} simultanés max",
            total_chunks - done.len(),
            self.cfg.max_chunks_per_file
        ));

        let phases = Arc::new(Mutex::new(PhaseTimings::default()));
        let mut last_err: Option<String> = None;
        let mut last_failed = false;

        for pass_no in 1..=2 {
            let todo: Vec<Chunk> = plan
                .iter()
                .copied()
                .filter(|c| !done.contains(&c.idx))
                .collect();
            if todo.is_empty() {
                last_err = None;
                break;
            }
            last_err = None;
            last_failed = false;

            let file = Arc::new(OpenOptions::new().read(true).write(true).open(&part)?);
            let sem = Arc::new(Semaphore::new(self.cfg.max_chunks_per_file.max(1)));
            let pass_cancel = cancel.child_token();
            let done_set = Arc::new(Mutex::new(done.clone()));

            log.info(&format!(
                "passage {pass_no}/2 : {} morceau(x) à télécharger",
                todo.len()
            ));

            let mut set = JoinSet::new();
            for chunk in todo {
                let sem = Arc::clone(&sem);
                let file = Arc::clone(&file);
                let url_box = Arc::clone(&url_box);
                let refresh_lock = Arc::clone(&refresh_lock);
                let item_shared = Arc::clone(&item_shared);
                let refresh_cb = refresh_cb.clone();
                let session = Arc::clone(&self.session);
                let state = Arc::clone(&self.state);
                let on_progress = Arc::clone(&self.on_progress);
                let on_chunk = Arc::clone(&self.on_chunk);
                let phases = Arc::clone(&phases);
                let done_set = Arc::clone(&done_set);
                let child_cancel = pass_cancel.clone();
                let log = log.clone();
                let cfg = self.cfg.clone();
                let site = item.site.clone();
                let media_id = item.media_id.clone();
                let referer = item.referer.clone();
                let tk = task_key.clone();

                set.spawn(async move {
                    let _permit = tokio::select! {
                        _ = child_cancel.cancelled() => return Err((chunk.idx, AppError::Cancelled)),
                        p = sem.acquire_owned() => match p {
                            Ok(p) => p,
                            Err(_) => return Err((chunk.idx, AppError::Cancelled)),
                        }
                    };
                    if child_cancel.is_cancelled() {
                        return Err((chunk.idx, AppError::Cancelled));
                    }
                    let res = fetch_chunk_task(
                        &cfg,
                        &session,
                        &state,
                        &site,
                        &media_id,
                        &tk,
                        &referer,
                        chunk,
                        &file,
                        &url_box,
                        &refresh_lock,
                        &item_shared,
                        &refresh_cb,
                        &on_progress,
                        &phases,
                        &child_cancel,
                        &log,
                    )
                    .await;

                    match res {
                        Ok(()) => {
                            let new_done = {
                                let mut g = done_set.lock().await;
                                g.insert(chunk.idx);
                                g.len()
                            };
                            on_chunk(&tk, new_done, total_chunks);
                            Ok(chunk.idx)
                        }
                        Err(e) => Err((chunk.idx, e)),
                    }
                });
            }

            let mut cancelled_by_user = false;
            while let Some(joined) = set.join_next().await {
                match joined {
                    Ok(Ok(idx)) => {
                        done.insert(idx);
                    }
                    Ok(Err((idx, AppError::Cancelled))) => {
                        if cancel.is_cancelled() {
                            cancelled_by_user = true;
                            pass_cancel.cancel();
                        } else if last_err.is_none() {
                            last_err = Some("annulé".to_string());
                            if idx == total_chunks - 1 {
                                last_failed = true;
                            }
                        }
                    }
                    Ok(Err((idx, err))) => {
                        if last_err.is_none() {
                            last_err = Some(err.to_string());
                            if idx == total_chunks - 1 {
                                last_failed = true;
                            }
                        }
                    }
                    Err(join_err) => {
                        if last_err.is_none() {
                            last_err = Some(format!("panique tâche morceau : {join_err}"));
                        }
                    }
                }
            }

            let _ = self.state.flush();
            drop(file);

            if cancelled_by_user || cancel.is_cancelled() {
                return Err(AppError::Cancelled);
            }
            if last_err.is_none() {
                break;
            }
            if from_declared && last_failed {
                break;
            }
            if pass_no == 1 && !done.is_empty() {
                log.warn(&format!(
                    "voie morcelée en échec ({}) -> reprise des {} morceaux manquants",
                    last_err.as_deref().unwrap_or(""),
                    total_chunks - done.len()
                ));
                continue;
            }
            break;
        }

        if let Some(err_msg) = last_err {
            if !done.is_empty() && !(from_declared && last_failed) {
                return Err(AppError::Download(format!(
                    "reprise des morceaux manquants échouée pour {} : {err_msg}",
                    item.rel_path()
                )));
            }
            log.warn(&format!(
                "voie morcelée en échec ({err_msg}) -> repli connexion unique"
            ));
            let added_in_run: u64 = done
                .difference(&initial_done)
                .map(|&idx| plan[idx].size())
                .sum();
            if added_in_run > 0 {
                (self.on_progress)(&task_key, -(added_in_run as i64));
            }
            item.metadata.remove("resumed_bytes");
            let single_part = part_path(&dest, ".single.part");
            let _ = fs::remove_file(&single_part);
            item.metadata.insert("chunks_total".to_string(), json!(1));
            item.metadata.insert("chunks_done".to_string(), json!(0));
            (self.on_meta)(item);
            (self.on_chunk)(&task_key, 0, 1);
            return self
                .download_single(
                    item,
                    &url_box,
                    &refresh_lock,
                    &item_shared,
                    &refresh_cb,
                    Some(total),
                    &dest,
                    on_transfer_done,
                    Some(single_part),
                    from_declared,
                    accepts_ranges,
                    cancel,
                    log,
                )
                .await;
        }

        let size = fs::metadata(&part)?.len();
        if size != total {
            let _ = fs::remove_file(&part);
            return Err(AppError::Download(format!(
                "taille finale {size} != attendue {total}"
            )));
        }

        {
            let ph = phases.lock().await;
            log.info(&format!(
                "phases | ouverture={:.2}s écriture={:.2}s réseau+boucle={:.2}s",
                ph.open_s, ph.write_s, ph.other_s
            ));
        }

        self.finalize(item, &part, &dest, Some(size), log, on_transfer_done, None)
            .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn download_single(
        &self,
        item: &mut MediaItem,
        url_box: &Arc<Mutex<UrlBox>>,
        refresh_lock: &Arc<Mutex<()>>,
        item_shared: &Arc<Mutex<MediaItem>>,
        refresh_cb: &Option<RefreshFn>,
        total: Option<u64>,
        dest: &Path,
        on_transfer_done: Option<Box<dyn FnOnce() + Send>>,
        part_override: Option<PathBuf>,
        from_declared: bool,
        accepts_ranges: bool,
        cancel: CancellationToken,
        log: &TaskLogger,
    ) -> AppResult<PathBuf> {
        let task_key = item.task_key();
        let retries = self.cfg.retries.max(1);
        let base = self.cfg.backoff_base_s.max(1.0);
        let part = part_override.unwrap_or_else(|| part_path(dest, ".part"));
        let mut gen = url_box.lock().await.gen;
        let mut attempt = 0usize;
        let existing = fs::metadata(&part).map(|meta| meta.len()).unwrap_or(0);
        let mut resumed_bytes =
            if accepts_ranges && total.map_or(true, |expected| existing <= expected) {
                existing
            } else {
                0
            };
        let mut reported_bytes = 0u64;
        if resumed_bytes > 0 {
            item.metadata
                .insert("resumed_bytes".to_string(), json!(resumed_bytes));
        } else {
            item.metadata.remove("resumed_bytes");
        }
        (self.on_meta)(item);

        loop {
            if cancel.is_cancelled() {
                return Err(AppError::Cancelled);
            }
            let part_len = fs::metadata(&part).map(|meta| meta.len()).unwrap_or(0);
            if !accepts_ranges || total.is_some_and(|expected| part_len > expected) {
                reset_single_progress(
                    &part,
                    item,
                    &task_key,
                    &mut resumed_bytes,
                    &mut reported_bytes,
                    &self.on_progress,
                    &self.on_meta,
                )?;
            } else {
                sync_single_progress(
                    part_len,
                    item,
                    &task_key,
                    &mut resumed_bytes,
                    &mut reported_bytes,
                    &self.on_progress,
                    &self.on_meta,
                );
            }
            let resume_from = if accepts_ranges {
                fs::metadata(&part).map(|meta| meta.len()).unwrap_or(0)
            } else {
                0
            };
            if resume_from > 0 && total == Some(resume_from) {
                return self
                    .finalize(item, &part, dest, total, log, on_transfer_done, None)
                    .await;
            }

            let current_url = url_box
                .lock()
                .await
                .url
                .clone()
                .ok_or_else(|| AppError::Download("URL directe absente".to_string()))?;

            let mut written = 0u64;
            let t0 = Instant::now();
            let stream_res = tokio::select! {
                _ = cancel.cancelled() => return Err(AppError::Cancelled),
                res = self.session.open_full_stream(&current_url, &item.referer, resume_from) => res,
            };
            let t_open = t0.elapsed().as_secs_f64();

            match stream_res {
                Ok((resp, stream_total)) => {
                    if resume_from > 0 && resp.status() == StatusCode::OK {
                        drop(resp);
                        reset_single_progress(
                            &part,
                            item,
                            &task_key,
                            &mut resumed_bytes,
                            &mut reported_bytes,
                            &self.on_progress,
                            &self.on_meta,
                        )?;
                        continue;
                    }
                    let t1 = Instant::now();
                    let mut t_write = 0.0f64;
                    let mut stream = resp.bytes_stream();
                    let part_file = if resume_from > 0 {
                        let mut file = tokio::fs::OpenOptions::new()
                            .write(true)
                            .open(&part)
                            .await?;
                        file.seek(SeekFrom::Start(resume_from)).await?;
                        file
                    } else {
                        tokio::fs::File::create(&part).await?
                    };
                    let mut writer = BufWriter::with_capacity(256 * 1024, part_file);
                    let mut hasher = (self.hash_dedupe && resume_from == 0).then(Sha256::new);
                    let mut stream_err: Option<AppError> = None;
                    let mut unreported = 0u64;

                    while let Some(chunk_res) = tokio::select! {
                        _ = cancel.cancelled() => {
                            stream_err = Some(AppError::Cancelled);
                            None
                        }
                        next = stream.next() => next,
                    } {
                        match chunk_res {
                            Ok(bytes) => {
                                if let Some(hasher) = hasher.as_mut() {
                                    hasher.update(&bytes);
                                }
                                let tw = Instant::now();
                                let write_res = writer.write_all(&bytes).await;
                                t_write += tw.elapsed().as_secs_f64();
                                if let Err(io_err) = write_res {
                                    stream_err = Some(AppError::Io(io_err));
                                    break;
                                }
                                let n = bytes.len() as u64;
                                written += n;
                                unreported += n;
                                if unreported >= PROGRESS_STEP {
                                    (self.on_progress)(&task_key, unreported as i64);
                                    reported_bytes += unreported;
                                    unreported = 0;
                                }
                            }
                            Err(http_err) => {
                                stream_err = Some(AppError::Http(http_err));
                                break;
                            }
                        }
                    }

                    if let Err(io_err) = writer.flush().await {
                        if stream_err.is_none() {
                            stream_err = Some(AppError::Io(io_err));
                        }
                    }
                    let closed = writer.into_inner().into_std().await;
                    drop(closed);

                    if let Some(err) = stream_err {
                        if matches!(err, AppError::Cancelled) {
                            return Err(AppError::Cancelled);
                        }
                        attempt += 1;
                        if attempt > retries {
                            return Err(AppError::Download(format!(
                                "échec après {retries} tentatives : {err}"
                            )));
                        }
                        log.warn(&format!("tentative {attempt}/{retries} échouée ({err})"));
                        tokio::select! {
                            _ = cancel.cancelled() => return Err(AppError::Cancelled),
                            _ = tokio::time::sleep(Duration::from_secs_f64(base * attempt as f64)) => {}
                        }
                        continue;
                    }

                    if unreported > 0 {
                        (self.on_progress)(&task_key, unreported as i64);
                        reported_bytes += unreported;
                    }

                    let t_rest = (t1.elapsed().as_secs_f64() - t_write).max(0.0);
                    let actual_total = resume_from + written;
                    let expected = if from_declared && stream_total.is_some() {
                        stream_total
                    } else {
                        total
                    };

                    if let Some(exp) = expected {
                        if actual_total != exp {
                            if from_declared && stream_total.is_none() && actual_total > 0 {
                                log.warn(&format!(
                                    "taille écrite {actual_total} != annoncée {} (declared_bytes sans Content-Length)",
                                    total.unwrap_or(0)
                                ));
                                item.total_bytes = Some(actual_total);
                            } else {
                                attempt += 1;
                                if actual_total > exp {
                                    reset_single_progress(
                                        &part,
                                        item,
                                        &task_key,
                                        &mut resumed_bytes,
                                        &mut reported_bytes,
                                        &self.on_progress,
                                        &self.on_meta,
                                    )?;
                                }
                                if attempt > retries {
                                    return Err(AppError::Download(format!(
                                        "taille écrite {actual_total} != attendue {exp}"
                                    )));
                                }
                                log.warn(&format!(
                                    "tentative {attempt}/{retries} incomplète ({actual_total}/{exp})"
                                ));
                                tokio::select! {
                                    _ = cancel.cancelled() => return Err(AppError::Cancelled),
                                    _ = tokio::time::sleep(Duration::from_secs_f64(base * attempt as f64)) => {}
                                }
                                continue;
                            }
                        } else if from_declared && Some(actual_total) != total {
                            item.total_bytes = Some(actual_total);
                        }
                    }

                    log.info(&format!(
                        "flux unique terminé : {actual_total} octets (reprise à {resume_from}) | ouverture={t_open:.2}s écriture={t_write:.2}s réseau={t_rest:.2}s"
                    ));
                    item.metadata.insert("chunks_done".to_string(), json!(1));
                    (self.on_meta)(item);
                    (self.on_chunk)(&task_key, 1, 1);
                    let digest = hasher.map(|hasher| hex::encode(hasher.finalize()));
                    return self
                        .finalize(
                            item,
                            &part,
                            dest,
                            Some(actual_total),
                            log,
                            on_transfer_done,
                            digest,
                        )
                        .await;
                }
                Err(AppError::MediaForbidden(_)) => {
                    log.warn("403 en flux unique -> rafraîchissement du token");
                    item_shared
                        .lock()
                        .await
                        .metadata
                        .insert("last_refresh_error".to_string(), json!("403"));
                    if url_box.lock().await.gen == gen {
                        self.fresh_url(url_box, refresh_lock, item_shared, refresh_cb, log)
                            .await?;
                        *item = item_shared.lock().await.clone();
                        if resumed_bytes > 0 {
                            item.metadata
                                .insert("resumed_bytes".to_string(), json!(resumed_bytes));
                        }
                        (self.on_meta)(item);
                    }
                    gen = url_box.lock().await.gen;
                }
                Err(exc) => {
                    attempt += 1;
                    if attempt > retries {
                        return Err(AppError::Download(format!(
                            "échec après {retries} tentatives : {exc}"
                        )));
                    }
                    log.warn(&format!("tentative {attempt}/{retries} échouée ({exc})"));
                    tokio::select! {
                        _ = cancel.cancelled() => return Err(AppError::Cancelled),
                        _ = tokio::time::sleep(Duration::from_secs_f64(base * attempt as f64)) => {}
                    }
                }
            }
        }
    }

    async fn fresh_url(
        &self,
        url_box: &Arc<Mutex<UrlBox>>,
        refresh_lock: &Arc<Mutex<()>>,
        item_shared: &Arc<Mutex<MediaItem>>,
        refresh_cb: &Option<RefreshFn>,
        log: &TaskLogger,
    ) -> AppResult<String> {
        let _guard = refresh_lock.lock().await;
        let gen = {
            let mut ub = url_box.lock().await;
            ub.gen += 1;
            ub.gen
        };
        if gen > self.cfg.refresh_attempts + 1 {
            let tk = item_shared.lock().await.task_key();
            return Err(AppError::Download(format!(
                "trop de rafraîchissements de token pour {tk}"
            )));
        }
        let cb = refresh_cb
            .as_ref()
            .ok_or_else(|| AppError::Download("aucun callback de rafraîchissement".to_string()))?;
        let mut clone_item = item_shared.lock().await.clone();
        let new_url = cb(&mut clone_item).await?;
        clone_item.url = Some(new_url.clone());
        *item_shared.lock().await = clone_item;
        url_box.lock().await.url = Some(new_url.clone());
        log.info(&format!("URL rafraîchie (génération {gen})"));
        Ok(new_url)
    }

    #[allow(clippy::too_many_arguments)]
    async fn finalize(
        &self,
        item: &mut MediaItem,
        part: &Path,
        dest: &Path,
        total: Option<u64>,
        log: &TaskLogger,
        on_transfer_done: Option<Box<dyn FnOnce() + Send>>,
        precomputed_digest: Option<String>,
    ) -> AppResult<PathBuf> {
        if !part.exists() {
            return Err(AppError::Download(format!(
                "fichier temporaire absent : {}",
                part.display()
            )));
        }

        if let Some(cb) = on_transfer_done {
            cb();
        }

        let digest = if self.hash_dedupe {
            match precomputed_digest {
                Some(d) => {
                    item.metadata.insert("sha256".to_string(), json!(d));
                    Some(d)
                }
                None => {
                    let part_owned = part.to_path_buf();
                    match tokio::task::spawn_blocking(move || sha256_file(&part_owned)).await {
                        Ok(Ok(d)) => {
                            item.metadata.insert("sha256".to_string(), json!(d));
                            Some(d)
                        }
                        Ok(Err(exc)) => {
                            log.warn(&format!("hachage impossible ({exc})"));
                            None
                        }
                        Err(exc) => {
                            log.warn(&format!("tâche hachage échouée ({exc})"));
                            None
                        }
                    }
                }
            }
        } else {
            None
        };

        if let Some(ref d) = digest {
            let state_ref = Arc::clone(&self.state);
            let d_owned = d.clone();
            let known_opt = tokio::task::spawn_blocking(move || state_ref.has_hash(&d_owned))
                .await
                .map_err(|e| AppError::Download(format!("join has_hash : {e}")))??;
            if let Some(known) = known_opt {
                if known != item.rel_path() && self.base_dir.join(&known).exists() {
                    let _ = fs::remove_file(part);
                    let chunked_part = part_path(dest, ".part");
                    if chunked_part != part {
                        let _ = fs::remove_file(&chunked_part);
                    }
                    let state_ref = Arc::clone(&self.state);
                    let site = item.site.clone();
                    let media_id = item.media_id.clone();
                    let known_clone = known.clone();
                    tokio::task::spawn_blocking(move || -> AppResult<()> {
                        state_ref.clear_chunks(&site, &media_id)?;
                        state_ref.mark_done(&site, &media_id, &known_clone, total)?;
                        Ok(())
                    })
                    .await
                    .map_err(|e| AppError::Download(format!("join mark_done : {e}")))??;
                    log.info(&format!("DOUBLON : contenu déjà présent dans {known}"));
                    return Err(AppError::DuplicateContent(known));
                }
            }
        }

        if let Err(exc) = atomic_replace(part, dest) {
            return Err(AppError::Download(format!(
                "renommage impossible vers {} : {exc}",
                dest.display()
            )));
        }

        let chunked_part = part_path(dest, ".part");
        if chunked_part != part {
            let _ = fs::remove_file(&chunked_part);
        }

        let rel_path = item.rel_path();
        let meta_len = digest
            .as_ref()
            .and_then(|_| fs::metadata(dest).ok().map(|m| m.len()));
        let state_ref = Arc::clone(&self.state);
        let site = item.site.clone();
        let media_id = item.media_id.clone();
        let rel_for_db = rel_path.clone();
        let digest_for_db = digest.clone();
        tokio::task::spawn_blocking(move || -> AppResult<()> {
            if let (Some(d), Some(len)) = (digest_for_db.as_ref(), meta_len) {
                let _ = state_ref.add_hash(d, &rel_for_db, len);
            }
            state_ref.clear_chunks(&site, &media_id)?;
            state_ref.mark_done(&site, &media_id, &rel_for_db, total)?;
            Ok(())
        })
        .await
        .map_err(|e| AppError::Download(format!("join finalize_db : {e}")))??;
        log.success(&format!(
            "TERMINÉ : {rel_path} ({} octets)",
            total.unwrap_or(0)
        ));
        Ok(dest.to_path_buf())
    }

    fn finish_direct(
        &self,
        item: &MediaItem,
        dest: &Path,
        total: Option<u64>,
        log: &TaskLogger,
    ) -> AppResult<()> {
        let _ = fs::remove_file(part_path(dest, ".part"));
        let _ = fs::remove_file(part_path(dest, ".single.part"));
        self.state.clear_chunks(&item.site, &item.media_id)?;
        self.state
            .mark_done(&item.site, &item.media_id, &item.rel_path(), total)?;
        log.success(&format!(
            "TERMINÉ : {} ({} octets)",
            item.rel_path(),
            total.unwrap_or(0)
        ));
        Ok(())
    }
}

fn sync_single_progress(
    part_len: u64,
    item: &mut MediaItem,
    task_key: &str,
    resumed_bytes: &mut u64,
    reported_bytes: &mut u64,
    on_progress: &ProgressCb,
    on_meta: &MetaCb,
) {
    let retained_new = part_len.saturating_sub(*resumed_bytes);
    if retained_new != *reported_bytes {
        let delta = if retained_new >= *reported_bytes {
            (retained_new - *reported_bytes) as i64
        } else {
            -((*reported_bytes - retained_new) as i64)
        };
        (on_progress)(task_key, delta);
        *reported_bytes = retained_new;
    }
    if part_len < *resumed_bytes {
        *resumed_bytes = part_len;
        item.metadata
            .insert("resumed_bytes".to_string(), json!(part_len));
        (on_meta)(item);
    }
}

fn reset_single_progress(
    part: &Path,
    item: &mut MediaItem,
    task_key: &str,
    resumed_bytes: &mut u64,
    reported_bytes: &mut u64,
    on_progress: &ProgressCb,
    on_meta: &MetaCb,
) -> AppResult<()> {
    std::fs::File::create(part)?;
    if *reported_bytes > 0 {
        (on_progress)(task_key, -(*reported_bytes as i64));
        *reported_bytes = 0;
    }
    if *resumed_bytes > 0 || item.meta_u64("resumed_bytes").is_some() {
        *resumed_bytes = 0;
        item.metadata.remove("resumed_bytes");
        (on_meta)(item);
    }
    Ok(())
}

fn atomic_replace(from: &Path, to: &Path) -> std::io::Result<()> {
    match fs::rename(from, to) {
        Ok(()) => Ok(()),
        Err(_err) if to.exists() => {
            let backup = part_path(to, ".bak");
            let _ = fs::remove_file(&backup);
            fs::rename(to, &backup)?;
            match fs::rename(from, to) {
                Ok(()) => {
                    let _ = fs::remove_file(&backup);
                    Ok(())
                }
                Err(rename_err) => {
                    let _ = fs::rename(&backup, to);
                    Err(rename_err)
                }
            }
        }
        Err(err) => Err(err),
    }
}

#[allow(clippy::too_many_arguments)]
async fn fetch_chunk_task(
    cfg: &DownloadConfig,
    session: &Arc<HttpSession>,
    state: &Arc<StateDB>,
    site: &str,
    media_id: &str,
    task_key: &str,
    referer: &str,
    chunk: Chunk,
    file: &Arc<File>,
    url_box: &Arc<Mutex<UrlBox>>,
    refresh_lock: &Arc<Mutex<()>>,
    item_shared: &Arc<Mutex<MediaItem>>,
    refresh_cb: &Option<RefreshFn>,
    on_progress: &ProgressCb,
    phases: &Arc<Mutex<PhaseTimings>>,
    cancel: &CancellationToken,
    log: &TaskLogger,
) -> AppResult<()> {
    let retries = cfg.retries.max(1);
    let base = cfg.backoff_base_s.max(1.0);
    let mut gen = url_box.lock().await.gen;
    let mut attempt = 0usize;

    loop {
        if cancel.is_cancelled() {
            return Err(AppError::Cancelled);
        }
        let current_url = url_box
            .lock()
            .await
            .url
            .clone()
            .ok_or_else(|| AppError::Download("URL directe absente".to_string()))?;

        let mut written = 0u64;
        let t0 = Instant::now();
        let open_res = tokio::select! {
            _ = cancel.cancelled() => return Err(AppError::Cancelled),
            res = session.open_range_stream(&current_url, referer, chunk.start, chunk.end) => res,
        };
        let t_open = t0.elapsed().as_secs_f64();

        match open_res {
            Ok(resp) => {
                let mut stream = resp.bytes_stream();
                let t1 = Instant::now();
                let mut stream_err: Option<AppError> = None;
                let mut buf = Vec::with_capacity(FLUSH_THRESHOLD + PROGRESS_STEP as usize);
                let mut flushed = 0u64;
                let mut reported = 0u64;
                let mut unreported = 0u64;
                let mut write_s = 0.0f64;

                while let Some(part_res) = tokio::select! {
                    _ = cancel.cancelled() => {
                        stream_err = Some(AppError::Cancelled);
                        None
                    }
                    next = stream.next() => next,
                } {
                    match part_res {
                        Ok(bytes) => {
                            buf.extend_from_slice(&bytes);
                            let n = bytes.len() as u64;
                            written += n;
                            unreported += n;
                            if unreported >= PROGRESS_STEP {
                                on_progress(task_key, unreported as i64);
                                reported += unreported;
                                unreported = 0;
                            }
                            if buf.len() >= FLUSH_THRESHOLD {
                                let tw = Instant::now();
                                let room = chunk.size().saturating_sub(flushed);
                                match flush_chunk_buf(file, chunk.start + flushed, &mut buf, room)
                                    .await
                                {
                                    Ok(n) => {
                                        flushed += n;
                                        write_s += tw.elapsed().as_secs_f64();
                                    }
                                    Err(err) => {
                                        stream_err = Some(err);
                                        break;
                                    }
                                }
                            }
                        }
                        Err(e) => {
                            stream_err = Some(AppError::Http(e));
                            break;
                        }
                    }
                }

                if stream_err.is_none() && !buf.is_empty() {
                    let tw = Instant::now();
                    let room = chunk.size().saturating_sub(flushed);
                    match flush_chunk_buf(file, chunk.start + flushed, &mut buf, room).await {
                        Ok(_) => write_s += tw.elapsed().as_secs_f64(),
                        Err(err) => stream_err = Some(err),
                    }
                }

                if let Some(err) = stream_err {
                    if reported > 0 {
                        on_progress(task_key, -(reported as i64));
                    }
                    if matches!(err, AppError::Cancelled) {
                        return Err(AppError::Cancelled);
                    }
                    attempt += 1;
                    if attempt > retries {
                        return Err(AppError::Download(format!(
                            "morceau {} échoué après {retries} tentatives : {err}",
                            chunk.idx
                        )));
                    }
                    log.warn(&format!(
                        "morceau {} : tentative {attempt}/{retries} échouée ({err})",
                        chunk.idx
                    ));
                    tokio::select! {
                        _ = cancel.cancelled() => return Err(AppError::Cancelled),
                        _ = tokio::time::sleep(Duration::from_secs_f64(base * attempt as f64)) => {}
                    }
                    continue;
                }

                if unreported > 0 {
                    on_progress(task_key, unreported as i64);
                    reported += unreported;
                }

                if written != chunk.size() {
                    if reported > 0 {
                        on_progress(task_key, -(reported as i64));
                    }
                    attempt += 1;
                    if attempt > retries {
                        return Err(AppError::Download(format!(
                            "morceau {} incomplet ({written}/{} octets)",
                            chunk.idx,
                            chunk.size()
                        )));
                    }
                    log.warn(&format!(
                        "morceau {} : incomplet ({written}/{}), tentative {attempt}/{retries}",
                        chunk.idx,
                        chunk.size()
                    ));
                    tokio::select! {
                        _ = cancel.cancelled() => return Err(AppError::Cancelled),
                        _ = tokio::time::sleep(Duration::from_secs_f64(base * attempt as f64)) => {}
                    }
                    continue;
                }

                let t_write = write_s;
                let t_other = (t1.elapsed().as_secs_f64() - t_write).max(0.0);

                {
                    let mut ph = phases.lock().await;
                    ph.open_s += t_open;
                    ph.write_s += t_write;
                    ph.other_s += t_other;
                }

                let state_ref = Arc::clone(state);
                let site_owned = site.to_string();
                let media_id_owned = media_id.to_string();
                tokio::task::spawn_blocking(move || {
                    state_ref.mark_chunk(
                        &site_owned,
                        &media_id_owned,
                        chunk.idx,
                        chunk.start,
                        chunk.end,
                    )
                })
                .await
                .map_err(|e| AppError::Download(format!("join mark_chunk : {e}")))??;
                return Ok(());
            }
            Err(AppError::MediaForbidden(_)) => {
                log.warn(&format!(
                    "morceau {} : 403 -> rafraîchissement du token",
                    chunk.idx
                ));
                let _guard = refresh_lock.lock().await;
                if url_box.lock().await.gen == gen {
                    let next_gen = {
                        let mut ub = url_box.lock().await;
                        ub.gen += 1;
                        ub.gen
                    };
                    if next_gen > cfg.refresh_attempts + 1 {
                        return Err(AppError::Download(format!(
                            "trop de rafraîchissements de token pour {task_key}"
                        )));
                    }
                    let cb = refresh_cb.as_ref().ok_or_else(|| {
                        AppError::Download("aucun callback de rafraîchissement".to_string())
                    })?;
                    let mut clone_item = item_shared.lock().await.clone();
                    clone_item
                        .metadata
                        .insert("last_refresh_error".to_string(), json!("403"));
                    let new_url = cb(&mut clone_item).await?;
                    clone_item.url = Some(new_url.clone());
                    *item_shared.lock().await = clone_item;
                    url_box.lock().await.url = Some(new_url);
                    log.info(&format!("URL rafraîchie (génération {next_gen})"));
                }
                gen = url_box.lock().await.gen;
            }
            Err(exc) => {
                attempt += 1;
                if attempt > retries {
                    return Err(AppError::Download(format!(
                        "morceau {} échoué après {retries} tentatives : {exc}",
                        chunk.idx
                    )));
                }
                log.warn(&format!(
                    "morceau {} : tentative {attempt}/{retries} échouée ({exc})",
                    chunk.idx
                ));
                tokio::select! {
                    _ = cancel.cancelled() => return Err(AppError::Cancelled),
                    _ = tokio::time::sleep(Duration::from_secs_f64(base * attempt as f64)) => {}
                }
            }
        }
    }
}
