use std::collections::{BTreeMap, HashMap};
use std::path::{Component, Path, PathBuf};

use rusqlite::{params, OptionalExtension};
use serde::Serialize;

use crate::config::Config;
use crate::db::{slash_prefix_bounds, unix_now, Database};
use crate::error::{Error, Result};
use crate::scanner::{self, ScannedFile};

#[derive(Debug, Clone, Copy, Default)]
pub struct IndexOptions {
    pub prune_days: Option<u64>,
    pub dry_run: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct IndexReport {
    pub roots: Vec<String>,
    pub scanned: usize,
    pub unchanged: usize,
    pub inserted: usize,
    pub updated: usize,
    pub reconciled: usize,
    pub marked_missing: usize,
    pub pruned: usize,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct MoveReport {
    pub updated_files: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct DbStatus {
    pub database_path: Option<String>,
    pub database_bytes: Option<u64>,
    pub active_files: usize,
    pub missing_files: usize,
    pub tags: usize,
    pub file_tags: usize,
    pub by_media_type: BTreeMap<String, usize>,
}

impl Database {
    pub fn index_roots(
        &mut self,
        roots: &[PathBuf],
        config: &Config,
        opts: IndexOptions,
    ) -> Result<IndexReport> {
        let mut canonical_roots = Vec::with_capacity(roots.len());
        for root in roots {
            if !root.exists() {
                return Err(Error::PathNotFound(root.clone()));
            }
            let canon = std::fs::canonicalize(root).map_err(|e| Error::io(root, e))?;
            canonical_roots.push(canon);
        }

        let existing = self.load_existing_under_roots(&canonical_roots)?;
        let batch = scanner::scan_roots(&canonical_roots, config, &existing);

        let mut report = IndexReport {
            roots: canonical_roots
                .iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect(),
            scanned: batch.scanned,
            unchanged: batch.unchanged,
            warnings: batch.warnings,
            ..Default::default()
        };

        if opts.dry_run {
            report.marked_missing = existing
                .keys()
                .filter(|p| !batch.seen_paths.contains(*p))
                .count();
            report.inserted = batch.hashed.len();
            return Ok(report);
        }

        let now = unix_now();
        let tx = self.conn.transaction()?;

        // 1. Mark active files under scanned roots that were not seen as missing.
        {
            let mut mark_stmt = tx.prepare_cached(
                "UPDATE files SET missing_since = ?1 WHERE path = ?2 AND missing_since IS NULL",
            )?;
            for old_path in existing.keys() {
                if !batch.seen_paths.contains(old_path) {
                    let changed = mark_stmt.execute(params![now, old_path])?;
                    report.marked_missing += changed;
                }
            }
        }

        // 2. Upsert or reconcile every new/modified file.
        {
            let mut find_by_path = tx.prepare_cached("SELECT id FROM files WHERE path = ?1")?;
            let mut find_by_inode = tx.prepare_cached(
                "SELECT id FROM files
                 WHERE dev_id = ?1 AND inode = ?2 AND size_bytes = ?3 AND missing_since IS NOT NULL
                 ORDER BY missing_since DESC
                 LIMIT 1",
            )?;
            let mut find_by_hash = tx.prepare_cached(
                "SELECT id FROM files
                 WHERE blake3_partial = ?1 AND size_bytes = ?2 AND missing_since IS NOT NULL
                 ORDER BY missing_since DESC
                 LIMIT 1",
            )?;
            let mut update_by_id = tx.prepare_cached(
                "UPDATE files
                 SET path = ?1, filename = ?2, media_type = ?3, size_bytes = ?4,
                     mtime_ns = ?5, dev_id = ?6, inode = ?7, blake3_partial = ?8,
                     missing_since = NULL
                 WHERE id = ?9",
            )?;
            let mut insert_file = tx.prepare_cached(
                "INSERT INTO files (
                     path, filename, media_type, size_bytes, mtime_ns,
                     dev_id, inode, blake3_partial, missing_since
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, NULL)",
            )?;

            for sf in &batch.hashed {
                if let Some(id) = find_by_path
                    .query_row(params![&sf.path], |r| r.get::<_, i64>(0))
                    .optional()?
                {
                    update_by_id.execute(params![
                        &sf.path,
                        &sf.filename,
                        sf.media_type.as_str(),
                        sf.size_bytes,
                        sf.mtime_ns,
                        sf.dev_id,
                        sf.inode,
                        sf.blake3_partial.as_slice(),
                        id,
                    ])?;
                    report.updated += 1;
                    continue;
                }

                let mut reconciled_id: Option<i64> = None;
                if let (Some(dev), Some(ino)) = (sf.dev_id, sf.inode) {
                    reconciled_id = find_by_inode
                        .query_row(params![dev, ino, sf.size_bytes], |r| r.get::<_, i64>(0))
                        .optional()?;
                }
                if reconciled_id.is_none() {
                    reconciled_id = find_by_hash
                        .query_row(
                            params![sf.blake3_partial.as_slice(), sf.size_bytes],
                            |r| r.get::<_, i64>(0),
                        )
                        .optional()?;
                }

                if let Some(id) = reconciled_id {
                    update_by_id.execute(params![
                        &sf.path,
                        &sf.filename,
                        sf.media_type.as_str(),
                        sf.size_bytes,
                        sf.mtime_ns,
                        sf.dev_id,
                        sf.inode,
                        sf.blake3_partial.as_slice(),
                        id,
                    ])?;
                    report.reconciled += 1;
                } else {
                    insert_file.execute(params![
                        &sf.path,
                        &sf.filename,
                        sf.media_type.as_str(),
                        sf.size_bytes,
                        sf.mtime_ns,
                        sf.dev_id,
                        sf.inode,
                        sf.blake3_partial.as_slice(),
                    ])?;
                    report.inserted += 1;
                }
            }
        }

        // 3. Optional pruning of stale missing records.
        if let Some(days) = opts.prune_days {
            let cutoff = now.saturating_sub((days as i64).saturating_mul(86_400));
            let pruned = tx.execute(
                "DELETE FROM files WHERE missing_since IS NOT NULL AND missing_since <= ?1",
                params![cutoff],
            )?;
            report.pruned = pruned;
        }

        tx.commit()?;
        Ok(report)
    }

    /// Ensures a single file is indexed (or reconciled) inside the given transaction and returns its `file_id`.
    pub(crate) fn upsert_single_in_tx(
        tx: &rusqlite::Transaction<'_>,
        sf: &ScannedFile,
    ) -> Result<i64> {
        if let Some(id) = tx
            .query_row(
                "SELECT id FROM files WHERE path = ?1",
                params![&sf.path],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
        {
            tx.execute(
                "UPDATE files
                 SET filename = ?1, media_type = ?2, size_bytes = ?3, mtime_ns = ?4,
                     dev_id = ?5, inode = ?6, blake3_partial = ?7, missing_since = NULL
                 WHERE id = ?8",
                params![
                    &sf.filename,
                    sf.media_type.as_str(),
                    sf.size_bytes,
                    sf.mtime_ns,
                    sf.dev_id,
                    sf.inode,
                    sf.blake3_partial.as_slice(),
                    id,
                ],
            )?;
            return Ok(id);
        }

        let mut reconciled_id: Option<i64> = None;
        if let (Some(dev), Some(ino)) = (sf.dev_id, sf.inode) {
            reconciled_id = tx
                .query_row(
                    "SELECT id FROM files
                     WHERE dev_id = ?1 AND inode = ?2 AND size_bytes = ?3 AND missing_since IS NOT NULL
                     ORDER BY missing_since DESC LIMIT 1",
                    params![dev, ino, sf.size_bytes],
                    |r| r.get::<_, i64>(0),
                )
                .optional()?;
        }
        if reconciled_id.is_none() {
            reconciled_id = tx
                .query_row(
                    "SELECT id FROM files
                     WHERE blake3_partial = ?1 AND size_bytes = ?2 AND missing_since IS NOT NULL
                     ORDER BY missing_since DESC LIMIT 1",
                    params![sf.blake3_partial.as_slice(), sf.size_bytes],
                    |r| r.get::<_, i64>(0),
                )
                .optional()?;
        }

        if let Some(id) = reconciled_id {
            tx.execute(
                "UPDATE files
                 SET path = ?1, filename = ?2, media_type = ?3, size_bytes = ?4,
                     mtime_ns = ?5, dev_id = ?6, inode = ?7, blake3_partial = ?8,
                     missing_since = NULL
                 WHERE id = ?9",
                params![
                    &sf.path,
                    &sf.filename,
                    sf.media_type.as_str(),
                    sf.size_bytes,
                    sf.mtime_ns,
                    sf.dev_id,
                    sf.inode,
                    sf.blake3_partial.as_slice(),
                    id,
                ],
            )?;
            return Ok(id);
        }

        tx.execute(
            "INSERT INTO files (
                 path, filename, media_type, size_bytes, mtime_ns,
                 dev_id, inode, blake3_partial, missing_since
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, NULL)",
            params![
                &sf.path,
                &sf.filename,
                sf.media_type.as_str(),
                sf.size_bytes,
                sf.mtime_ns,
                sf.dev_id,
                sf.inode,
                sf.blake3_partial.as_slice(),
            ],
        )?;
        Ok(tx.last_insert_rowid())
    }

    /// Updates tracked paths when a file or directory is moved/renamed externally (e.g. Yazi DDS).
    pub fn move_path(&mut self, from: &Path, to: &Path) -> Result<MoveReport> {
        let from_str = normalize_abs_path(from)?;
        let to_str = if to.exists() {
            std::fs::canonicalize(to)
                .map_err(|e| Error::io(to, e))?
                .to_string_lossy()
                .into_owned()
        } else {
            normalize_abs_path(to)?
        };

        if from_str == to_str {
            return Ok(MoveReport { updated_files: 0 });
        }

        let tx = self.conn.transaction()?;
        let mut updated_files = 0usize;

        // Case 1: exact file match
        if let Some(src_id) = tx
            .query_row(
                "SELECT id FROM files WHERE path = ?1",
                params![&from_str],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
        {
            // Remove any stale conflicting destination row before moving.
            tx.execute("DELETE FROM files WHERE path = ?1", params![&to_str])?;
            let new_filename = Path::new(&to_str)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            tx.execute(
                "UPDATE files SET path = ?1, filename = ?2, missing_since = NULL WHERE id = ?3",
                params![&to_str, &new_filename, src_id],
            )?;
            updated_files += 1;
        }

        // Case 2: directory prefix match (all files inside `from/`)
        let (lower, upper) = slash_prefix_bounds(&from_str);
        let children: Vec<(i64, String)> = {
            let mut stmt = tx.prepare(
                "SELECT id, path FROM files WHERE path >= ?1 AND path < ?2",
            )?;
            let rows = stmt.query_map(params![&lower, &upper], |r| Ok((r.get(0)?, r.get(1)?)))?;
            let mut list = Vec::new();
            for row in rows {
                list.push(row?);
            }
            list
        };

        if !children.is_empty() {
            let trimmed_to = to_str.trim_end_matches('/');
            let mut del_conflict = tx.prepare_cached("DELETE FROM files WHERE path = ?1")?;
            let mut upd_child = tx.prepare_cached(
                "UPDATE files SET path = ?1, missing_since = NULL WHERE id = ?2",
            )?;

            for (id, old_child) in children {
                let suffix = old_child
                    .strip_prefix(from_str.trim_end_matches('/'))
                    .unwrap_or("");
                let new_child = format!("{trimmed_to}{suffix}");
                del_conflict.execute(params![&new_child])?;
                upd_child.execute(params![&new_child, id])?;
                updated_files += 1;
            }
        }

        tx.commit()?;
        Ok(MoveReport { updated_files })
    }

    pub fn status(&self) -> Result<DbStatus> {
        let active_files: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM files WHERE missing_since IS NULL",
            [],
            |r| r.get(0),
        )?;
        let missing_files: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM files WHERE missing_since IS NOT NULL",
            [],
            |r| r.get(0),
        )?;
        let tags: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM tags", [], |r| r.get(0))?;
        let file_tags: i64 =
            self.conn
                .query_row("SELECT COUNT(*) FROM file_tags", [], |r| r.get(0))?;

        let mut by_media_type = BTreeMap::new();
        {
            let mut stmt = self.conn.prepare(
                "SELECT media_type, COUNT(*) FROM files
                 WHERE missing_since IS NULL
                 GROUP BY media_type
                 ORDER BY media_type",
            )?;
            let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
            for row in rows {
                let (mt, count) = row?;
                by_media_type.insert(mt, count as usize);
            }
        }

        let database_bytes = self
            .path
            .as_ref()
            .and_then(|p| std::fs::metadata(p).ok())
            .map(|m| m.len());

        Ok(DbStatus {
            database_path: self.path.as_ref().map(|p| p.to_string_lossy().into_owned()),
            database_bytes,
            active_files: active_files as usize,
            missing_files: missing_files as usize,
            tags: tags as usize,
            file_tags: file_tags as usize,
            by_media_type,
        })
    }

    fn load_existing_under_roots(
        &self,
        roots: &[PathBuf],
    ) -> Result<HashMap<String, (i64, i64)>> {
        let mut map = HashMap::new();
        let mut stmt = self.conn.prepare(
            "SELECT path, size_bytes, mtime_ns FROM files
             WHERE missing_since IS NULL
               AND (path = ?1 OR (path >= ?2 AND path < ?3))",
        )?;

        for root in roots {
            let root_str = root.to_string_lossy();
            let (lower, upper) = slash_prefix_bounds(&root_str);
            let rows = stmt.query_map(params![root_str.as_ref(), &lower, &upper], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?))
            })?;
            for row in rows {
                let (path, size, mtime) = row?;
                map.insert(path, (size, mtime));
            }
        }
        Ok(map)
    }
}

/// Converts a possibly non-existent path into a clean absolute path without requiring disk existence.
pub fn normalize_abs_path(path: &Path) -> Result<String> {
    if path.exists() {
        let canon = std::fs::canonicalize(path).map_err(|e| Error::io(path, e))?;
        return Ok(canon.to_string_lossy().into_owned());
    }

    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(Error::io_plain)?
            .join(path)
    };

    let mut clean = PathBuf::new();
    for comp in abs.components() {
        match comp {
            Component::Prefix(p) => clean.push(p.as_os_str()),
            Component::RootDir => clean.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                clean.pop();
            }
            Component::Normal(c) => clean.push(c),
        }
    }
    Ok(clean.to_string_lossy().into_owned())
}
