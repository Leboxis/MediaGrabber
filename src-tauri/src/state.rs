use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

use chrono::Local;
use rusqlite::{params, Connection, OptionalExtension};

use crate::error::AppResult;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS media (
    site         TEXT NOT NULL,
    media_id     TEXT NOT NULL,
    status       TEXT NOT NULL DEFAULT 'pending',
    page_url     TEXT NOT NULL DEFAULT '',
    rel_path     TEXT NOT NULL DEFAULT '',
    total_bytes  INTEGER,
    chunk_size   INTEGER,
    completed_at TEXT,
    error        TEXT,
    PRIMARY KEY (site, media_id)
);
CREATE TABLE IF NOT EXISTS chunks (
    site     TEXT NOT NULL,
    media_id TEXT NOT NULL,
    idx      INTEGER NOT NULL,
    start    INTEGER NOT NULL,
    end      INTEGER NOT NULL,
    done_at  TEXT,
    PRIMARY KEY (site, media_id, idx)
);
CREATE TABLE IF NOT EXISTS hashes (
    sha256   TEXT PRIMARY KEY,
    rel_path TEXT NOT NULL,
    size     INTEGER NOT NULL,
    seen_at  TEXT NOT NULL
);
"#;

const FILE_PRAGMAS: &str = "
PRAGMA journal_mode=WAL;
PRAGMA synchronous=NORMAL;
PRAGMA temp_store=MEMORY;
PRAGMA cache_size=-16000;
PRAGMA busy_timeout=5000;
PRAGMA mmap_size=67108864;
";

const CHUNK_COMMIT_EVERY: usize = 64;

#[derive(Debug, Clone)]
pub struct MediaRow {
    pub site: String,
    pub media_id: String,
    pub status: String,
    pub page_url: String,
    pub rel_path: String,
    pub total_bytes: Option<u64>,
    pub chunk_size: Option<u64>,
    pub completed_at: Option<String>,
    pub error: Option<String>,
}

struct Inner {
    conn: Connection,
    in_chunk_tx: bool,
    pending_chunks: usize,
}

impl Inner {
    fn flush_locked(&mut self) -> AppResult<()> {
        if self.in_chunk_tx {
            self.conn.execute_batch("COMMIT")?;
            self.in_chunk_tx = false;
            self.pending_chunks = 0;
        }
        Ok(())
    }
}

pub struct StateDB {
    pub db_path: PathBuf,
    inner: Mutex<Inner>,
}

fn now_str() -> String {
    Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

impl StateDB {
    pub fn open(db_path: &Path) -> AppResult<Self> {
        let conn = if db_path == Path::new(":memory:") {
            Connection::open_in_memory()?
        } else {
            if let Some(parent) = db_path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let conn = Connection::open(db_path)?;
            conn.execute_batch(FILE_PRAGMAS)?;
            conn
        };
        conn.execute_batch(SCHEMA)?;
        Ok(Self {
            db_path: db_path.to_path_buf(),
            inner: Mutex::new(Inner {
                conn,
                in_chunk_tx: false,
                pending_chunks: 0,
            }),
        })
    }

    pub fn open_in_memory() -> AppResult<Self> {
        Self::open(Path::new(":memory:"))
    }

    pub fn get_media(&self, site: &str, media_id: &str) -> AppResult<Option<MediaRow>> {
        let inner = lock(&self.inner);
        let mut stmt = inner.conn.prepare_cached(
            "SELECT site, media_id, status, page_url, rel_path, total_bytes, chunk_size, completed_at, error
             FROM media WHERE site=?1 AND media_id=?2",
        )?;
        let row = stmt
            .query_row(params![site, media_id], |r| {
                Ok(MediaRow {
                    site: r.get(0)?,
                    media_id: r.get(1)?,
                    status: r.get(2)?,
                    page_url: r.get(3)?,
                    rel_path: r.get(4)?,
                    total_bytes: r.get::<_, Option<i64>>(5)?.map(|v| v.max(0) as u64),
                    chunk_size: r.get::<_, Option<i64>>(6)?.map(|v| v.max(0) as u64),
                    completed_at: r.get(7)?,
                    error: r.get(8)?,
                })
            })
            .optional()?;
        Ok(row)
    }

    pub fn is_done(&self, site: &str, media_id: &str) -> AppResult<bool> {
        Ok(self
            .get_media(site, media_id)?
            .is_some_and(|r| r.status == "done"))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn set_media(
        &self,
        site: &str,
        media_id: &str,
        status: &str,
        page_url: &str,
        rel_path: &str,
        total_bytes: Option<u64>,
        chunk_size: Option<u64>,
    ) -> AppResult<()> {
        let mut inner = lock(&self.inner);
        inner.flush_locked()?;
        {
            let mut stmt = inner.conn.prepare_cached(
                "INSERT INTO media (site, media_id, status, page_url, rel_path, total_bytes, chunk_size)
                 VALUES (?1,?2,?3,?4,?5,?6,?7)
                 ON CONFLICT(site, media_id) DO UPDATE SET
                   status=excluded.status,
                   page_url=excluded.page_url,
                   rel_path=excluded.rel_path,
                   total_bytes=excluded.total_bytes,
                   chunk_size=excluded.chunk_size",
            )?;
            stmt.execute(params![
                site,
                media_id,
                status,
                page_url,
                rel_path,
                total_bytes.map(|v| v as i64),
                chunk_size.map(|v| v as i64),
            ])?;
        }
        Ok(())
    }

    pub fn mark_done(
        &self,
        site: &str,
        media_id: &str,
        rel_path: &str,
        total_bytes: Option<u64>,
    ) -> AppResult<()> {
        let mut inner = lock(&self.inner);
        inner.flush_locked()?;
        let now = now_str();
        {
            let mut stmt = inner.conn.prepare_cached(
                "INSERT INTO media (site, media_id, status, rel_path, total_bytes, completed_at)
                 VALUES (?1,?2,'done',?3,?4,?5)
                 ON CONFLICT(site, media_id) DO UPDATE SET
                   status='done',
                   rel_path=excluded.rel_path,
                   total_bytes=excluded.total_bytes,
                   completed_at=excluded.completed_at,
                   error=NULL",
            )?;
            stmt.execute(params![
                site,
                media_id,
                rel_path,
                total_bytes.map(|v| v as i64),
                &now
            ])?;
        }
        Ok(())
    }

    pub fn mark_failed(&self, site: &str, media_id: &str, error: &str) -> AppResult<()> {
        let mut inner = lock(&self.inner);
        inner.flush_locked()?;
        {
            let mut stmt = inner.conn.prepare_cached(
                "INSERT INTO media (site, media_id, status, error)
                 VALUES (?1,?2,'failed',?3)
                 ON CONFLICT(site, media_id) DO UPDATE SET status='failed', error=excluded.error",
            )?;
            stmt.execute(params![site, media_id, error])?;
        }
        Ok(())
    }

    pub fn done_chunks(&self, site: &str, media_id: &str) -> AppResult<Vec<(usize, u64, u64)>> {
        let inner = lock(&self.inner);
        let mut stmt = inner.conn.prepare_cached(
            "SELECT idx, start, end FROM chunks WHERE site=?1 AND media_id=?2 ORDER BY idx",
        )?;
        let rows = stmt
            .query_map(params![site, media_id], |r| {
                Ok((
                    r.get::<_, i64>(0)?.max(0) as usize,
                    r.get::<_, i64>(1)?.max(0) as u64,
                    r.get::<_, i64>(2)?.max(0) as u64,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn mark_chunk(
        &self,
        site: &str,
        media_id: &str,
        idx: usize,
        start: u64,
        end: u64,
    ) -> AppResult<()> {
        let mut inner = lock(&self.inner);
        if !inner.in_chunk_tx {
            inner.conn.execute_batch("BEGIN")?;
            inner.in_chunk_tx = true;
        }
        {
            let mut stmt = inner.conn.prepare_cached(
                "INSERT OR REPLACE INTO chunks (site, media_id, idx, start, end, done_at)
                 VALUES (?1,?2,?3,?4,?5,?6)",
            )?;
            stmt.execute(params![
                site,
                media_id,
                idx as i64,
                start as i64,
                end as i64,
                now_str()
            ])?;
        }
        inner.pending_chunks += 1;
        if inner.pending_chunks >= CHUNK_COMMIT_EVERY {
            inner.flush_locked()?;
        }
        Ok(())
    }

    pub fn flush(&self) -> AppResult<()> {
        let mut inner = lock(&self.inner);
        inner.flush_locked()
    }

    pub fn clear_chunks(&self, site: &str, media_id: &str) -> AppResult<()> {
        let mut inner = lock(&self.inner);
        inner.flush_locked()?;
        {
            let mut stmt = inner
                .conn
                .prepare_cached("DELETE FROM chunks WHERE site=?1 AND media_id=?2")?;
            stmt.execute(params![site, media_id])?;
        }
        Ok(())
    }

    pub fn has_hash(&self, sha256: &str) -> AppResult<Option<String>> {
        let inner = lock(&self.inner);
        let mut stmt = inner
            .conn
            .prepare_cached("SELECT rel_path FROM hashes WHERE sha256=?1")?;
        let row = stmt
            .query_row(params![sha256], |r| r.get::<_, String>(0))
            .optional()?;
        Ok(row)
    }

    pub fn add_hash(&self, sha256: &str, rel_path: &str, size: u64) -> AppResult<()> {
        let mut inner = lock(&self.inner);
        inner.flush_locked()?;
        {
            let mut stmt = inner.conn.prepare_cached(
                "INSERT OR REPLACE INTO hashes (sha256, rel_path, size, seen_at)
                 VALUES (?1,?2,?3,?4)",
            )?;
            stmt.execute(params![sha256, rel_path, size as i64, now_str()])?;
        }
        Ok(())
    }
}

impl Drop for StateDB {
    fn drop(&mut self) {
        if let Ok(mut inner) = self.inner.lock() {
            let _ = inner.flush_locked();
        }
    }
}
