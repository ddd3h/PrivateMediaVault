//! v0.1.0 -> v0.2.0 in-place migration. Same DB file, additive changes only,
//! so v0.1.0 can still open the DB afterwards.

use crate::db::{self, apply_pragmas};
use crate::{Result, VaultPaths};
use rusqlite::Connection;

/// `PRAGMA user_version` written by v0.2.0. v0.1.0 never reads it.
pub const SCHEMA_VERSION: i64 = 2;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct MigrationReport {
    pub backed_up: bool,
    pub already_migrated: bool,
    pub fts_rebuilt: bool,
}

/// Run on unlock, before the normal connection is used.
pub fn migrate(paths: &VaultPaths) -> Result<MigrationReport> {
    let mut report = MigrationReport::default();
    let db_path = paths.db();
    let existed = db_path.exists();

    let conn = Connection::open(&db_path)?;
    apply_pragmas(&conn)?;
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version >= SCHEMA_VERSION {
        report.already_migrated = true;
        db::close_connection(conn)?;
        return Ok(report);
    }

    // One-time safety copy of the untouched v0.1.0 DB.
    if existed && !paths.db_backup().exists() {
        let _ = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
        std::fs::copy(&db_path, paths.db_backup())?;
        report.backed_up = true;
    }

    db::ensure_schema(&conn)?;
    recount_tag_usage(&conn)?;
    report.fts_rebuilt = rebuild_fts_if_stale(&conn)?;
    conn.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION}"))?;
    db::close_connection(conn)?;
    Ok(report)
}

pub fn recount_tag_usage(conn: &Connection) -> Result<()> {
    conn.execute(
        "UPDATE tags SET usage_count = (SELECT COUNT(*) FROM media_tags WHERE tag_id = tags.id)",
        [],
    )?;
    Ok(())
}

fn rebuild_fts_if_stale(conn: &Connection) -> Result<bool> {
    let media: i64 = conn.query_row("SELECT COUNT(*) FROM media", [], |r| r.get(0))?;
    let fts: i64 = conn.query_row("SELECT COUNT(*) FROM media_fts", [], |r| r.get(0))?;
    if media == fts {
        return Ok(false);
    }
    rebuild_fts(conn)?;
    Ok(true)
}

pub fn rebuild_fts(conn: &Connection) -> Result<()> {
    conn.execute("INSERT INTO media_fts(media_fts) VALUES('delete-all')", [])?;
    conn.execute(
        "INSERT INTO media_fts (rowid, media_id, title, original_filename, tags, category, memo)
         SELECT m.rowid, m.id, m.title, m.original_filename,
                COALESCE((SELECT GROUP_CONCAT(t.name, ' ') FROM media_tags mt
                          JOIN tags t ON t.id = mt.tag_id WHERE mt.media_id = m.id), ''),
                COALESCE((SELECT c.name FROM categories c WHERE c.id = m.category_id), ''),
                COALESCE(m.memo, '')
         FROM media m",
        [],
    )?;
    Ok(())
}

/// Keep one media row's FTS entry in sync (call after any text/tag/category change).
pub fn sync_fts_row(conn: &Connection, media_id: &str) -> Result<()> {
    let rowid: Option<i64> = conn
        .query_row("SELECT rowid FROM media WHERE id = ?1", [media_id], |r| r.get(0))
        .ok();
    let Some(rowid) = rowid else { return Ok(()) };
    conn.execute("DELETE FROM media_fts WHERE rowid = ?1", [rowid])?;
    conn.execute(
        "INSERT INTO media_fts (rowid, media_id, title, original_filename, tags, category, memo)
         SELECT m.rowid, m.id, m.title, m.original_filename,
                COALESCE((SELECT GROUP_CONCAT(t.name, ' ') FROM media_tags mt
                          JOIN tags t ON t.id = mt.tag_id WHERE mt.media_id = m.id), ''),
                COALESCE((SELECT c.name FROM categories c WHERE c.id = m.category_id), ''),
                COALESCE(m.memo, '')
         FROM media m WHERE m.id = ?1",
        [media_id],
    )?;
    Ok(())
}
