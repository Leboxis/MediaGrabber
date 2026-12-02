use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MediaType {
    Video,
    Image,
    Other,
}

impl MediaType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Video => "video",
            Self::Image => "image",
            Self::Other => "other",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TaskStatus {
    Pending,
    Downloading,
    Done,
    Failed,
    Skipped,
}

impl TaskStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Downloading => "downloading",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Skipped => "skipped",
        }
    }
}

pub const IMAGE_EXTENSIONS: &[&str] = &[
    ".jpg", ".jpeg", ".jfif", ".png", ".gif", ".webp", ".bmp", ".tif", ".tiff", ".avif", ".svg",
];

pub const VIDEO_EXTENSIONS: &[&str] = &[
    ".mp4", ".m4v", ".webm", ".mov", ".avi", ".mkv", ".flv", ".wmv", ".mpg", ".mpeg", ".ts",
];

pub fn media_type_from_ext(ext: &str) -> MediaType {
    let lower = ext.to_ascii_lowercase();
    let dotted = if lower.is_empty() || lower.starts_with('.') {
        lower
    } else {
        format!(".{lower}")
    };
    if VIDEO_EXTENSIONS.contains(&dotted.as_str()) {
        MediaType::Video
    } else if IMAGE_EXTENSIONS.contains(&dotted.as_str()) {
        MediaType::Image
    } else {
        MediaType::Other
    }
}

pub fn file_extension_lower(name: &str) -> String {
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| format!(".{}", e.to_ascii_lowercase()))
        .unwrap_or_default()
}

#[derive(Debug, Clone)]
pub struct MediaItem {
    pub site: String,
    pub media_id: String,
    pub media_type: MediaType,
    pub page_url: String,
    pub url: Option<String>,
    pub referer: String,
    pub title: String,
    pub filename: String,
    pub subdir: String,
    pub rel_path_override: String,
    pub metadata: Map<String, Value>,

    pub status: TaskStatus,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
}

impl MediaItem {
    pub fn new(
        site: impl Into<String>,
        media_id: impl Into<String>,
        media_type: MediaType,
        page_url: impl Into<String>,
    ) -> Self {
        Self {
            site: site.into(),
            media_id: media_id.into(),
            media_type,
            page_url: page_url.into(),
            url: None,
            referer: String::new(),
            title: String::new(),
            filename: "sans_nom".to_string(),
            subdir: String::new(),
            rel_path_override: String::new(),
            metadata: Map::new(),
            status: TaskStatus::Pending,
            downloaded_bytes: 0,
            total_bytes: None,
        }
    }

    pub fn task_key(&self) -> String {
        format!("{}:{}", self.site, self.media_id)
    }

    pub fn category_dir(&self) -> &'static str {
        let ext = file_extension_lower(&self.filename);
        if IMAGE_EXTENSIONS.contains(&ext.as_str()) {
            return "Images";
        }
        if VIDEO_EXTENSIONS.contains(&ext.as_str()) {
            return "Vidéos";
        }
        if self.media_type == MediaType::Video {
            "Vidéos"
        } else {
            "Images"
        }
    }

    pub fn dest_dir(&self) -> PathBuf {
        let mut p = PathBuf::new();
        if !self.subdir.is_empty() {
            for part in self.subdir.split(['/', '\\']) {
                if !part.is_empty() {
                    p.push(part);
                }
            }
        }
        if self.site != "bunkr" {
            p.push(self.category_dir());
        }
        p
    }

    pub fn rel_path(&self) -> String {
        if !self.rel_path_override.is_empty() {
            return self.rel_path_override.clone();
        }
        let mut p = self.dest_dir();
        p.push(&self.filename);
        p.to_string_lossy().into_owned()
    }

    pub fn meta_str(&self, key: &str) -> Option<&str> {
        self.metadata.get(key).and_then(|v| v.as_str())
    }

    pub fn meta_u64(&self, key: &str) -> Option<u64> {
        self.metadata.get(key).and_then(|v| v.as_u64())
    }
}

#[derive(Debug, Clone, Default)]
pub struct ExtractionResult {
    pub items: Vec<MediaItem>,
    pub pages_scanned: usize,
    pub note: String,
    pub total_bytes: u64,
}
