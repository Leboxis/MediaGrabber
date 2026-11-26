use std::collections::HashSet;
use std::path::Path;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DownloadConfig {
    pub max_concurrent_downloads: usize,
    pub chunk_size_mb: f64,
    pub max_chunks_per_file: usize,
    pub min_size_mb_for_chunks: f64,
    pub retries: usize,
    pub backoff_base_s: f64,
    pub timeout_s: f64,
    pub page_rate_limit_per_sec: f64,
    pub refresh_attempts: usize,

    #[serde(skip)]
    pub overrides: HashSet<String>,
    #[serde(skip)]
    base: Option<(usize, usize, f64)>,
}

impl Default for DownloadConfig {
    fn default() -> Self {
        Self {
            max_concurrent_downloads: 4,
            chunk_size_mb: 8.0,
            max_chunks_per_file: 8,
            min_size_mb_for_chunks: 16.0,
            retries: 5,
            backoff_base_s: 1.5,
            timeout_s: 30.0,
            page_rate_limit_per_sec: 2.0,
            refresh_attempts: 3,
            overrides: HashSet::new(),
            base: None,
        }
    }
}

impl DownloadConfig {
    pub fn chunk_size_bytes(&self) -> u64 {
        (self.chunk_size_mb * 1024.0 * 1024.0).max(1.0) as u64
    }

    pub fn snapshot_base(&mut self) -> (usize, usize, f64) {
        if let Some(base) = self.base {
            return base;
        }
        let base = (
            self.max_concurrent_downloads,
            self.max_chunks_per_file,
            self.chunk_size_mb,
        );
        self.base = Some(base);
        base
    }

    pub fn override_downloads(&mut self, value: usize) {
        self.snapshot_base();
        self.max_concurrent_downloads = value;
        self.overrides
            .insert("max_concurrent_downloads".to_string());
    }

    pub fn override_chunks_per_file(&mut self, value: usize) {
        self.snapshot_base();
        self.max_chunks_per_file = value;
        self.overrides.insert("max_chunks_per_file".to_string());
    }

    pub fn override_chunk_size_mb(&mut self, value: f64) {
        self.snapshot_base();
        self.chunk_size_mb = value;
        self.overrides.insert("chunk_size_mb".to_string());
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct StorageConfig {
    pub base_dir: String,
    pub dedupe: bool,
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            base_dir: "downloads".to_string(),
            dedupe: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LogConfig {
    pub level: String,
    pub dir: String,
    pub per_task_files: bool,
}

impl Default for LogConfig {
    fn default() -> Self {
        Self {
            level: "DEBUG".to_string(),
            dir: "logs".to_string(),
            per_task_files: true,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub download: DownloadConfig,
    pub storage: StorageConfig,
    pub log: LogConfig,
}

impl AppConfig {
    pub fn load(path: Option<&Path>) -> Self {
        let mut cfg = Self::default();
        if let Some(p) = path {
            if p.is_file() {
                if let Ok(raw) = std::fs::read_to_string(p) {
                    if let Ok(parsed) = toml::from_str::<AppConfig>(&raw) {
                        cfg = parsed;
                    }
                }
            }
        }
        cfg.download.snapshot_base();
        cfg
    }
}
