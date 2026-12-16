use std::path::PathBuf;

use clap::{Parser, Subcommand};

use crate::config::MediaType;
use crate::query::SortOrder;

#[derive(Debug, Parser)]
#[command(
    name = "eamm-tags",
    version,
    about = "Fast, lightweight hierarchical multimedia tagger for Familia Eamm Shell"
)]
pub struct Cli {
    /// Override SQLite database path (default: ~/.local/share/eamm-tags/index.db)
    #[arg(long, global = true, value_name = "PATH")]
    pub db: Option<PathBuf>,

    /// Override config file path (default: ~/.config/eamm-tags/config.toml)
    #[arg(long, global = true, value_name = "PATH")]
    pub config: Option<PathBuf>,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Scan and index multimedia files, reconciling moved files by inode/BLAKE3
    Index {
        /// Directories to scan (defaults to configured `roots` or current directory)
        paths: Vec<PathBuf>,

        /// Prune records missing for at least DAYS days (defaults to config `prune_days` if flag given without value)
        #[arg(long, num_args = 0..=1, default_missing_value = "default", value_name = "DAYS")]
        prune: Option<String>,

        /// Preview changes without writing to the database
        #[arg(long)]
        dry_run: bool,

        /// Suppress summary output
        #[arg(short, long)]
        quiet: bool,

        /// Output JSON report
        #[arg(long)]
        json: bool,
    },

    /// Apply (+tag) or remove (-tag) tags on one or more files
    Tag {
        /// Suppress summary output
        #[arg(short, long)]
        quiet: bool,

        /// Output JSON report
        #[arg(long)]
        json: bool,

        /// Tag modifiers (`+viajes/peru`, `-borrador`), optionally separated from files by `--`
        #[arg(
            required = true,
            allow_hyphen_values = true,
            trailing_var_arg = true,
            value_name = "MODIFIERS... -- FILES..."
        )]
        args: Vec<String>,
    },

    /// Query files using boolean and hierarchical tag expressions
    #[command(alias = "query")]
    Q {
        /// Boolean query expression (e.g. "(viajes/peru OR viajes/bolivia) AND NOT borrador")
        #[arg(default_value = "")]
        expr: String,

        /// Filter by media type
        #[arg(short = 't', long = "type", value_enum)]
        media_type: Option<MediaType>,

        /// Output JSON array with metadata and tags
        #[arg(long)]
        json: bool,

        /// Sort order for results
        #[arg(long, value_enum, default_value_t = SortOrder::Path)]
        sort: SortOrder,

        /// Limit maximum number of results
        #[arg(short = 'n', long)]
        limit: Option<usize>,

        /// Include files currently marked as missing on disk
        #[arg(long)]
        include_missing: bool,
    },

    /// List registered tags with active file counts
    Tags {
        /// Filter to tags under a specific prefix (e.g. `viajes`)
        #[arg(long)]
        prefix: Option<String>,

        /// Roll up counts across parent/subtag hierarchy (synthesizing parent prefixes)
        #[arg(short = 'H', long)]
        hierarchy: bool,

        /// Output `tag\tcount` lines (ideal for fzf)
        #[arg(long)]
        flat: bool,

        /// Output JSON array
        #[arg(long)]
        json: bool,
    },

    /// List tags for all tagged files directly inside a directory (for Yazi Linemode)
    ListDir {
        /// Directory to inspect (defaults to current directory)
        #[arg(default_value = ".")]
        dir: PathBuf,

        /// Output JSON map (`filename -> [tags]`)
        #[arg(long)]
        json: bool,
    },

    /// Update tracked paths when a file or directory is moved/renamed externally
    Mv {
        /// Original path
        from: PathBuf,

        /// New destination path
        to: PathBuf,

        /// Suppress summary output
        #[arg(short, long)]
        quiet: bool,
    },

    /// Rename a tag (and optionally all subtags under it)
    TagRename {
        /// Existing tag name
        old: String,

        /// New tag name
        new: String,

        /// Also rename all subtags (`old/*` -> `new/*`)
        #[arg(short, long)]
        recursive: bool,
    },

    /// Remove a tag (and optionally all subtags under it) from the taxonomy
    TagRm {
        /// Tag name to delete
        tag: String,

        /// Also remove all subtags (`tag/*`)
        #[arg(short, long)]
        recursive: bool,
    },

    /// Show database statistics and health summary
    Status {
        /// Output JSON summary
        #[arg(long)]
        json: bool,
    },
}
