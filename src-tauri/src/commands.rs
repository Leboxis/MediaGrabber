use std::collections::{HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use chrono::Local;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_notification::NotificationExt;
use tokio_util::sync::CancellationToken;

use crate::config::AppConfig;
use crate::error::AppError;
use crate::logging::LogManager;
use crate::manager::{DownloadManager, EventCb, ManagerSnapshot, Summary, TrackSnapshot};
use crate::models::MediaItem;
use crate::presets::{clamp_segments, clamp_transfers};
use crate::sites::{find_extractor, ExtractOptions};
use crate::state::StateDB;
use crate::user_settings;
use crate::utils::sanitize_url;

pub const STATE_EVENT: &str = "grabber://state";
pub const TELEMETRY_EVENT: &str = "grabber://telemetry";
pub const TRAY_ID: &str = "main-tray";

const LOG_CAPACITY: usize = 200;
const TELEMETRY_TICK_US: u64 = 50_000;
const IDLE_POLL_MS: u64 = 100;
const MAX_CHUNK_MB: f64 = 1024.0;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/* ------------------------------------------------------------------ contrats */

#[derive(Debug, Clone, Serialize)]
pub struct LogEntry {
    pub id: u64,
    pub t: String,
    pub kind: String,
    pub item: String,
    pub data: Value,
}

#[derive(Debug, Clone, Serialize)]
pub struct RunSummary {
    pub downloaded: usize,
    pub skipped: usize,
    pub failed: usize,
    pub bytes: u64,
    pub duration_s: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ConfigSnapshot {
    pub max_concurrent_downloads: usize,
    pub chunk_size_mb: f64,
    pub max_chunks_per_file: usize,
    pub dest: String,
    pub dest_warning: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TelemetrySnapshot {
    pub running: bool,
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
    pub items: Vec<TrackSnapshot>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AppStateSnapshot {
    pub running: bool,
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
    pub log: Vec<LogEntry>,
    pub summary: Option<RunSummary>,
    pub config: ConfigSnapshot,
}

#[derive(Debug, Clone, Deserialize)]
pub struct StartRequest {
    #[serde(default)]
    pub urls: Vec<String>,
    #[serde(default)]
    pub limit: Option<usize>,
    #[serde(default = "default_true")]
    pub videos: bool,
    #[serde(default = "default_true")]
    pub albums: bool,
    #[serde(default)]
    pub config: Option<ConfigUpdate>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize)]
pub struct StartResponse {
    pub started: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct StopResponse {
    pub stopping: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct ConfigUpdate {
    #[serde(default)]
    pub max_concurrent_downloads: Option<usize>,
    #[serde(default)]
    pub chunk_size_mb: Option<f64>,
    #[serde(default)]
    pub max_chunks_per_file: Option<usize>,
    #[serde(default)]
    pub locked: Option<bool>,
    #[serde(default)]
    pub overrides: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DestResponse {
    pub dest: String,
    pub warning: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct OpenFolderResponse {
    pub opened: String,
}

/* ------------------------------------------------------------------ état partagé */

pub struct AppBackend {
    pub data_dir: PathBuf,
    pub cfg: Mutex<AppConfig>,
    pub dest: Mutex<PathBuf>,
    pub manager: Mutex<Option<Arc<DownloadManager>>>,
    pub running: Mutex<bool>,
    pub cancel_token: Mutex<Option<CancellationToken>>,
    pub log: Mutex<VecDeque<LogEntry>>,
    next_log_id: Mutex<u64>,
    pub summary: Mutex<Option<RunSummary>>,
    pub last_error: Mutex<String>,
    pub phase: Mutex<String>,
    dest_warning: Mutex<Option<String>>,
    state: Arc<StateDB>,
    logs: Arc<LogManager>,
}

impl AppBackend {
    pub fn new() -> Self {
        let data_dir = user_settings::settings_dir();
        let _ = fs::create_dir_all(&data_dir);
        let cfg = AppConfig::load(Some(&resolve_config_path(&data_dir)));

        let mut dest_warning = None;
        let dest = user_settings::get_dest()
            .unwrap_or_else(|| resolve_relative_dir(&data_dir, cfg.storage.base_dir.trim()));
        if let Err(err) = fs::create_dir_all(&dest) {
            dest_warning = Some(format!("dossier de destination inaccessible : {err}"));
        }

        let mut last_error = String::new();
        let db_path = data_dir.join(".grabber").join("state.db");
        let state = match StateDB::open(&db_path) {
            Ok(db) => db,
            Err(err) => {
                last_error = format!(
                    "base d'état indisponible ({err}) : reprise et dédoublonnage limités à cette session"
                );
                StateDB::open_in_memory().expect("ouverture SQLite en mémoire")
            }
        };

        let logs = LogManager::new(&cfg.log, &data_dir);

        Self {
            data_dir,
            cfg: Mutex::new(cfg),
            dest: Mutex::new(dest),
            manager: Mutex::new(None),
            running: Mutex::new(false),
            cancel_token: Mutex::new(None),
            log: Mutex::new(VecDeque::with_capacity(LOG_CAPACITY)),
            next_log_id: Mutex::new(0),
            summary: Mutex::new(None),
            last_error: Mutex::new(last_error),
            phase: Mutex::new("idle".to_string()),
            dest_warning: Mutex::new(dest_warning),
            state: Arc::new(state),
            logs,
        }
    }

    pub fn is_running(&self) -> bool {
        *lock(&self.running)
    }

    pub fn cancel_active(&self) -> bool {
        if self.is_running() {
            if let Some(token) = lock(&self.cancel_token).as_ref() {
                token.cancel();
                return true;
            }
        }
        false
    }

    pub fn flush(&self) {
        let _ = self.state.flush();
        self.logs.flush();
    }

    pub fn open_destination_folder(&self) -> Result<String, String> {
        let path = lock(&self.dest).clone();
        fs::create_dir_all(&path)
            .map_err(|err| format!("création du dossier impossible : {err}"))?;
        spawn_folder(&path).map_err(|err| format!("ouverture impossible : {err}"))?;
        Ok(path.to_string_lossy().into_owned())
    }

    fn config_snapshot(&self) -> ConfigSnapshot {
        let (downloads, chunk_mb, chunks) = {
            let cfg = lock(&self.cfg);
            (
                cfg.download.max_concurrent_downloads,
                cfg.download.chunk_size_mb,
                cfg.download.max_chunks_per_file,
            )
        };
        ConfigSnapshot {
            max_concurrent_downloads: downloads,
            chunk_size_mb: chunk_mb,
            max_chunks_per_file: chunks,
            dest: lock(&self.dest).to_string_lossy().into_owned(),
            dest_warning: lock(&self.dest_warning).clone(),
        }
    }

    pub fn snapshot(&self) -> AppStateSnapshot {
        let running = self.is_running();
        let manager = lock(&self.manager).clone();
        let manager_snap: Option<ManagerSnapshot> =
            manager.as_ref().map(|mgr| mgr.state_snapshot());

        let phase = {
            let from_manager = manager_snap
                .as_ref()
                .map(|snap| snap.phase.clone())
                .unwrap_or_else(|| "idle".to_string());
            if from_manager == "idle" {
                lock(&self.phase).clone()
            } else {
                from_manager
            }
        };

        let last_error = {
            let manager_err = manager_snap
                .as_ref()
                .map(|snap| snap.last_error.clone())
                .unwrap_or_default();
            if manager_err.is_empty() {
                lock(&self.last_error).clone()
            } else {
                manager_err
            }
        };

        AppStateSnapshot {
            running,
            phase,
            scanning: manager_snap.as_ref().map(|s| s.scanning).unwrap_or(false),
            active: manager_snap.as_ref().map(|s| s.active).unwrap_or(0),
            done: manager_snap.as_ref().map(|s| s.done).unwrap_or(0),
            failed: manager_snap.as_ref().map(|s| s.failed).unwrap_or(0),
            skipped: manager_snap.as_ref().map(|s| s.skipped).unwrap_or(0),
            planned: manager_snap.as_ref().map(|s| s.planned).unwrap_or(0),
            found: manager_snap.as_ref().map(|s| s.found).unwrap_or(0),
            bytes: manager_snap.as_ref().map(|s| s.bytes).unwrap_or(0),
            speed_bps: manager_snap.as_ref().map(|s| s.speed_bps).unwrap_or(0.0),
            last_error,
            items: manager_snap
                .as_ref()
                .map(|s| s.items.clone())
                .unwrap_or_default(),
            log: lock(&self.log).iter().cloned().collect(),
            summary: lock(&self.summary).clone(),
            config: self.config_snapshot(),
        }
    }

    pub fn emit(&self, app: &AppHandle) {
        let _ = app.emit(STATE_EVENT, self.snapshot());
    }

    pub fn telemetry_snapshot(&self) -> Option<TelemetrySnapshot> {
        let running = self.is_running();
        if !running {
            return None;
        }
        let manager = lock(&self.manager).clone()?;
        let snap = manager.state_snapshot();
        let phase = if snap.phase == "idle" {
            lock(&self.phase).clone()
        } else {
            snap.phase
        };
        Some(TelemetrySnapshot {
            running,
            phase,
            scanning: snap.scanning,
            active: snap.active,
            done: snap.done,
            failed: snap.failed,
            skipped: snap.skipped,
            planned: snap.planned,
            found: snap.found,
            bytes: snap.bytes,
            speed_bps: snap.speed_bps,
            items: snap.items,
        })
    }

    fn push_log(&self, kind: &str, item: &str, data: Value) {
        let entry = LogEntry {
            id: {
                let mut next = lock(&self.next_log_id);
                *next += 1;
                *next
            },
            t: Local::now().format("%H:%M:%S").to_string(),
            kind: kind.to_string(),
            item: item.to_string(),
            data,
        };
        let mut log = lock(&self.log);
        while log.len() >= LOG_CAPACITY {
            log.pop_front();
        }
        log.push_back(entry);
    }

    fn record_event(&self, app: &AppHandle, kind: &str, item: Option<&MediaItem>, data: Value) {
        let clean = clean_event_data(data);
        if matches!(
            kind,
            "extract_done" | "item_done" | "item_fail" | "item_skip"
        ) {
            let rel_path = item.map(|it| it.rel_path()).unwrap_or_default();
            self.push_log(kind, &rel_path, clean);
        }
        self.emit(app);
    }

    fn apply_config_update(&self, update: &ConfigUpdate, mark_override: bool) {
        let mut cfg = lock(&self.cfg);
        let download = &mut cfg.download;

        if update.locked == Some(true) {
            download.overrides.clear();
        }

        let explicit: Option<HashSet<String>> = update
            .overrides
            .as_ref()
            .map(|keys| keys.iter().cloned().collect());

        if let Some(raw) = update.max_concurrent_downloads {
            let value = clamp_transfers(raw);
            if let Some(ref keys) = explicit {
                if keys.contains("max_concurrent_downloads") {
                    download.override_downloads(value);
                }
            } else if update.locked == Some(true) {
                download.max_concurrent_downloads = value;
            } else if mark_override {
                download.override_downloads(value);
            } else {
                download.max_concurrent_downloads = value;
            }
        }

        if let Some(raw) = update.max_chunks_per_file {
            let value = clamp_segments(raw);
            if let Some(ref keys) = explicit {
                if keys.contains("max_chunks_per_file") {
                    download.override_chunks_per_file(value);
                }
            } else if update.locked == Some(true) {
                download.max_chunks_per_file = value;
            } else if mark_override {
                download.override_chunks_per_file(value);
            } else {
                download.max_chunks_per_file = value;
            }
        }

        if let Some(raw) = update.chunk_size_mb {
            if raw.is_finite() {
                let value = raw.clamp(1.0, MAX_CHUNK_MB);
                if let Some(ref keys) = explicit {
                    if keys.contains("chunk_size_mb") {
                        download.override_chunk_size_mb(value);
                    }
                } else if update.locked == Some(true) {
                    download.chunk_size_mb = value;
                } else if mark_override {
                    download.override_chunk_size_mb(value);
                } else {
                    download.chunk_size_mb = value;
                }
            }
        }
    }

    fn reset_for_new_run(&self) {
        *lock(&self.summary) = None;
        *lock(&self.last_error) = String::new();
        *lock(&self.phase) = "scanning".to_string();
        lock(&self.log).clear();
    }

    fn finish_run(&self, app: &AppHandle, result: Result<Summary, AppError>) {
        let notification = match result {
            Ok(summary) => {
                let body = format!(
                    "{} téléchargé(s) · {} déjà présent(s) · {} échec(s) ({})",
                    summary.downloaded,
                    summary.skipped,
                    summary.failed,
                    format_bytes_fr(summary.bytes_downloaded),
                );
                *lock(&self.summary) = Some(RunSummary {
                    downloaded: summary.downloaded,
                    skipped: summary.skipped,
                    failed: summary.failed,
                    bytes: summary.bytes_downloaded,
                    duration_s: summary.duration_s,
                });
                *lock(&self.phase) = "finished".to_string();
                Some(("Media Grabber — Transfert terminé", body))
            }
            Err(AppError::Cancelled) => {
                *lock(&self.phase) = "stopped".to_string();
                if let Some(mgr) = lock(&self.manager).clone() {
                    mgr.set_phase("stopped");
                }
                None
            }
            Err(err) => {
                let message = err.to_string();
                *lock(&self.last_error) = message.clone();
                *lock(&self.phase) = "error".to_string();
                self.push_log("error", "", json!({ "error": message }));
                if let Some(mgr) = lock(&self.manager).clone() {
                    mgr.set_error(&message);
                }
                let short: String = message.chars().take(200).collect();
                Some(("Media Grabber — Échec du transfert", short))
            }
        };
        {
            let mut running = lock(&self.running);
            *lock(&self.cancel_token) = None;
            *running = false;
        }
        set_tray_tooltip(app, "Media Grabber");
        self.emit(app);
        if let Some((title, body)) = notification {
            let _ = app.notification().builder().title(title).body(body).show();
        }
    }

    fn start(self: &Arc<Self>, app: AppHandle, req: StartRequest) -> Result<StartResponse, String> {
        let urls: Vec<String> = req
            .urls
            .iter()
            .map(|url| url.trim().to_string())
            .filter(|url| !url.is_empty())
            .collect();
        if urls.is_empty() {
            return Err("au moins une URL est requise".to_string());
        }

        {
            let mut running = lock(&self.running);
            if *running {
                return Err("un téléchargement est déjà en cours".to_string());
            }
            *running = true;
        }

        let cancel = CancellationToken::new();
        *lock(&self.cancel_token) = Some(cancel.clone());

        self.reset_for_new_run();
        *lock(&self.manager) = None;

        for url in &urls {
            if find_extractor(url).is_none() {
                let message = format!("aucun extracteur ne gère : {url}");
                *lock(&self.running) = false;
                *lock(&self.cancel_token) = None;
                *lock(&self.phase) = "error".to_string();
                *lock(&self.last_error) = message.clone();
                self.push_log("error", "", json!({ "error": message }));
                self.emit(&app);
                return Err(message);
            }
        }

        if let Some(update) = req.config.as_ref() {
            self.apply_config_update(update, true);
        }

        let cfg = lock(&self.cfg).clone();
        let dest = lock(&self.dest).clone();
        if let Err(err) = fs::create_dir_all(&dest) {
            *lock(&self.running) = false;
            *lock(&self.cancel_token) = None;
            let message = format!("dossier de destination inaccessible : {err}");
            *lock(&self.phase) = "error".to_string();
            *lock(&self.last_error) = message.clone();
            self.push_log("error", "", json!({ "error": message }));
            self.emit(&app);
            return Err(message);
        }

        let on_event: EventCb = {
            let weak = Arc::downgrade(self);
            let handle = app.clone();
            Arc::new(move |kind: &str, item: Option<&MediaItem>, data: Value| {
                if let Some(backend) = weak.upgrade() {
                    backend.record_event(&handle, kind, item, data);
                }
            })
        };

        let manager = match DownloadManager::new(
            cfg,
            dest,
            self.data_dir.clone(),
            Arc::clone(&self.state),
            Arc::clone(&self.logs),
            Some(on_event),
        ) {
            Ok(mgr) => Arc::new(mgr),
            Err(err) => {
                *lock(&self.running) = false;
                *lock(&self.cancel_token) = None;
                let message = format!("initialisation du moteur impossible : {err}");
                *lock(&self.phase) = "error".to_string();
                *lock(&self.last_error) = message.clone();
                self.push_log("error", "", json!({ "error": message }));
                self.emit(&app);
                return Err(message);
            }
        };

        manager.reset_run();
        manager.set_phase("scanning");
        *lock(&self.manager) = Some(Arc::clone(&manager));
        let options = ExtractOptions {
            include_videos: req.videos,
            include_albums: req.albums,
            max_pages: None,
            on_items: None,
        };
        let limit = req.limit;

        let backend = Arc::clone(self);
        let task_app = app.clone();
        tauri::async_runtime::spawn(async move {
            let result = manager
                .download_streaming(urls, options, limit, cancel)
                .await;
            backend.finish_run(&task_app, result);
        });

        set_tray_tooltip(&app, "Media Grabber — transfert en cours");
        self.emit(&app);
        Ok(StartResponse { started: true })
    }
}

impl Default for AppBackend {
    fn default() -> Self {
        Self::new()
    }
}

/* ------------------------------------------------------------------ commandes IPC */

#[tauri::command]
pub fn get_state(state: State<'_, Arc<AppBackend>>) -> Result<AppStateSnapshot, String> {
    Ok(state.inner().snapshot())
}

#[tauri::command]
pub async fn start_download(
    app: AppHandle,
    state: State<'_, Arc<AppBackend>>,
    req: StartRequest,
) -> Result<StartResponse, String> {
    let backend = Arc::clone(state.inner());
    backend.start(app, req)
}

#[tauri::command]
pub fn stop_download(
    app: AppHandle,
    state: State<'_, Arc<AppBackend>>,
) -> Result<StopResponse, String> {
    let backend = state.inner();
    let stopping = backend.cancel_active();
    backend.emit(&app);
    Ok(StopResponse { stopping })
}

#[tauri::command]
pub fn update_config(
    app: AppHandle,
    state: State<'_, Arc<AppBackend>>,
    cfg: ConfigUpdate,
) -> Result<ConfigSnapshot, String> {
    let backend = state.inner();
    if backend.is_running() {
        return Err("arrête le transfert avant de modifier les réglages".to_string());
    }
    backend.apply_config_update(&cfg, true);
    backend.emit(&app);
    Ok(backend.config_snapshot())
}

#[tauri::command]
pub fn set_destination(
    app: AppHandle,
    state: State<'_, Arc<AppBackend>>,
    dest: String,
) -> Result<DestResponse, String> {
    let backend = state.inner();
    if backend.is_running() {
        return Err("arrête le transfert avant de changer la destination".to_string());
    }
    let raw = dest.trim();
    if raw.is_empty() {
        return Err("dest requis (chemin absolu)".to_string());
    }

    let (path, warning) = user_settings::set_dest(raw).map_err(|err| err.to_string())?;
    {
        let running = lock(&backend.running);
        if *running {
            return Err("arrête le transfert avant de changer la destination".to_string());
        }
        *lock(&backend.dest) = path.clone();
        *lock(&backend.dest_warning) = warning.clone();
    }
    backend.emit(&app);

    Ok(DestResponse {
        dest: path.to_string_lossy().into_owned(),
        warning,
    })
}

#[tauri::command]
pub fn open_folder(state: State<'_, Arc<AppBackend>>) -> Result<OpenFolderResponse, String> {
    let opened = state.inner().open_destination_folder()?;
    Ok(OpenFolderResponse { opened })
}

/* ------------------------------------------------------------------ tâches annexes */

#[derive(PartialEq, Eq)]
struct TelemetrySig {
    bytes: u64,
    speed_q: u64,
    scanning: bool,
    active: usize,
    done: usize,
    failed: usize,
    skipped: usize,
    found: usize,
    items_bytes: u64,
    items_chunks: usize,
    items_speed_q: u64,
}

pub fn spawn_state_ticker(app: AppHandle, backend: Arc<AppBackend>) {
    tauri::async_runtime::spawn(async move {
        let mut last_sig: Option<TelemetrySig> = None;
        loop {
            if !backend.is_running() {
                last_sig = None;
                tokio::time::sleep(Duration::from_millis(IDLE_POLL_MS)).await;
                continue;
            }

            let mut ticker = tokio::time::interval(Duration::from_micros(TELEMETRY_TICK_US));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

            while backend.is_running() {
                ticker.tick().await;
                if let Some(telemetry) = backend.telemetry_snapshot() {
                    let items_bytes: u64 = telemetry
                        .items
                        .iter()
                        .fold(0u64, |acc, item| acc.wrapping_add(item.bytes));
                    let items_chunks: usize = telemetry
                        .items
                        .iter()
                        .fold(0usize, |acc, item| acc.wrapping_add(item.chunks_done));
                    let items_speed_q: u64 = telemetry.items.iter().fold(0u64, |acc, item| {
                        acc.wrapping_add((item.speed_bps / 10_000.0).max(0.0) as u64)
                    });
                    let speed_q = (telemetry.speed_bps / 10_000.0).max(0.0) as u64;
                    let sig = TelemetrySig {
                        bytes: telemetry.bytes,
                        speed_q,
                        scanning: telemetry.scanning,
                        active: telemetry.active,
                        done: telemetry.done,
                        failed: telemetry.failed,
                        skipped: telemetry.skipped,
                        found: telemetry.found,
                        items_bytes,
                        items_chunks,
                        items_speed_q,
                    };
                    if last_sig.as_ref() != Some(&sig) {
                        last_sig = Some(sig);
                        let _ = app.emit(TELEMETRY_EVENT, &telemetry);
                    }
                }
            }
        }
    });
}

/* ------------------------------------------------------------------ utilitaires */

const EVENT_KEYS: &[&str] = &[
    "index",
    "total",
    "found",
    "note",
    "error",
    "done",
    "bytes",
    "rel_path",
    "duration_s",
    "url",
    "pages",
];

fn clean_event_data(data: Value) -> Value {
    let mut clean = Map::new();
    if let Value::Object(map) = data {
        for key in EVENT_KEYS {
            if let Some(value) = map.get(*key) {
                clean.insert((*key).to_string(), value.clone());
            }
        }
    }
    if let Some(Value::String(url)) = clean.get_mut("url") {
        *url = sanitize_url(url);
    }
    Value::Object(clean)
}

fn resolve_config_path(data_dir: &Path) -> PathBuf {
    if let Some(raw) = std::env::var_os("MEDIA_GRABBER_CONFIG") {
        let candidate = PathBuf::from(raw);
        if candidate.is_file() {
            return candidate;
        }
    }

    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("config.toml"));
        candidates.push(cwd.join("..").join("config.toml"));
        candidates.push(cwd.join("..").join("..").join("config.toml"));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let mut cursor = Some(dir);
            for _ in 0..5 {
                let Some(current) = cursor else { break };
                candidates.push(current.join("config.toml"));
                cursor = current.parent();
            }
        }
    }
    candidates.push(data_dir.join("config.toml"));

    candidates
        .into_iter()
        .find(|path| path.is_file())
        .unwrap_or_else(|| PathBuf::from("config.toml"))
}

fn resolve_relative_dir(data_dir: &Path, raw: &str) -> PathBuf {
    let path = Path::new(raw);
    if path.is_absolute() {
        return path.to_path_buf();
    }
    let root = data_dir
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(data_dir);
    root.join(path)
}

#[cfg(target_os = "windows")]
fn spawn_folder(path: &Path) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    std::process::Command::new("explorer.exe")
        .arg(path)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map(|_| ())
}

#[cfg(target_os = "macos")]
fn spawn_folder(path: &Path) -> std::io::Result<()> {
    std::process::Command::new("open")
        .arg(path)
        .spawn()
        .map(|_| ())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn spawn_folder(path: &Path) -> std::io::Result<()> {
    std::process::Command::new("xdg-open")
        .arg(path)
        .spawn()
        .map(|_| ())
}

fn set_tray_tooltip(app: &AppHandle, tooltip: &str) {
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let _ = tray.set_tooltip(Some(tooltip));
    }
}

fn format_bytes_fr(bytes: u64) -> String {
    let mut value = bytes as f64;
    for unit in ["o", "Ko", "Mo", "Go", "To"] {
        if value < 1024.0 || unit == "To" {
            return format!("{value:.1} {unit}").replace('.', ",");
        }
        value /= 1024.0;
    }
    format!("{value:.1} To").replace('.', ",")
}
