use std::collections::HashSet;
use std::path::{Path, PathBuf};

use clap::ValueEnum;
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum MediaType {
    Image,
    Video,
    Audio,
    Other,
}

impl MediaType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Video => "video",
            Self::Audio => "audio",
            Self::Other => "other",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "image" | "img" => Some(Self::Image),
            "video" | "vid" => Some(Self::Video),
            "audio" | "aud" => Some(Self::Audio),
            "other" => Some(Self::Other),
            _ => None,
        }
    }
}

impl std::fmt::Display for MediaType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct MediaExtensions {
    pub image: Vec<String>,
    pub video: Vec<String>,
    pub audio: Vec<String>,
}

impl Default for MediaExtensions {
    fn default() -> Self {
        Self {
            image: vec![
                "jpg", "jpeg", "png", "webp", "gif", "jxl", "avif", "heic", "heif", "bmp", "tif",
                "tiff", "svg", "svgz", "qoi", "ico", "exr", "hdr", "tga", "pnm",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
            video: vec![
                "mp4", "mkv", "webm", "mov", "avi", "m4v", "wmv", "flv", "ts", "mts", "m2ts",
                "ogv", "3gp",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
            audio: vec![
                "mp3", "flac", "ogg", "opus", "wav", "m4a", "aac", "wma", "wv", "aiff", "alac",
                "ape",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub database_path: Option<PathBuf>,
    pub roots: Vec<PathBuf>,
    pub prune_days: u64,
    pub respect_gitignore: bool,
    pub respect_ignore: bool,
    pub include_hidden: bool,
    pub ignore_patterns: Vec<String>,
    pub extensions: MediaExtensions,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            database_path: None,
            roots: Vec::new(),
            prune_days: 30,
            respect_gitignore: false,
            respect_ignore: true,
            include_hidden: false,
            ignore_patterns: vec![
                ".git".to_string(),
                "node_modules".to_string(),
                "target".to_string(),
            ],
            extensions: MediaExtensions::default(),
        }
    }
}

/// Precomputed lowercase extension lookup table for fast classification during scans.
#[derive(Debug, Clone)]
pub struct ExtensionIndex {
    image: HashSet<String>,
    video: HashSet<String>,
    audio: HashSet<String>,
}

impl ExtensionIndex {
    pub fn from_config(cfg: &MediaExtensions) -> Self {
        let norm = |list: &[String]| -> HashSet<String> {
            list.iter()
                .map(|e| e.trim().trim_start_matches('.').to_ascii_lowercase())
                .filter(|e| !e.is_empty())
                .collect()
        };

        Self {
            image: norm(&cfg.image),
            video: norm(&cfg.video),
            audio: norm(&cfg.audio),
        }
    }

    pub fn classify_path(&self, path: &Path) -> Option<MediaType> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        if self.image.contains(&ext) {
            Some(MediaType::Image)
        } else if self.video.contains(&ext) {
            Some(MediaType::Video)
        } else if self.audio.contains(&ext) {
            Some(MediaType::Audio)
        } else {
            None
        }
    }
}

impl Config {
    pub fn load(override_path: Option<&Path>) -> Result<Self> {
        let path = match override_path {
            Some(p) => p.to_path_buf(),
            None => default_config_path(),
        };

        if !path.exists() {
            if override_path.is_some() {
                return Err(Error::PathNotFound(path));
            }
            return Ok(Self::default());
        }

        let raw = std::fs::read_to_string(&path).map_err(|e| Error::io(&path, e))?;
        toml::from_str(&raw).map_err(|e| Error::Config {
            path,
            message: e.to_string(),
        })
    }

    pub fn resolved_database_path(&self, cli_override: Option<&Path>) -> PathBuf {
        if let Some(p) = cli_override {
            return expand_tilde(p);
        }
        if let Some(p) = &self.database_path {
            return expand_tilde(p);
        }
        default_database_path()
    }

    pub fn extension_index(&self) -> ExtensionIndex {
        ExtensionIndex::from_config(&self.extensions)
    }
}

pub fn default_config_path() -> PathBuf {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        if !xdg.is_empty() {
            return PathBuf::from(xdg).join("eamm-tags").join("config.toml");
        }
    }
    if let Some(dirs) = ProjectDirs::from("", "", "eamm-tags") {
        return dirs.config_dir().join("config.toml");
    }
    PathBuf::from("eamm-tags.toml")
}

pub fn default_database_path() -> PathBuf {
    if let Ok(xdg) = std::env::var("XDG_DATA_HOME") {
        if !xdg.is_empty() {
            return PathBuf::from(xdg).join("eamm-tags").join("index.db");
        }
    }
    if let Some(dirs) = ProjectDirs::from("", "", "eamm-tags") {
        return dirs.data_local_dir().join("index.db");
    }
    PathBuf::from("index.db")
}

pub fn expand_tilde(path: &Path) -> PathBuf {
    let Some(s) = path.to_str() else {
        return path.to_path_buf();
    };
    if let Some(rest) = s.strip_prefix("~/") {
        if let Ok(home) = std::env::var("HOME") {
            return PathBuf::from(home).join(rest);
        }
    } else if s == "~" {
        if let Ok(home) = std::env::var("HOME") {
            return PathBuf::from(home);
        }
    }
    path.to_path_buf()
}
