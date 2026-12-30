use crate::{Result, VaultPaths};
use rusqlite::Connection;
use std::time::Duration;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS categories (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  parent_id TEXT REFERENCES categories(id) ON DELETE SET NULL,
  sort_order INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now'))
);
CREATE TABLE IF NOT EXISTS tags (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL UNIQUE,
  usage_count INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS media (
  id TEXT PRIMARY KEY,
  title TEXT NOT NULL,
  original_filename TEXT NOT NULL,
  file_path TEXT NOT NULL UNIQUE,
  media_type TEXT NOT NULL CHECK (media_type IN ('video','image')),
  mime_type TEXT NOT NULL,
  file_size INTEGER NOT NULL,
  width INTEGER,
  height INTEGER,
  duration REAL,
  thumbnail_path TEXT,
  category_id TEXT REFERENCES categories(id) ON DELETE SET NULL,
  memo TEXT,
  favorite INTEGER NOT NULL DEFAULT 0,
  rating INTEGER NOT NULL DEFAULT 0 CHECK (rating BETWEEN 0 AND 5),
  captured_at TEXT,
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
  updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now'))
);
CREATE TABLE IF NOT EXISTS media_tags (
  media_id TEXT NOT NULL REFERENCES media(id) ON DELETE CASCADE,
  tag_id TEXT NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
  PRIMARY KEY (media_id, tag_id)
);
-- Durable import queue. A row exists from before the media file is written until the
-- media row and its tags are committed, so an interrupted import can be resumed.
CREATE TABLE IF NOT EXISTS import_queue (
  id TEXT PRIMARY KEY,
  source TEXT NOT NULL,
  options TEXT NOT NULL,
  file_ref TEXT NOT NULL,
  thumb_ref TEXT NOT NULL,
  status TEXT NOT NULL DEFAULT 'pending',
  error TEXT,
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now'))
);
"#;

const INDEXES: &str = r#"
CREATE INDEX IF NOT EXISTS idx_media_type ON media(media_type);
CREATE INDEX IF NOT EXISTS idx_media_category ON media(category_id);
CREATE INDEX IF NOT EXISTS idx_media_favorite ON media(favorite);
CREATE INDEX IF NOT EXISTS idx_media_rating ON media(rating);
CREATE INDEX IF NOT EXISTS idx_media_captured_at ON media(captured_at);
CREATE INDEX IF NOT EXISTS idx_media_tags_media ON media_tags(media_id);
CREATE INDEX IF NOT EXISTS idx_media_tags_tag ON media_tags(tag_id);
CREATE INDEX IF NOT EXISTS idx_import_queue_status ON import_queue(status);
"#;

const FTS: &str = r#"
CREATE VIRTUAL TABLE IF NOT EXISTS media_fts USING fts5(
  media_id UNINDEXED, title, original_filename, tags, category, memo,
  content='', contentless_delete=1
);
CREATE TRIGGER IF NOT EXISTS media_updated_at AFTER UPDATE ON media
BEGIN
  UPDATE media SET updated_at = strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE id = NEW.id;
END;
"#;

/// Columns that very old v0.1.0 DBs may lack: (name, ALTER definition).
const LATE_COLUMNS: &[(&str, &str)] = &[
    ("category_id", "TEXT REFERENCES categories(id) ON DELETE SET NULL"),
    ("memo", "TEXT"),
    ("rating", "INTEGER NOT NULL DEFAULT 0"),
    ("captured_at", "TEXT"),
    ("thumbnail_path", "TEXT"),
];

pub fn apply_pragmas(conn: &Connection) -> Result<()> {
    conn.busy_timeout(Duration::from_millis(5000))?;
    conn.execute_batch(
        "PRAGMA journal_mode=WAL;
         PRAGMA foreign_keys=ON;
         PRAGMA synchronous=NORMAL;
         PRAGMA temp_store=MEMORY;
         PRAGMA mmap_size=268435456;",
    )?;
    Ok(())
}

/// Additive-only schema setup. Safe on empty, v0.1.0 and v0.2.0 DBs.
pub fn ensure_schema(conn: &Connection) -> Result<()> {
    conn.execute_batch(SCHEMA)?;
    let mut have = Vec::new();
    {
        let mut st = conn.prepare("PRAGMA table_info(media)")?;
        let rows = st.query_map([], |r| r.get::<_, String>(1))?;
        for r in rows {
            have.push(r?);
        }
    }
    for (name, def) in LATE_COLUMNS {
        if !have.iter().any(|c| c == name) {
            conn.execute(&format!("ALTER TABLE media ADD COLUMN {name} {def}"), [])?;
        }
    }
    conn.execute_batch(INDEXES)?;
    conn.execute_batch(FTS)?;
    Ok(())
}

pub fn open_connection(paths: &VaultPaths) -> Result<Connection> {
    let conn = Connection::open(paths.db())?;
    apply_pragmas(&conn)?;
    ensure_schema(&conn)?;
    Ok(conn)
}

/// Close a connection, folding the write-ahead log into the database if nobody else is
/// using it. Never waits: an import may hold the write lock for long, and locking the app
/// must not hang on it. The last connection to close folds the log in anyway.
pub fn close_connection(conn: Connection) -> Result<()> {
    let _ = conn.busy_timeout(Duration::ZERO);
    let _ = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
    conn.close().map_err(|(_, e)| e)?;
    Ok(())
}

pub fn now_iso() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}
