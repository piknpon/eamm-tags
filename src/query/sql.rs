use rusqlite::types::Value;

use crate::db::slash_prefix_bounds;
use crate::query::parser::Expr;

pub struct CompiledWhere {
    pub clause: String,
    pub params: Vec<Value>,
}

pub fn compile_expr(expr: &Expr) -> CompiledWhere {
    let mut sql = String::new();
    let mut params = Vec::new();
    write_expr(expr, &mut sql, &mut params);
    CompiledWhere {
        clause: sql,
        params,
    }
}

fn write_expr(expr: &Expr, out: &mut String, params: &mut Vec<Value>) {
    match expr {
        Expr::Tag(tag) => {
            let (lower, upper) = slash_prefix_bounds(tag);
            out.push_str(
                "EXISTS (SELECT 1 FROM file_tags ft JOIN tags t ON t.id = ft.tag_id \
                 WHERE ft.file_id = f.id AND (t.name = ? OR (t.name >= ? AND t.name < ?)))",
            );
            params.push(Value::Text(tag.clone()));
            params.push(Value::Text(lower));
            params.push(Value::Text(upper));
        }
        Expr::ExactTag(tag) => {
            out.push_str(
                "EXISTS (SELECT 1 FROM file_tags ft JOIN tags t ON t.id = ft.tag_id \
                 WHERE ft.file_id = f.id AND t.name = ?)",
            );
            params.push(Value::Text(tag.clone()));
        }
        Expr::MediaType(mt) => {
            out.push_str("f.media_type = ?");
            params.push(Value::Text(mt.as_str().to_string()));
        }
        Expr::PathContains(substr) => {
            out.push_str("instr(lower(f.path), lower(?)) > 0");
            params.push(Value::Text(substr.clone()));
        }
        Expr::Untagged => {
            out.push_str("NOT EXISTS (SELECT 1 FROM file_tags ft WHERE ft.file_id = f.id)");
        }
        Expr::Not(inner) => {
            out.push_str("NOT (");
            write_expr(inner, out, params);
            out.push(')');
        }
        Expr::And(left, right) => {
            out.push('(');
            write_expr(left, out, params);
            out.push_str(" AND ");
            write_expr(right, out, params);
            out.push(')');
        }
        Expr::Or(left, right) => {
            out.push('(');
            write_expr(left, out, params);
            out.push_str(" OR ");
            write_expr(right, out, params);
            out.push(')');
        }
    }
}
