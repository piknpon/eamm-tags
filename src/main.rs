use std::io::{self, BufWriter, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;

use eamm_tags::cli::{Cli, Command};
use eamm_tags::config::{expand_tilde, Config};
use eamm_tags::db::files::IndexOptions;
use eamm_tags::db::tags::TagModifier;
use eamm_tags::db::Database;
use eamm_tags::error::{Error, Result};
use eamm_tags::query::QueryOptions;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            let _ = writeln!(io::stderr(), "eamm-tags: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    let config = Config::load(cli.config.as_deref())?;
    let db_path = config.resolved_database_path(cli.db.as_deref());
    let mut db = Database::open(&db_path)?;

    match cli.command {
        Command::Index {
            paths,
            prune,
            dry_run,
            quiet,
            json,
        } => {
            let roots = resolve_index_roots(paths, &config)?;
            let prune_days = match prune {
                None => None,
                Some(ref v) if v == "default" => Some(config.prune_days),
                Some(ref v) => Some(v.parse::<u64>().map_err(|_| {
                    Error::InvalidArgument(format!("invalid --prune days value: '{v}'"))
                })?),
            };

            let report = db.index_roots(
                &roots,
                &config,
                IndexOptions {
                    prune_days,
                    dry_run,
                },
            )?;

            if json {
                write_json(&report)?;
            } else if !quiet {
                for w in &report.warnings {
                    let _ = writeln!(io::stderr(), "warning: {w}");
                }
                let mut out = BufWriter::new(io::stdout().lock());
                writeln!(
                    out,
                    "indexed {} files (unchanged: {}, inserted: {}, updated: {}, reconciled: {}, missing: {}, pruned: {})",
                    report.scanned,
                    report.unchanged,
                    report.inserted,
                    report.updated,
                    report.reconciled,
                    report.marked_missing,
                    report.pruned
                )
                .map_err(Error::io_plain)?;
                out.flush().map_err(Error::io_plain)?;
            }
        }

        Command::Tag { quiet, json, args } => {
            let (raw_mods, files) = split_tag_args(&args)?;
            let parsed_mods: Vec<TagModifier> = raw_mods
                .iter()
                .map(|m| TagModifier::parse(m))
                .collect::<Result<Vec<_>>>()?;

            let report = db.apply_tags(&parsed_mods, &files, &config)?;
            if json {
                write_json(&report)?;
            } else if !quiet {
                let mut out = BufWriter::new(io::stdout().lock());
                writeln!(
                    out,
                    "tagged {} files (+{}, -{})",
                    report.files_processed, report.tags_added, report.tags_removed
                )
                .map_err(Error::io_plain)?;
                out.flush().map_err(Error::io_plain)?;
            }
        }

        Command::Q {
            expr,
            media_type,
            json,
            sort,
            limit,
            include_missing,
        } => {
            let opts = QueryOptions {
                media_type,
                sort,
                limit,
                include_missing,
            };

            if json {
                let items = db.query_items(&expr, opts)?;
                write_json(&items)?;
            } else {
                let paths = db.query_paths(&expr, opts)?;
                let mut out = BufWriter::new(io::stdout().lock());
                for path in paths {
                    writeln!(out, "{path}").map_err(Error::io_plain)?;
                }
                out.flush().map_err(Error::io_plain)?;
            }
        }

        Command::Tags {
            prefix,
            hierarchy,
            flat,
            json,
        } => {
            let tags = if hierarchy {
                db.list_tags_hierarchical(prefix.as_deref())?
            } else {
                db.list_tags(prefix.as_deref())?
            };
            if json {
                write_json(&tags)?;
            } else {
                let mut out = BufWriter::new(io::stdout().lock());
                for tc in tags {
                    if flat {
                        writeln!(out, "{}\t{}", tc.name, tc.count).map_err(Error::io_plain)?;
                    } else {
                        writeln!(out, "{:<40} {:>6}", tc.name, tc.count)
                            .map_err(Error::io_plain)?;
                    }
                }
                out.flush().map_err(Error::io_plain)?;
            }
        }

        Command::ListDir { dir, json } => {
            let map = db.list_dir(&dir)?;
            if json {
                write_json(&map)?;
            } else {
                let mut out = BufWriter::new(io::stdout().lock());
                for (name, tags) in map {
                    writeln!(out, "{name}\t{}", tags.join(",")).map_err(Error::io_plain)?;
                }
                out.flush().map_err(Error::io_plain)?;
            }
        }

        Command::Mv { from, to, quiet } => {
            let report = db.move_path(&from, &to)?;
            if !quiet {
                let mut out = BufWriter::new(io::stdout().lock());
                writeln!(out, "updated {} tracked paths", report.updated_files)
                    .map_err(Error::io_plain)?;
                out.flush().map_err(Error::io_plain)?;
            }
        }

        Command::TagRename {
            old,
            new,
            recursive,
        } => {
            let count = db.rename_tag(&old, &new, recursive)?;
            let mut out = BufWriter::new(io::stdout().lock());
            writeln!(out, "renamed {count} tags").map_err(Error::io_plain)?;
            out.flush().map_err(Error::io_plain)?;
        }

        Command::TagRm { tag, recursive } => {
            let count = db.remove_tag(&tag, recursive)?;
            let mut out = BufWriter::new(io::stdout().lock());
            writeln!(out, "removed {count} tags").map_err(Error::io_plain)?;
            out.flush().map_err(Error::io_plain)?;
        }

        Command::Status { json } => {
            let status = db.status()?;
            if json {
                write_json(&status)?;
            } else {
                let mut out = BufWriter::new(io::stdout().lock());
                if let Some(p) = &status.database_path {
                    writeln!(out, "database:      {p}").map_err(Error::io_plain)?;
                }
                if let Some(bytes) = status.database_bytes {
                    writeln!(out, "size:          {bytes} bytes").map_err(Error::io_plain)?;
                }
                writeln!(out, "active files:  {}", status.active_files).map_err(Error::io_plain)?;
                writeln!(out, "missing files: {}", status.missing_files)
                    .map_err(Error::io_plain)?;
                writeln!(out, "tags:          {}", status.tags).map_err(Error::io_plain)?;
                writeln!(out, "associations:  {}", status.file_tags).map_err(Error::io_plain)?;
                for (mt, cnt) in &status.by_media_type {
                    writeln!(out, "  {mt:<11}  {cnt}").map_err(Error::io_plain)?;
                }
                out.flush().map_err(Error::io_plain)?;
            }
        }
    }

    Ok(())
}

fn split_tag_args(args: &[String]) -> Result<(Vec<String>, Vec<PathBuf>)> {
    if let Some(sep_idx) = args.iter().position(|a| a == "--") {
        let mods = args[..sep_idx].to_vec();
        let files = args[sep_idx + 1..]
            .iter()
            .map(PathBuf::from)
            .collect();
        return Ok((mods, files));
    }

    // Without `--`, collect leading `+tag` / `-tag` modifiers until the first file path.
    let split_idx = args
        .iter()
        .position(|a| !a.starts_with('+') && !a.starts_with('-'))
        .unwrap_or(args.len());

    let mods = args[..split_idx].to_vec();
    let files = args[split_idx..].iter().map(PathBuf::from).collect();
    Ok((mods, files))
}

fn resolve_index_roots(cli_paths: Vec<PathBuf>, config: &Config) -> Result<Vec<PathBuf>> {
    if !cli_paths.is_empty() {
        return Ok(cli_paths.into_iter().map(|p| expand_tilde(&p)).collect());
    }
    if !config.roots.is_empty() {
        return Ok(config.roots.iter().map(|p| expand_tilde(p)).collect());
    }
    let cwd = std::env::current_dir().map_err(Error::io_plain)?;
    Ok(vec![cwd])
}

fn write_json<T: serde::Serialize>(val: &T) -> Result<()> {
    let mut out = BufWriter::new(io::stdout().lock());
    serde_json::to_writer(&mut out, val)?;
    writeln!(out).map_err(Error::io_plain)?;
    out.flush().map_err(Error::io_plain)?;
    Ok(())
}
