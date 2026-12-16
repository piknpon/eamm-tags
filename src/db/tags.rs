use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use rusqlite::{params, OptionalExtension};
use serde::Serialize;

use crate::config::Config;
use crate::db::{slash_prefix_bounds, Database};
use crate::error::{Error, Result};
use crate::scanner;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TagModifier {
    Add(String),
    Remove(String),
}

impl TagModifier {
    pub fn parse(raw: &str) -> Result<Self> {
        if let Some(rest) = raw.strip_prefix('+') {
            Ok(Self::Add(normalize_tag(rest)?))
        } else if let Some(rest) = raw.strip_prefix('-') {
            Ok(Self::Remove(normalize_tag(rest)?))
        } else {
            Err(Error::InvalidModifier(raw.to_string()))
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct TagReport {
    pub files_processed: usize,
    pub tags_added: usize,
    pub tags_removed: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct TagCount {
    pub name: String,
    pub count: usize,
}

/// Normalizes and validates a hierarchical tag name (e.g. `Viajes/Peru/` -> `viajes/peru`).
pub fn normalize_tag(raw: &str) -> Result<String> {
    let trimmed = raw.trim().trim_matches('/');
    if trimmed.is_empty() {
        return Err(Error::InvalidTag {
            tag: raw.to_string(),
            reason: "tag cannot be empty".to_string(),
        });
    }

    let lowered = trimmed.to_lowercase();
    let mut segments = Vec::new();
    for seg in lowered.split('/') {
        if seg.is_empty() {
            return Err(Error::InvalidTag {
                tag: raw.to_string(),
                reason: "empty hierarchy segment ('//')".to_string(),
            });
        }
        if seg.starts_with('+') || seg.starts_with('-') {
            return Err(Error::InvalidTag {
                tag: raw.to_string(),
                reason: format!("segment '{seg}' cannot start with '+' or '-'"),
            });
        }
        if seg.chars().any(is_forbidden_tag_char) {
            return Err(Error::InvalidTag {
                tag: raw.to_string(),
                reason: format!("segment '{seg}' contains forbidden characters"),
            });
        }
        segments.push(seg);
    }

    Ok(segments.join("/"))
}

fn is_forbidden_tag_char(c: char) -> bool {
    c.is_whitespace()
        || c.is_control()
        || matches!(c, '(' | ')' | '"' | '\'' | '=' | '!' | '&' | '|' | ':' | '\\')
}

impl Database {
    /// Applies `+tag` and `-tag` modifiers to a batch of files, indexing unknown files on the fly.
    pub fn apply_tags(
        &mut self,
        modifiers: &[TagModifier],
        paths: &[PathBuf],
        config: &Config,
    ) -> Result<TagReport> {
        if modifiers.is_empty() {
            return Err(Error::InvalidArgument(
                "at least one tag modifier (+tag or -tag) is required".to_string(),
            ));
        }
        if paths.is_empty() {
            return Err(Error::InvalidArgument(
                "at least one file path is required".to_string(),
            ));
        }

        let ext_index = config.extension_index();
        let mut scanned_files = Vec::with_capacity(paths.len());
        for path in paths {
            if !path.exists() {
                return Err(Error::PathNotFound(path.clone()));
            }
            scanned_files.push(scanner::scan_single_file(path, &ext_index)?);
        }

        let tx = self.conn.transaction()?;
        let mut report = TagReport::default();

        // Pre-resolve tag IDs for all modifiers.
        let mut resolved_mods = Vec::with_capacity(modifiers.len());
        for m in modifiers {
            match m {
                TagModifier::Add(name) => {
                    tx.execute("INSERT OR IGNORE INTO tags (name) VALUES (?1)", params![name])?;
                    let tag_id: i64 = tx.query_row(
                        "SELECT id FROM tags WHERE name = ?1",
                        params![name],
                        |r| r.get(0),
                    )?;
                    resolved_mods.push((true, tag_id));
                }
                TagModifier::Remove(name) => {
                    if let Some(tag_id) = tx
                        .query_row(
                            "SELECT id FROM tags WHERE name = ?1",
                            params![name],
                            |r| r.get::<_, i64>(0),
                        )
                        .optional()?
                    {
                        resolved_mods.push((false, tag_id));
                    }
                }
            }
        }

        for sf in &scanned_files {
            let file_id = Self::upsert_single_in_tx(&tx, sf)?;
            report.files_processed += 1;

            for &(is_add, tag_id) in &resolved_mods {
                if is_add {
                    let changed = tx.execute(
                        "INSERT OR IGNORE INTO file_tags (file_id, tag_id) VALUES (?1, ?2)",
                        params![file_id, tag_id],
                    )?;
                    report.tags_added += changed;
                } else {
                    let changed = tx.execute(
                        "DELETE FROM file_tags WHERE file_id = ?1 AND tag_id = ?2",
                        params![file_id, tag_id],
                    )?;
                    report.tags_removed += changed;
                }
            }
        }

        tx.commit()?;
        Ok(report)
    }

    /// Lists tags with counts of active (non-missing) files associated with each tag.
    pub fn list_tags(&self, prefix: Option<&str>) -> Result<Vec<TagCount>> {
        let mut result = Vec::new();
        if let Some(raw_prefix) = prefix {
            let norm = normalize_tag(raw_prefix)?;
            let (lower, upper) = slash_prefix_bounds(&norm);
            let mut stmt = self.conn.prepare(
                "SELECT t.name, COUNT(f.id) AS cnt
                 FROM tags t
                 LEFT JOIN file_tags ft ON ft.tag_id = t.id
                 LEFT JOIN files f ON f.id = ft.file_id AND f.missing_since IS NULL
                 WHERE t.name = ?1 OR (t.name >= ?2 AND t.name < ?3)
                 GROUP BY t.id
                 ORDER BY t.name ASC",
            )?;
            let rows = stmt.query_map(params![&norm, &lower, &upper], |r| {
                Ok(TagCount {
                    name: r.get(0)?,
                    count: r.get::<_, i64>(1)? as usize,
                })
            })?;
            for row in rows {
                result.push(row?);
            }
        } else {
            let mut stmt = self.conn.prepare(
                "SELECT t.name, COUNT(f.id) AS cnt
                 FROM tags t
                 LEFT JOIN file_tags ft ON ft.tag_id = t.id
                 LEFT JOIN files f ON f.id = ft.file_id AND f.missing_since IS NULL
                 GROUP BY t.id
                 ORDER BY t.name ASC",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok(TagCount {
                    name: r.get(0)?,
                    count: r.get::<_, i64>(1)? as usize,
                })
            })?;
            for row in rows {
                result.push(row?);
            }
        }
        Ok(result)
    }

    /// Lists tags with rolled-up hierarchical counts, synthesizing intermediate parent prefixes
    /// (e.g. `viajes/peru/cusco` also contributes distinct files to `viajes/peru` and `viajes`).
    pub fn list_tags_hierarchical(&self, prefix: Option<&str>) -> Result<Vec<TagCount>> {
        let norm_prefix = match prefix {
            Some(p) => Some(normalize_tag(p)?),
            None => None,
        };

        let mut buckets: BTreeMap<String, HashSet<i64>> = BTreeMap::new();

        // Seed existing tags so even 0-count tags appear in the taxonomy.
        for tc in self.list_tags(norm_prefix.as_deref())? {
            buckets.entry(tc.name).or_default();
        }

        let mut collect_row = |file_id: i64, tag_name: String| {
            let mut cur = tag_name.as_str();
            loop {
                let within_prefix = match &norm_prefix {
                    None => true,
                    Some(p) => {
                        cur == p.as_str()
                            || (cur.len() > p.len()
                                && cur.starts_with(p.as_str())
                                && cur.as_bytes()[p.len()] == b'/')
                    }
                };
                if within_prefix {
                    buckets.entry(cur.to_string()).or_default().insert(file_id);
                }
                match cur.rfind('/') {
                    Some(idx) => cur = &cur[..idx],
                    None => break,
                }
            }
        };

        if let Some(ref p) = norm_prefix {
            let (lower, upper) = slash_prefix_bounds(p);
            let mut stmt = self.conn.prepare(
                "SELECT ft.file_id, t.name
                 FROM file_tags ft
                 JOIN tags t ON t.id = ft.tag_id
                 JOIN files f ON f.id = ft.file_id
                 WHERE f.missing_since IS NULL
                   AND (t.name = ?1 OR (t.name >= ?2 AND t.name < ?3))",
            )?;
            let rows = stmt.query_map(params![p, &lower, &upper], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })?;
            for row in rows {
                let (fid, name) = row?;
                collect_row(fid, name);
            }
        } else {
            let mut stmt = self.conn.prepare(
                "SELECT ft.file_id, t.name
                 FROM file_tags ft
                 JOIN tags t ON t.id = ft.tag_id
                 JOIN files f ON f.id = ft.file_id
                 WHERE f.missing_since IS NULL",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })?;
            for row in rows {
                let (fid, name) = row?;
                collect_row(fid, name);
            }
        }

        Ok(buckets
            .into_iter()
            .map(|(name, files)| TagCount {
                name,
                count: files.len(),
            })
            .collect())
    }

    /// Returns a map of `filename -> [tags]` for all tagged active files directly inside `dir`.
    /// Designed for Yazi Linemode: 1 single indexed SQLite query per directory view.
    pub fn list_dir(&self, dir: &Path) -> Result<BTreeMap<String, Vec<String>>> {
        let canon = if dir.exists() {
            std::fs::canonicalize(dir).map_err(|e| Error::io(dir, e))?
        } else {
            return Err(Error::PathNotFound(dir.to_path_buf()));
        };

        let dir_str = canon.to_string_lossy();
        let (lower, upper) = slash_prefix_bounds(&dir_str);
        // SQLite `substr(s, start)` is 1-based; skip `dir/` prefix.
        let tail_start = (lower.chars().count() as i64) + 1;

        let mut stmt = self.conn.prepare(
            "SELECT f.filename, t.name
             FROM files f
             JOIN file_tags ft ON ft.file_id = f.id
             JOIN tags t ON t.id = ft.tag_id
             WHERE f.missing_since IS NULL
               AND f.path >= ?1
               AND f.path < ?2
               AND instr(substr(f.path, ?3), '/') = 0
             ORDER BY f.filename ASC, t.name ASC",
        )?;

        let mut map: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let rows = stmt.query_map(params![&lower, &upper, tail_start], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (filename, tag) = row?;
            map.entry(filename).or_default().push(tag);
        }

        Ok(map)
    }

    /// Renames a tag (and optionally its entire `old/*` subtree). Merges cleanly if target exists.
    pub fn rename_tag(&mut self, old_raw: &str, new_raw: &str, recursive: bool) -> Result<usize> {
        let old = normalize_tag(old_raw)?;
        let new = normalize_tag(new_raw)?;
        if old == new {
            return Ok(0);
        }

        let tx = self.conn.transaction()?;
        let targets: Vec<(i64, String)> = if recursive {
            let (lower, upper) = slash_prefix_bounds(&old);
            let mut stmt = tx.prepare(
                "SELECT id, name FROM tags
                 WHERE name = ?1 OR (name >= ?2 AND name < ?3)
                 ORDER BY name ASC",
            )?;
            let rows = stmt.query_map(params![&old, &lower, &upper], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })?;
            let mut list = Vec::new();
            for row in rows {
                list.push(row?);
            }
            list
        } else {
            tx.query_row(
                "SELECT id, name FROM tags WHERE name = ?1",
                params![&old],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?
            .into_iter()
            .collect()
        };

        let mut renamed = 0usize;
        for (old_id, old_name) in targets {
            let suffix = old_name.strip_prefix(&old).unwrap_or("");
            let target_name = format!("{new}{suffix}");

            if let Some(existing_id) = tx
                .query_row(
                    "SELECT id FROM tags WHERE name = ?1",
                    params![&target_name],
                    |r| r.get::<_, i64>(0),
                )
                .optional()?
            {
                // Merge associations into existing tag, then delete old tag.
                tx.execute(
                    "INSERT OR IGNORE INTO file_tags (file_id, tag_id, applied_at)
                     SELECT file_id, ?1, applied_at FROM file_tags WHERE tag_id = ?2",
                    params![existing_id, old_id],
                )?;
                tx.execute("DELETE FROM tags WHERE id = ?1", params![old_id])?;
            } else {
                tx.execute(
                    "UPDATE tags SET name = ?1 WHERE id = ?2",
                    params![&target_name, old_id],
                )?;
            }
            renamed += 1;
        }

        tx.commit()?;
        Ok(renamed)
    }

    /// Removes a tag (and optionally all `tag/*` subtags). `ON DELETE CASCADE` cleans `file_tags`.
    pub fn remove_tag(&mut self, raw: &str, recursive: bool) -> Result<usize> {
        let tag = normalize_tag(raw)?;
        let tx = self.conn.transaction()?;
        let deleted = if recursive {
            let (lower, upper) = slash_prefix_bounds(&tag);
            tx.execute(
                "DELETE FROM tags WHERE name = ?1 OR (name >= ?2 AND name < ?3)",
                params![&tag, &lower, &upper],
            )?
        } else {
            tx.execute("DELETE FROM tags WHERE name = ?1", params![&tag])?
        };
        tx.commit()?;
        Ok(deleted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_valid_tags() {
        assert_eq!(normalize_tag("Arte/3D/Blender").unwrap(), "arte/3d/blender");
        assert_eq!(normalize_tag(" /viajes/peru/ ").unwrap(), "viajes/peru");
        assert_eq!(normalize_tag("sci-fi/cyber_punk").unwrap(), "sci-fi/cyber_punk");
    }

    #[test]
    fn reject_invalid_tags() {
        assert!(normalize_tag("").is_err());
        assert!(normalize_tag("///").is_err());
        assert!(normalize_tag("arte//3d").is_err());
        assert!(normalize_tag("arte/ 3d").is_err());
        assert!(normalize_tag("arte/-bad").is_err());
        assert!(normalize_tag("arte(1)").is_err());
    }
}
