use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use ignore::overrides::OverrideBuilder;
use ignore::WalkBuilder;
use rayon::prelude::*;

use crate::config::{Config, ExtensionIndex, MediaType};
use crate::error::{Error, Result};

const PARTIAL_CHUNK_BYTES: usize = 64 * 1024;
const FULL_HASH_THRESHOLD: u64 = (PARTIAL_CHUNK_BYTES as u64) * 2;

#[derive(Debug, Clone)]
pub struct ScannedFile {
    pub path: String,
    pub filename: String,
    pub media_type: MediaType,
    pub size_bytes: i64,
    pub mtime_ns: i64,
    pub dev_id: Option<i64>,
    pub inode: Option<i64>,
    pub blake3_partial: [u8; 32],
}

#[derive(Debug, Clone)]
struct CandidateFile {
    path_buf: PathBuf,
    path: String,
    filename: String,
    media_type: MediaType,
    size_bytes: u64,
    mtime_ns: i64,
    dev_id: Option<i64>,
    inode: Option<i64>,
}

#[derive(Debug, Default)]
pub struct ScanBatch {
    pub seen_paths: HashSet<String>,
    pub hashed: Vec<ScannedFile>,
    pub unchanged: usize,
    pub scanned: usize,
    pub warnings: Vec<String>,
}

/// Computes a fast partial BLAKE3 fingerprint:
/// - Prepends `size_bytes` as little-endian u64.
/// - For files <= 128 KiB: hashes the entire file in one pass.
/// - For larger files: hashes the first 64 KiB and the last 64 KiB.
pub fn compute_partial_blake3(path: &Path, size_bytes: u64) -> Result<[u8; 32]> {
    let mut file = File::open(path).map_err(|e| Error::io(path, e))?;
    let mut hasher = blake3::Hasher::new();
    hasher.update(&size_bytes.to_le_bytes());

    let mut buf = [0u8; PARTIAL_CHUNK_BYTES];

    if size_bytes <= FULL_HASH_THRESHOLD {
        loop {
            let n = file.read(&mut buf).map_err(|e| Error::io(path, e))?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
    } else {
        read_exact_up_to(&mut file, &mut buf, path)?;
        hasher.update(&buf);

        let tail_offset = size_bytes - (PARTIAL_CHUNK_BYTES as u64);
        file.seek(SeekFrom::Start(tail_offset))
            .map_err(|e| Error::io(path, e))?;
        let tail_read = read_exact_up_to(&mut file, &mut buf, path)?;
        hasher.update(&buf[..tail_read]);
    }

    Ok(*hasher.finalize().as_bytes())
}

fn read_exact_up_to(file: &mut File, buf: &mut [u8], path: &Path) -> Result<usize> {
    let mut total = 0;
    while total < buf.len() {
        let n = file
            .read(&mut buf[total..])
            .map_err(|e| Error::io(path, e))?;
        if n == 0 {
            break;
        }
        total += n;
    }
    Ok(total)
}

/// Extracts metadata and computes partial BLAKE3 for a single file on demand.
pub fn scan_single_file(path: &Path, ext_index: &ExtensionIndex) -> Result<ScannedFile> {
    let canonical = std::fs::canonicalize(path).map_err(|e| Error::io(path, e))?;
    let meta = std::fs::metadata(&canonical).map_err(|e| Error::io(&canonical, e))?;

    if !meta.is_file() {
        return Err(Error::InvalidArgument(format!(
            "not a regular file: {}",
            canonical.display()
        )));
    }

    let media_type = ext_index
        .classify_path(&canonical)
        .unwrap_or(MediaType::Other);
    let path_str = canonical.to_string_lossy().into_owned();
    let filename = canonical
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();

    let (size_bytes, mtime_ns, dev_id, inode) = extract_stat(&meta);
    let blake3_partial = compute_partial_blake3(&canonical, size_bytes)?;

    Ok(ScannedFile {
        path: path_str,
        filename,
        media_type,
        size_bytes: size_bytes as i64,
        mtime_ns,
        dev_id,
        inode,
        blake3_partial,
    })
}

/// Walks the given canonicalized roots, skipping files whose `(size_bytes, mtime_ns)`
/// already match `existing`, and hashes new/modified files in parallel with Rayon.
pub fn scan_roots(
    roots: &[PathBuf],
    config: &Config,
    existing: &HashMap<String, (i64, i64)>,
) -> ScanBatch {
    let ext_index = config.extension_index();
    let mut batch = ScanBatch::default();
    let mut candidates = Vec::new();

    for root in roots {
        let mut builder = WalkBuilder::new(root);
        builder
            .hidden(!config.include_hidden)
            .ignore(config.respect_ignore)
            .git_ignore(config.respect_gitignore)
            .git_global(config.respect_gitignore)
            .git_exclude(config.respect_gitignore)
            .follow_links(false);

        if !config.ignore_patterns.is_empty() {
            let mut overrides = OverrideBuilder::new(root);
            for pat in &config.ignore_patterns {
                let negated = format!("!{pat}");
                if let Err(e) = overrides.add(&negated) {
                    batch
                        .warnings
                        .push(format!("invalid ignore pattern '{pat}': {e}"));
                }
            }
            match overrides.build() {
                Ok(ov) => {
                    builder.overrides(ov);
                }
                Err(e) => {
                    batch
                        .warnings
                        .push(format!("failed to build ignore overrides: {e}"));
                }
            }
        }

        for entry_res in builder.build() {
            let entry = match entry_res {
                Ok(e) => e,
                Err(e) => {
                    batch.warnings.push(format!("walk error: {e}"));
                    continue;
                }
            };

            let Some(file_type) = entry.file_type() else {
                continue;
            };
            if !file_type.is_file() {
                continue;
            }

            let path = entry.path();
            let Some(media_type) = ext_index.classify_path(path) else {
                continue;
            };

            let meta = match entry.metadata() {
                Ok(m) => m,
                Err(e) => {
                    batch
                        .warnings
                        .push(format!("metadata error ({}): {e}", path.display()));
                    continue;
                }
            };

            let path_str = path.to_string_lossy().into_owned();
            batch.seen_paths.insert(path_str.clone());
            batch.scanned += 1;

            let (size_bytes, mtime_ns, dev_id, inode) = extract_stat(&meta);
            let size_i64 = size_bytes as i64;

            if existing.get(&path_str) == Some(&(size_i64, mtime_ns)) {
                batch.unchanged += 1;
                continue;
            }

            let filename = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();

            candidates.push(CandidateFile {
                path_buf: path.to_path_buf(),
                path: path_str,
                filename,
                media_type,
                size_bytes,
                mtime_ns,
                dev_id,
                inode,
            });
        }
    }

    let results: Vec<std::result::Result<ScannedFile, String>> = candidates
        .into_par_iter()
        .map(|cand| match compute_partial_blake3(&cand.path_buf, cand.size_bytes) {
            Ok(hash) => Ok(ScannedFile {
                path: cand.path,
                filename: cand.filename,
                media_type: cand.media_type,
                size_bytes: cand.size_bytes as i64,
                mtime_ns: cand.mtime_ns,
                dev_id: cand.dev_id,
                inode: cand.inode,
                blake3_partial: hash,
            }),
            Err(e) => Err(format!("hash error ({}): {e}", cand.path_buf.display())),
        })
        .collect();

    for res in results {
        match res {
            Ok(sf) => batch.hashed.push(sf),
            Err(warn) => batch.warnings.push(warn),
        }
    }

    batch
}

#[cfg(unix)]
fn extract_stat(meta: &std::fs::Metadata) -> (u64, i64, Option<i64>, Option<i64>) {
    use std::os::unix::fs::MetadataExt;
    let size = meta.size();
    let mtime_ns = meta
        .mtime()
        .saturating_mul(1_000_000_000)
        .saturating_add(meta.mtime_nsec());
    let dev_id = Some(meta.dev() as i64);
    let inode = Some(meta.ino() as i64);
    (size, mtime_ns, dev_id, inode)
}

#[cfg(not(unix))]
fn extract_stat(meta: &std::fs::Metadata) -> (u64, i64, Option<i64>, Option<i64>) {
    let size = meta.len();
    let mtime_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as i64)
        .unwrap_or(0);
    (size, mtime_ns, None, None)
}
