pub mod lexer;
pub mod parser;
pub mod sql;

use std::collections::HashMap;

use clap::ValueEnum;
use rusqlite::params_from_iter;
use rusqlite::types::Value;
use serde::Serialize;

use crate::config::MediaType;
use crate::db::Database;
use crate::error::Result;
use crate::query::parser::parse_query;
use crate::query::sql::compile_expr;

#[derive(Debug, Clone, Copy, Default, ValueEnum)]
pub enum SortOrder {
    #[default]
    Path,
    Name,
    Mtime,
    Added,
}

impl SortOrder {
    fn order_by_sql(self) -> &'static str {
        match self {
            Self::Path => "f.path ASC",
            Self::Name => "f.filename ASC, f.path ASC",
            Self::Mtime => "f.mtime_ns DESC, f.path ASC",
            Self::Added => "f.created_at DESC, f.path ASC",
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct QueryOptions {
    pub media_type: Option<MediaType>,
    pub sort: SortOrder,
    pub limit: Option<usize>,
    pub include_missing: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct QueryItem {
    pub path: String,
    pub media_type: String,
    pub tags: Vec<String>,
}

impl Database {
    /// Evaluates a query expression and returns matching absolute file paths.
    pub fn query_paths(&self, expr_str: &str, opts: QueryOptions) -> Result<Vec<String>> {
        let (sql, params) = build_file_query("SELECT f.path FROM files f", expr_str, opts)?;
        let mut stmt = self.conn().prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(params), |r| r.get::<_, String>(0))?;
        let mut paths = Vec::new();
        for row in rows {
            paths.push(row?);
        }
        Ok(paths)
    }

    /// Evaluates a query expression and returns structured items with tags attached (for `--json`).
    pub fn query_items(&self, expr_str: &str, opts: QueryOptions) -> Result<Vec<QueryItem>> {
        let (sql, params) = build_file_query(
            "SELECT f.id, f.path, f.media_type FROM files f",
            expr_str,
            opts,
        )?;
        let mut stmt = self.conn().prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(params), |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;

        let mut raw_items = Vec::new();
        for row in rows {
            raw_items.push(row?);
        }

        if raw_items.is_empty() {
            return Ok(Vec::new());
        }

        let ids: Vec<i64> = raw_items.iter().map(|(id, _, _)| *id).collect();
        let mut tags_by_file = self.fetch_tags_for_files(&ids)?;

        let items = raw_items
            .into_iter()
            .map(|(id, path, media_type)| QueryItem {
                path,
                media_type,
                tags: tags_by_file.remove(&id).unwrap_or_default(),
            })
            .collect();

        Ok(items)
    }

    fn fetch_tags_for_files(&self, ids: &[i64]) -> Result<HashMap<i64, Vec<String>>> {
        let mut map: HashMap<i64, Vec<String>> = HashMap::with_capacity(ids.len());
        // Chunk IN-clauses well below SQLite's default variable limit (999 / 32766).
        for chunk in ids.chunks(500) {
            let placeholders = std::iter::repeat_n("?", chunk.len())
                .collect::<Vec<_>>()
                .join(",");
            let sql = format!(
                "SELECT ft.file_id, t.name
                 FROM file_tags ft
                 JOIN tags t ON t.id = ft.tag_id
                 WHERE ft.file_id IN ({placeholders})
                 ORDER BY t.name ASC"
            );
            let mut stmt = self.conn().prepare(&sql)?;
            let params = chunk.iter().copied().map(Value::Integer);
            let rows = stmt.query_map(params_from_iter(params), |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })?;
            for row in rows {
                let (file_id, tag) = row?;
                map.entry(file_id).or_default().push(tag);
            }
        }
        Ok(map)
    }
}

fn build_file_query(
    select_prefix: &str,
    expr_str: &str,
    opts: QueryOptions,
) -> Result<(String, Vec<Value>)> {
    let ast = parse_query(expr_str)?;
    let mut clauses = Vec::new();
    let mut params = Vec::new();

    if !opts.include_missing {
        clauses.push("f.missing_since IS NULL".to_string());
    }
    if let Some(mt) = opts.media_type {
        clauses.push("f.media_type = ?".to_string());
        params.push(Value::Text(mt.as_str().to_string()));
    }
    if let Some(expr) = ast {
        let compiled = compile_expr(&expr);
        clauses.push(format!("({})", compiled.clause));
        params.extend(compiled.params);
    }

    let mut sql = String::from(select_prefix);
    if !clauses.is_empty() {
        sql.push_str(" WHERE ");
        sql.push_str(&clauses.join(" AND "));
    }
    sql.push_str(" ORDER BY ");
    sql.push_str(opts.sort.order_by_sql());

    if let Some(limit) = opts.limit {
        sql.push_str(" LIMIT ?");
        params.push(Value::Integer(limit as i64));
    }

    Ok((sql, params))
}
