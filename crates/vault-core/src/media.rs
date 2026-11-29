use crate::migrate::{recount_tag_usage, sync_fts_row};
use crate::thumbnail::{self, VideoBackend};
use crate::{
    Category, Error, ImportOptions, ImportProgress, ImportResult, Library, MediaItem, MediaType,
    MediaUpdate, Result, Tag,
};
use rusqlite::{params, Connection, Row};
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

pub const MEDIA_COLS: &str = "m.id, m.title, m.original_filename, m.file_path, m.media_type, \
    m.mime_type, m.file_size, m.width, m.height, m.duration, m.thumbnail_path, m.category_id, \
    m.memo, m.favorite, m.rating, m.captured_at, m.created_at, m.updated_at, \
    (SELECT GROUP_CONCAT(t.name, ',') FROM media_tags mt JOIN tags t ON t.id = mt.tag_id \
     WHERE mt.media_id = m.id) AS tag_names";

/// snake_case SQL row -> MediaItem (v0.1.0's `mapRow`). Column order = MEDIA_COLS.
pub fn map_row(r: &Row<'_>) -> rusqlite::Result<MediaItem> {
    let kind: String = r.get(4)?;
    let tags: Option<String> = r.get(18)?;
    Ok(MediaItem {
        id: r.get(0)?,
        title: r.get(1)?,
        original_filename: r.get(2)?,
        file_path: r.get(3)?,
        media_type: MediaType::parse(&kind).unwrap_or(MediaType::Image),
        mime_type: r.get(5)?,
        file_size: r.get(6)?,
        width: r.get(7)?,
        height: r.get(8)?,
        duration: r.get(9)?,
        thumbnail_path: r.get(10)?,
        category_id: r.get(11)?,
        memo: r.get(12)?,
        favorite: r.get::<_, i64>(13)? != 0,
        rating: r.get(14)?,
        captured_at: r.get(15)?,
        created_at: r.get(16)?,
        updated_at: r.get(17)?,
        tags: tags
            .map(|s| s.split(',').filter(|t| !t.is_empty()).map(String::from).collect())
            .unwrap_or_default(),
    })
}

pub fn get(conn: &Connection, id: &str) -> Result<Option<MediaItem>> {
    let sql = format!("SELECT {MEDIA_COLS} FROM media m WHERE m.id = ?1");
    match conn.query_row(&sql, [id], map_row) {
        Ok(m) => Ok(Some(m)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Returns (items, total). Newest first, like v0.1.0.
pub fn list(
    conn: &Connection,
    category_id: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<(Vec<MediaItem>, i64)> {
    let (where_sql, args): (&str, Vec<&str>) = match category_id {
        Some(c) => ("WHERE m.category_id = ?1", vec![c]),
        None => ("", vec![]),
    };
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

fn set_tags(conn: &Connection, media_id: &str, tags: &[String]) -> Result<()> {
    conn.execute("DELETE FROM media_tags WHERE media_id = ?1", [media_id])?;
    for name in tags.iter().map(|t| t.trim()).filter(|t| !t.is_empty()) {
        let existing: Option<String> =
            conn.query_row("SELECT id FROM tags WHERE name = ?1", [name], |r| r.get(0)).ok();
        let tag_id = match existing {
            Some(id) => id,
            None => {
                let id = uuid::Uuid::new_v4().to_string();
                conn.execute("INSERT INTO tags (id, name) VALUES (?1, ?2)", params![id, name])?;
                id
            }
        };
        conn.execute(
            "INSERT OR IGNORE INTO media_tags (media_id, tag_id) VALUES (?1, ?2)",
            params![media_id, tag_id],
        )?;
    }
    recount_tag_usage(conn)?;
    sync_fts_row(conn, media_id)?;
    Ok(())
}

pub fn update_tags(conn: &Connection, media_id: &str, tags: &[String]) -> Result<()> {
    set_tags(conn, media_id, tags)
}

/// Add tags without removing existing ones (bulk edit).
pub fn append_tags(conn: &Connection, media_id: &str, extra: &[String]) -> Result<()> {
    let mut all = get(conn, media_id)?.map(|m| m.tags).unwrap_or_default();
    for t in extra {
        if !all.contains(t) {
            all.push(t.clone());
        }
    }
    set_tags(conn, media_id, &all)
}

pub fn update(conn: &Connection, id: &str, u: &MediaUpdate) -> Result<()> {
    if let Some(v) = &u.title {
        conn.execute("UPDATE media SET title = ?1 WHERE id = ?2", params![v, id])?;
    }
    if let Some(v) = &u.category_id {
        conn.execute("UPDATE media SET category_id = ?1 WHERE id = ?2", params![v, id])?;
    }
    if let Some(v) = &u.memo {
        conn.execute("UPDATE media SET memo = ?1 WHERE id = ?2", params![v, id])?;
    }
    if let Some(v) = u.favorite {
        conn.execute("UPDATE media SET favorite = ?1 WHERE id = ?2", params![v as i64, id])?;
    }
    if let Some(v) = u.rating {
        conn.execute(
            "UPDATE media SET rating = ?1 WHERE id = ?2",
            params![v.clamp(0, 5), id],
        )?;
    }
    if let Some(v) = &u.captured_at {
        conn.execute("UPDATE media SET captured_at = ?1 WHERE id = ?2", params![v, id])?;
    }
    sync_fts_row(conn, id)
}

/// Delete DB rows, then the stored data (best-effort for folders, like v0.1.0).
pub fn delete(conn: &Connection, lib: &Library, id: &str) -> Result<()> {
    let Some(item) = get(conn, id)? else { return Ok(()) };
    let rowid: i64 = conn.query_row("SELECT rowid FROM media WHERE id = ?1", [id], |r| r.get(0))?;
    conn.execute("DELETE FROM media_fts WHERE rowid = ?1", [rowid])?;
    conn.execute("DELETE FROM media WHERE id = ?1", [id])?;
    recount_tag_usage(conn)?;
    lib.delete(conn, &item.file_path, item.thumbnail_path.as_deref())
}

/// Replace the thumbnail with caller-provided JPEG bytes ("use this frame").
pub fn set_thumbnail(conn: &Connection, lib: &Library, id: &str, jpeg: &[u8]) -> Result<String> {
    let r = lib.store_thumbnail(conn, id, jpeg)?;
    conn.execute("UPDATE media SET thumbnail_path = ?1 WHERE id = ?2", params![r, id])?;
    Ok(r)
}

// ---- import ---------------------------------------------------------------

pub fn collect_media_files(root: &Path) -> Vec<PathBuf> {
    WalkDir::new(root)
        .into_iter()
        .filter_map(|e| e.ok()) // unreadable dirs are skipped silently
        .filter(|e| e.file_type().is_file() && thumbnail::classify(e.path()).is_some())
        .map(|e| e.into_path())
        .collect()
}

pub fn import_files(
    conn: &Connection,
    lib: &Library,
    video: &dyn VideoBackend,
    files: &[PathBuf],
    opts: &ImportOptions,
    progress: &mut dyn FnMut(ImportProgress),
) -> ImportResult {
    let mut result = ImportResult::default();
    for (i, src) in files.iter().enumerate() {
        let name = src.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        progress(ImportProgress { current: i + 1, total: files.len(), filename: name.clone() });
        match import_one(conn, lib, video, src, opts) {
            Ok(id) => result.imported.push(id),
            Err(_) => result.failed.push(name),
        }
    }
    result
}

fn import_one(
    conn: &Connection,
    lib: &Library,
    video: &dyn VideoBackend,
    src: &Path,
    opts: &ImportOptions,
) -> Result<String> {
    let kind = thumbnail::classify(src).ok_or_else(|| Error::Other("unsupported".into()))?;
    let id = uuid::Uuid::new_v4().to_string();

    // Probe and thumbnail from the source first, then store.
    let (probe, thumb) = match kind {
        MediaType::Image => (thumbnail::probe_image(src), thumbnail::image_thumbnail(src)),
        MediaType::Video => (video.probe(src), video.thumbnail(src)),
    };
    let file_ref = lib.store_media(conn, &id, src, kind)?;
    let thumb_ref = match &thumb {
        Some(bytes) => lib.store_thumbnail(conn, &id, bytes).ok(),
        None => None,
    };

    let original = src.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let title = opts.title.clone().unwrap_or_else(|| {
        src.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| original.clone())
    });
    let size = std::fs::metadata(src)?.len() as i64;

    let ins = conn.execute(
        "INSERT INTO media (id, title, original_filename, file_path, media_type, mime_type, file_size,
            width, height, duration, thumbnail_path, category_id, memo, favorite, rating, captured_at)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16)",
        params![
            id, title, original, file_ref, kind.as_str(), thumbnail::mime_for(src), size,
            probe.width, probe.height, probe.duration, thumb_ref,
            opts.category_id, opts.memo, opts.favorite as i64, opts.rating.clamp(0, 5), opts.captured_at,
        ],
    );
    if let Err(e) = ins {
        let _ = lib.delete(conn, &file_ref, thumb_ref.as_deref());
        return Err(e.into());
    }
    set_tags(conn, &id, &opts.tags)?;
    Ok(id)
}

// ---- categories & tags ----------------------------------------------------

pub fn list_categories(conn: &Connection) -> Result<Vec<Category>> {
    let mut st = conn.prepare(
        "SELECT id, name, parent_id, sort_order FROM categories ORDER BY sort_order, name",
    )?;
    let rows = st.query_map([], |r| {
        Ok(Category { id: r.get(0)?, name: r.get(1)?, parent_id: r.get(2)?, sort_order: r.get(3)? })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn create_category(conn: &Connection, name: &str, parent_id: Option<&str>) -> Result<Category> {
    let id = uuid::Uuid::new_v4().to_string();
    conn.execute(
        "INSERT INTO categories (id, name, parent_id) VALUES (?1, ?2, ?3)",
        params![id, name, parent_id],
    )?;
    Ok(Category { id, name: name.into(), parent_id: parent_id.map(String::from), sort_order: 0 })
}

pub fn rename_category(conn: &Connection, id: &str, name: &str) -> Result<()> {
    conn.execute("UPDATE categories SET name = ?1 WHERE id = ?2", params![name, id])?;
    Ok(())
}

pub fn delete_category(conn: &Connection, id: &str) -> Result<()> {
    conn.execute("DELETE FROM categories WHERE id = ?1", [id])?;
    Ok(())
}

pub fn list_tags(conn: &Connection) -> Result<Vec<Tag>> {
    let mut st = conn
        .prepare("SELECT id, name, usage_count FROM tags ORDER BY usage_count DESC, name")?;
    let rows =
        st.query_map([], |r| Ok(Tag { id: r.get(0)?, name: r.get(1)?, usage_count: r.get(2)? }))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn delete_tag(conn: &Connection, id: &str) -> Result<()> {
    conn.execute("DELETE FROM tags WHERE id = ?1", [id])?;
    Ok(())
}
