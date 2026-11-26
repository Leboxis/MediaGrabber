use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::error::{AppError, AppResult};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserSettings {
    pub dest: Option<String>,
}

static MEMORY_SETTINGS: Mutex<Option<UserSettings>> = Mutex::new(None);
static LAST_WARNING: Mutex<Option<String>> = Mutex::new(None);

pub fn default_data_dir() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            // In dev (`src-tauri/target/debug/media-grabber.exe`), prefer project root sibling
            if let Some(root) = parent
                .ancestors()
                .find(|p| p.join("config.toml").is_file() || p.join("package.json").is_file())
            {
                return root.join("MediaGrabber Data");
            }
            return parent.join("MediaGrabber Data");
        }
    }
    std::env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join("MediaGrabber Data")
}

pub fn candidate_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![default_data_dir()];
    if let Some(local) = dirs::data_local_dir() {
        dirs.push(local.join("Media Grabber"));
    }
    if let Some(home) = dirs::home_dir() {
        dirs.push(home.join("Media Grabber"));
    }
    if let Ok(cwd) = std::env::current_dir() {
        dirs.push(cwd.join("Media Grabber"));
    }
    let mut unique = Vec::new();
    for d in dirs {
        if !unique.contains(&d) {
            unique.push(d);
        }
    }
    unique
}

pub fn settings_dir_from(candidates: &[PathBuf]) -> PathBuf {
    for d in candidates {
        if d.join("settings.json").is_file() {
            return d.clone();
        }
    }
    for d in candidates {
        if fs::create_dir_all(d).is_ok() {
            let probe = d.join(".write_test");
            if fs::write(&probe, b"").is_ok() {
                let _ = fs::remove_file(&probe);
                return d.clone();
            }
        }
    }
    candidates.first().cloned().unwrap_or_else(default_data_dir)
}

pub fn settings_dir() -> PathBuf {
    settings_dir_from(&candidate_dirs())
}

pub fn persistence_warning() -> Option<String> {
    LAST_WARNING.lock().ok().and_then(|g| g.clone())
}

pub fn load_from(candidates: &[PathBuf]) -> UserSettings {
    for d in candidates {
        let p = d.join("settings.json");
        if p.is_file() {
            if let Ok(text) = fs::read_to_string(&p) {
                if let Ok(parsed) = serde_json::from_str::<UserSettings>(&text) {
                    return parsed;
                }
            }
        }
    }
    MEMORY_SETTINGS
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .unwrap_or_default()
}

pub fn load() -> UserSettings {
    load_from(&candidate_dirs())
}

pub fn get_dest_from(candidates: &[PathBuf]) -> Option<PathBuf> {
    let raw = load_from(candidates).dest?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let path = expand_tilde(trimmed);
    if path.is_absolute() {
        Some(path)
    } else {
        None
    }
}

pub fn get_dest() -> Option<PathBuf> {
    get_dest_from(&candidate_dirs())
}

pub fn set_dest_in(raw: &str, candidates: &[PathBuf]) -> AppResult<(PathBuf, Option<String>)> {
    let path = expand_tilde(raw.trim());
    if !path.is_absolute() {
        return Err(AppError::Validation(
            "le chemin doit être absolu".to_string(),
        ));
    }
    fs::create_dir_all(&path)?;
    if !path.is_dir() {
        return Err(AppError::Validation(
            "ce chemin n'est pas un dossier".to_string(),
        ));
    }

    let probe_dir = path.join(".mg_test");
    let probe_file = probe_dir.join("write");
    let probe_res = fs::create_dir_all(&probe_dir)
        .and_then(|_| fs::write(&probe_file, b""))
        .and_then(|_| fs::remove_file(&probe_file))
        .and_then(|_| fs::remove_dir(&probe_dir));
    if let Err(exc) = probe_res {
        return Err(AppError::Validation(format!(
            "dossier non accessible en écriture : {exc}"
        )));
    }

    let mut data = load_from(candidates);
    data.dest = Some(path.to_string_lossy().into_owned());
    let payload = serde_json::to_string_pretty(&data)?;

    let mut last_err: Option<String> = None;
    for d in candidates {
        let attempt = fs::create_dir_all(d).and_then(|_| {
            let tmp = d.join("settings.tmp");
            fs::write(&tmp, &payload)?;
            fs::rename(&tmp, d.join("settings.json"))
        });
        match attempt {
            Ok(()) => {
                if let Ok(mut w) = LAST_WARNING.lock() {
                    *w = None;
                }
                if let Ok(mut m) = MEMORY_SETTINGS.lock() {
                    *m = Some(data);
                }
                return Ok((path, None));
            }
            Err(exc) => {
                last_err = Some(exc.to_string());
            }
        }
    }

    if let Ok(mut w) = LAST_WARNING.lock() {
        *w = last_err.clone();
    }
    if let Ok(mut m) = MEMORY_SETTINGS.lock() {
        *m = Some(data);
    }
    Ok((path, last_err))
}

pub fn set_dest(raw: &str) -> AppResult<(PathBuf, Option<String>)> {
    set_dest_in(raw, &candidate_dirs())
}

fn expand_tilde(raw: &str) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    }
    Path::new(raw).to_path_buf()
}
