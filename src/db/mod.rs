pub mod files;
pub mod tags;

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::Connection;

use crate::error::{Error, Result};

const SCHEMA_VERSION: i32 = 1;

const SCHEMA_V1: &str = r#"
CREATE TABLE IF NOT EXISTS files (
    id              INTEGER PRIMARY KEY,
    path            TEXT NOT NULL UNIQUE,
    filename        TEXT NOT NULL,
    media_type      TEXT NOT NULL,
    size_bytes      INTEGER NOT NULL,
    mtime_ns        INTEGER NOT NULL,
    dev_id          INTEGER,
    inode           INTEGER,
    blake3_partial  BLOB NOT NULL,
    missing_since   INTEGER,
    created_at      INTEGER NOT NULL DEFAULT (unixepoch())
) STRICT;

CREATE INDEX IF NOT EXISTS idx_files_hash_size
    ON files(blake3_partial, size_bytes);
CREATE INDEX IF NOT EXISTS idx_files_dev_inode
    ON files(dev_id, inode) WHERE dev_id IS NOT NULL AND inode IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_files_media_type
    ON files(media_type);
CREATE INDEX IF NOT EXISTS idx_files_missing
    ON files(missing_since) WHERE missing_since IS NOT NULL;

CREATE TABLE IF NOT EXISTS tags (
    id    INTEGER PRIMARY KEY,
    name  TEXT NOT NULL UNIQUE
) STRICT;

CREATE TABLE IF NOT EXISTS file_tags (
    file_id    INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    tag_id     INTEGER NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
    applied_at INTEGER NOT NULL DEFAULT (unixepoch()),
    PRIMARY KEY (tag_id, file_id)
) WITHOUT ROWID, STRICT;

CREATE INDEX IF NOT EXISTS idx_file_tags_by_file ON file_tags(file_id);
"#;

pub struct Database {
    conn: Connection,
    path: Option<PathBuf>,
}

impl Database {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|e| Error::io(parent, e))?;
            }
        }
        let conn = Connection::open(path)?;
        let mut db = Self {
            conn,
            path: Some(path.to_path_buf()),
        };
        db.configure_and_migrate()?;
        Ok(db)
    }

    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        let mut db = Self { conn, path: None };
        db.configure_and_migrate()?;
        Ok(db)
    }

    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    fn configure_and_migrate(&mut self) -> Result<()> {
        self.conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;
             PRAGMA temp_store = MEMORY;
             PRAGMA cache_size = -32000;
             PRAGMA busy_timeout = 5000;",
        )?;

        let current_version: i32 =
            self.conn
                .query_row("PRAGMA user_version", [], |row| row.get(0))?;

        if current_version < SCHEMA_VERSION {
            let tx = self.conn.transaction()?;
            if current_version < 1 {
                tx.execute_batch(SCHEMA_V1)?;
            }
            tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            tx.commit()?;
        }

        Ok(())
    }
}

/// Returns `(lower, upper)` bounds for B-tree prefix scans of `/` hierarchies:
/// `col >= lower AND col < upper` matches all children starting with `prefix/`.
/// Because `'/'` is ASCII 47 and `'0'` is ASCII 48, `prefix + "0"` is the exact upper bound.
pub fn slash_prefix_bounds(prefix: &str) -> (String, String) {
    let trimmed = prefix.trim_end_matches('/');
    if trimmed.is_empty() {
        // Root directory `/`
        ("/".to_string(), "0".to_string())
    } else {
        (format!("{trimmed}/"), format!("{trimmed}0"))
    }
}

pub fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
