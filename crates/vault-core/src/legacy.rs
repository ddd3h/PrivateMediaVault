//! Copy an existing library into a new one: v0.1.0 folder -> encrypted library, or one encrypted
//! library -> another (e.g. single file -> encrypted folder). Never touches or deletes the source,
//! so a failed or interrupted run can simply be repeated.

use crate::migrate::{migrate, rebuild_fts, recount_tag_usage};
use crate::{Error, Library, Result, VaultPaths};
use rusqlite::{params, Connection};
use std::io::Read;

#[derive(Debug, Default, Clone)]
pub struct MigrationStats {
    pub migrated: usize,
    pub skipped_existing: usize,
    pub missing_files: Vec<String>,
}

/// An opened media file: stream and size.
type Opened = (Box<dyn Read>, u64);

/// `progress(done, total)` is called after each media item.
pub fn migrate_folder_to_container(
    old: &VaultPaths,
    new: &Library,
    progress: &mut dyn FnMut(usize, usize),
) -> Result<MigrationStats> {
    // Bring the old DB to the current schema first (also leaves the one-time v0.1.0 backup).
    migrate(old)?;
    let conn = new.open_connection()?;
    conn.execute("ATTACH DATABASE ?1 AS old KEY ''", [old.db().to_string_lossy().as_ref()])?;
    let stats = copy_all(
        &conn,
        new,
        progress,
        &|p| match std::fs::File::open(p) {
            Ok(f) => {
                let n = f.metadata().map(|m| m.len()).unwrap_or(0);
                Some((Box::new(f) as Box<dyn Read>, n))
            }
            Err(_) => None,
        },
        &|t| std::fs::read(t.split('?').next().unwrap_or(t)).ok(),
    )?;
    conn.execute_batch("DETACH DATABASE old")?;
    finish(conn)?;
    Ok(stats)
}

/// Copy one encrypted library (single file or folder) into another.
pub fn convert_library(src: &Library, new: &Library, progress: &mut dyn FnMut(usize, usize)) -> Result<MigrationStats> {
    let (path, key, pragmas) = src.attach_sql().ok_or_else(|| Error::Other("変換元は暗号化ライブラリではありません".into()))?;
    let conn = new.open_connection()?;
    // The source's page size must be known before ATTACH reads it. SQLCipher's default
    // page size is process-global, so hold the open-lock while changing and restoring it.
    let page = pragmas.iter().find(|(k, _)| *k == "cipher_page_size").map(|(_, v)| v.clone());
    let attached = {
        let _guard = crate::library::sqlcipher_lock();
        if let Some(p) = &page {
            conn.pragma_update(None, "cipher_default_page_size", p)?;
        }
        let attached = conn.execute("ATTACH DATABASE ?1 AS old KEY ?2", params![path, key]).map_err(Error::from);
        if page.is_some() {
            let _ = conn.pragma_update(None, "cipher_default_page_size", "4096");
        }
        attached
    };
    attached?;
    let stats = copy_all(
        &conn,
        new,
        progress,
        &|p| src.open_reader(p).ok().map(|r| {
            let n = r.len();
            (Box::new(r) as Box<dyn Read>, n)
        }),
        &|t| src.read_all(t).ok(),
    )?;
    conn.execute_batch("DETACH DATABASE old")?;
    finish(conn)?;
    Ok(stats)
}

fn finish(conn: Connection) -> Result<()> {
    recount_tag_usage(&conn)?;
    rebuild_fts(&conn)?;
    crate::db::close_connection(conn)?;
    Ok(())
}

fn copy_all(
    conn: &Connection,
    new: &Library,
    progress: &mut dyn FnMut(usize, usize),
    open: &dyn Fn(&str) -> Option<Opened>,
    thumb: &dyn Fn(&str) -> Option<Vec<u8>>,
) -> Result<MigrationStats> {
    conn.execute_batch(
        "INSERT OR IGNORE INTO main.categories (id, name, parent_id, sort_order, created_at)
           SELECT id, name, parent_id, sort_order, created_at FROM old.categories;
         INSERT OR IGNORE INTO main.tags (id, name, usage_count)
           SELECT id, name, 0 FROM old.tags;",
    )?;

    let rows: Vec<(String, String, Option<String>)> = {
        let mut st = conn.prepare("SELECT id, file_path, thumbnail_path FROM old.media ORDER BY created_at")?;
        let it = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        it.collect::<rusqlite::Result<_>>()?
    };

    let mut stats = MigrationStats::default();
    let total = rows.len();
    for (i, (id, file_path, thumb_path)) in rows.into_iter().enumerate() {
        let exists: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM main.media WHERE id = ?1)", [&id], |r| r.get(0))?;
        if exists {
            stats.skipped_existing += 1;
        } else if let Some((mut reader, size)) = open(&file_path) {
            let (kind, name): (String, String) = conn.query_row(
                "SELECT media_type, original_filename FROM old.media WHERE id = ?1",
                [&id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            let kind = crate::MediaType::parse(&kind).unwrap_or(crate::MediaType::Image);
            let ext = std::path::Path::new(&name).extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
            let file_ref = new.store_stream(conn, &id, &mut reader, size, kind, &ext)?;
            let thumb_ref = match thumb_path.as_deref().and_then(thumb) {
                Some(bytes) => Some(new.store_thumbnail(conn, &id, &bytes)?),
                None => None,
            };
            conn.execute(
                "INSERT INTO main.media (id, title, original_filename, file_path, media_type, mime_type,
                    file_size, width, height, duration, thumbnail_path, category_id, memo, favorite,
                    rating, captured_at, created_at, updated_at)
                 SELECT id, title, original_filename, ?2, media_type, mime_type, file_size, width, height,
                    duration, ?3, category_id, memo, favorite, rating, captured_at, created_at, updated_at
                 FROM old.media WHERE id = ?1",
                params![id, file_ref, thumb_ref],
            )?;
            stats.migrated += 1;
        } else {
            stats.missing_files.push(file_path.clone());
        }
        progress(i + 1, total);
    }

    conn.execute(
        "INSERT OR IGNORE INTO main.media_tags (media_id, tag_id)
           SELECT media_id, tag_id FROM old.media_tags WHERE media_id IN (SELECT id FROM main.media)",
        [],
    )?;
    Ok(stats)
}
