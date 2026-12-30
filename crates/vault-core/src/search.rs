//! v0.1.0-compatible search: free text (LIKE) + `key:[op]value` filters.

use crate::media::{map_row, MEDIA_COLS};
use crate::{MediaItem, Result};
use rusqlite::types::Value;
use rusqlite::Connection;

#[derive(Debug, PartialEq)]
pub struct Parsed {
    pub text: Vec<String>,
    pub filters: Vec<(String, String)>,
}

pub fn parse(query: &str) -> Parsed {
    let mut p = Parsed { text: vec![], filters: vec![] };
    for tok in query.split_whitespace() {
        match tok.split_once(':') {
            Some((k, v))
                if !v.is_empty()
                    && matches!(
                        k.to_ascii_lowercase().as_str(),
                        "tag" | "type" | "favorite" | "width" | "height" | "rating" | "date" | "category"
                    ) =>
            {
                p.filters.push((k.to_ascii_lowercase(), v.to_string()));
            }
            _ => p.text.push(tok.to_string()),
        }
    }
    p
}

fn split_op(v: &str) -> (&'static str, &str) {
    for op in [">=", "<=", ">", "<"] {
        if let Some(rest) = v.strip_prefix(op) {
            return (match op { ">=" => ">=", "<=" => "<=", ">" => ">", _ => "<" }, rest);
        }
    }
    ("=", v)
}

pub fn search(conn: &Connection, query: &str, limit: i64, offset: i64) -> Result<(Vec<MediaItem>, i64)> {
    search_in_category(conn, query, None, limit, offset)
}

/// Like [`search`], but only within one category when `category_id` is given.
pub fn search_in_category(
    conn: &Connection,
    query: &str,
    category_id: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<MediaItem>, i64)> {
    let p = parse(query);
    let mut conds: Vec<String> = vec![];
    let mut args: Vec<Value> = vec![];

    for t in &p.text {
        let like = format!("%{t}%");
        conds.push(
            "(m.title LIKE ? OR m.original_filename LIKE ? OR m.memo LIKE ? OR EXISTS \
             (SELECT 1 FROM media_tags mt JOIN tags t ON t.id = mt.tag_id WHERE mt.media_id = m.id AND t.name LIKE ?) \
             OR EXISTS (SELECT 1 FROM categories c WHERE c.id = m.category_id AND c.name LIKE ?))"
                .into(),
        );
        for _ in 0..5 {
            args.push(Value::Text(like.clone()));
        }
    }
    for (k, v) in &p.filters {
        match k.as_str() {
            "tag" => {
                conds.push("EXISTS (SELECT 1 FROM media_tags mt JOIN tags t ON t.id = mt.tag_id WHERE mt.media_id = m.id AND t.name = ?)".into());
                args.push(Value::Text(v.clone()));
            }
            "category" => {
                conds.push("EXISTS (SELECT 1 FROM categories c WHERE c.id = m.category_id AND c.name = ?)".into());
                args.push(Value::Text(v.clone()));
            }
            "type" => {
                conds.push("m.media_type = ?".into());
                args.push(Value::Text(v.clone()));
            }
            "favorite" => {
                conds.push("m.favorite = ?".into());
                args.push(Value::Integer((v == "true" || v == "1") as i64));
            }
            "width" | "height" | "rating" => {
                let (op, rest) = split_op(v);
                if let Ok(n) = rest.parse::<i64>() {
                    conds.push(format!("m.{k} {op} ?"));
                    args.push(Value::Integer(n));
                }
            }
            "date" => {
                if let Some((a, b)) = v.split_once("..") {
                    conds.push("m.captured_at BETWEEN ? AND ?".into());
                    args.push(Value::Text(a.into()));
                    args.push(Value::Text(format!("{b}\u{10ffff}")));
                } else {
                    conds.push("m.captured_at LIKE ?".into());
                    args.push(Value::Text(format!("{v}%")));
                }
            }
            _ => {}
        }
    }
    if let Some(id) = category_id {
        conds.push("m.category_id = ?".into());
        args.push(Value::Text(id.into()));
    }
    let where_sql = if conds.is_empty() { String::new() } else { format!("WHERE {}", conds.join(" AND ")) };
    let total: i64 = conn.query_row(
        &format!("SELECT COUNT(*) FROM media m {where_sql}"),
        rusqlite::params_from_iter(args.iter()),
        |r| r.get(0),
    )?;
    let sql = format!(
        "SELECT {MEDIA_COLS} FROM media m {where_sql} ORDER BY m.created_at DESC LIMIT {limit} OFFSET {offset}"
    );
    let mut st = conn.prepare(&sql)?;
    let items = st
        .query_map(rusqlite::params_from_iter(args.iter()), map_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok((items, total))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_filters_and_text() {
        let p = parse("cat tag:x width:>=1920 foo:bar");
        assert_eq!(p.text, vec!["cat", "foo:bar"]);
        assert_eq!(p.filters.len(), 2);
    }
}
