use std::fs::{self, File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use chrono::Local;

use crate::config::LogConfig;
use crate::utils::sanitize_log_text;

fn sanitize_task_filename(name: &str) -> String {
    let mut out = String::with_capacity(name.len().min(150));
    let mut prev_under = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-') {
            out.push(ch);
            prev_under = false;
        } else if !prev_under {
            out.push('_');
            prev_under = true;
        }
        if out.len() >= 150 {
            break;
        }
    }
    out
}

struct DailyLog {
    date: String,
    writer: BufWriter<File>,
}

#[derive(Default)]
struct FileState {
    daily: Option<DailyLog>,
    errors: Option<BufWriter<File>>,
}

impl FileState {
    fn flush_all(&mut self) {
        if let Some(daily) = self.daily.as_mut() {
            let _ = daily.writer.flush();
        }
        if let Some(errors) = self.errors.as_mut() {
            let _ = errors.flush();
        }
    }
}

pub struct LogManager {
    log_dir: PathBuf,
    per_task_files: bool,
    files: Mutex<FileState>,
}

impl LogManager {
    pub fn new(cfg: &LogConfig, data_dir: &Path) -> Arc<Self> {
        let log_dir = data_dir.join(&cfg.dir);
        let _ = fs::create_dir_all(&log_dir);
        Arc::new(Self {
            log_dir,
            per_task_files: cfg.per_task_files,
            files: Mutex::new(FileState::default()),
        })
    }

    pub fn noop() -> Arc<Self> {
        Arc::new(Self {
            log_dir: PathBuf::new(),
            per_task_files: false,
            files: Mutex::new(FileState::default()),
        })
    }

    pub fn log_global(&self, level: &str, task_key: Option<&str>, message: &str) {
        if self.log_dir.as_os_str().is_empty() {
            return;
        }
        let clean = sanitize_log_text(message);
        let now = Local::now();
        let date = now.format("%Y-%m-%d").to_string();
        let line = format!(
            "{} | {:<7} | {} | {}\n",
            now.format("%Y-%m-%d %H:%M:%S%.3f"),
            level,
            task_key.unwrap_or("-"),
            clean
        );
        let Ok(mut files) = self.files.lock() else {
            return;
        };

        let rotate = match files.daily.as_ref() {
            Some(daily) => daily.date != date,
            None => true,
        };
        if rotate {
            files.flush_all();
            files.daily = None;
            let path = self.log_dir.join(format!("grabber_{date}.log"));
            if let Ok(file) = OpenOptions::new().create(true).append(true).open(path) {
                files.daily = Some(DailyLog {
                    date,
                    writer: BufWriter::new(file),
                });
            }
        }

        // flush immédiat : les tests et l'UI lisent le journal pendant la session
        if let Some(daily) = files.daily.as_mut() {
            let _ = daily.writer.write_all(line.as_bytes());
            let _ = daily.writer.flush();
        }
        if level == "ERROR" {
            if files.errors.is_none() {
                files.errors = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(self.log_dir.join("errors.log"))
                    .ok()
                    .map(BufWriter::new);
            }
            if let Some(errors) = files.errors.as_mut() {
                let _ = errors.write_all(line.as_bytes());
                let _ = errors.flush();
            }
        }
    }

    pub fn flush(&self) {
        if let Ok(mut files) = self.files.lock() {
            files.flush_all();
        }
    }

    pub fn task_logger(self: &Arc<Self>, task_key: &str) -> TaskLogger {
        let file = if self.per_task_files && !self.log_dir.as_os_str().is_empty() {
            let task_dir = self.log_dir.join("tasks");
            if fs::create_dir_all(&task_dir).is_ok() {
                File::create(task_dir.join(format!("{}.log", sanitize_task_filename(task_key))))
                    .ok()
                    .map(BufWriter::new)
            } else {
                None
            }
        } else {
            None
        };
        TaskLogger {
            manager: Arc::clone(self),
            task_key: task_key.to_string(),
            file: Arc::new(Mutex::new(file)),
        }
    }
}

impl Drop for LogManager {
    fn drop(&mut self) {
        if let Ok(mut files) = self.files.lock() {
            files.flush_all();
        }
    }
}

#[derive(Clone)]
pub struct TaskLogger {
    manager: Arc<LogManager>,
    task_key: String,
    file: Arc<Mutex<Option<BufWriter<File>>>>,
}

impl TaskLogger {
    pub fn debug(&self, msg: &str) {
        self.write("DEBUG", msg);
    }

    pub fn info(&self, msg: &str) {
        self.write("INFO", msg);
    }

    pub fn warn(&self, msg: &str) {
        self.write("WARNING", msg);
    }

    pub fn error(&self, msg: &str) {
        self.write("ERROR", msg);
    }

    pub fn success(&self, msg: &str) {
        self.write("SUCCESS", msg);
    }

    pub fn flush(&self) {
        if let Ok(mut guard) = self.file.lock() {
            if let Some(writer) = guard.as_mut() {
                let _ = writer.flush();
            }
        }
    }

    fn write(&self, level: &str, msg: &str) {
        let clean = sanitize_log_text(msg);
        self.manager.log_global(level, Some(&self.task_key), &clean);
        if let Ok(mut guard) = self.file.lock() {
            if let Some(writer) = guard.as_mut() {
                let line = format!(
                    "{} | {:<7} | {}\n",
                    Local::now().format("%H:%M:%S%.3f"),
                    level,
                    clean
                );
                let _ = writer.write_all(line.as_bytes());
                let _ = writer.flush();
            }
        }
    }
}
