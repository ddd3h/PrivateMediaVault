//! Where media lives. Three backends share one API:
//!  * `Folder`: v0.1.0 layout on a mounted volume (media files + vault.db).
//!  * `Container`: one encrypted `.pmvault` file (SQLCipher). Media are stored as 1 MiB chunks
//!    inside it, so nothing is ever written to disk in plaintext and videos stream straight
//!    from the container.
//!  * `Vault`: an encrypted folder. Each media file is its own encrypted file next to an
//!    encrypted database, so backups and sync only touch what changed (see `vaultdir`).

use crate::vaultdir::{self, MasterKey};
use crate::{db, migrate, Error, MediaType, Result, VaultPaths};
use rusqlite::{params, Connection, OpenFlags};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use walkdir::WalkDir;
use zeroize::Zeroizing;

/// SQLCipher's `cipher_default_page_size` is process-global, not per connection. Conversions
/// change it briefly before `ATTACH`; this lock keeps any other SQLCipher connection from
/// being opened with the wrong page size during that window.
static SQLCIPHER_OPEN: Mutex<()> = Mutex::new(());

pub(crate) fn sqlcipher_lock() -> MutexGuard<'static, ()> {
    SQLCIPHER_OPEN.lock().unwrap_or_else(|e| e.into_inner())
}

pub const CHUNK: usize = 1 << 20;
pub const EXTENSION: &str = "pmvault";
const REF_PREFIX: &str = "pmv:";
const PAGE_SIZE: i64 = 65536;
const BATCH_CHUNKS: usize = 32;
const FORMAT_VERSION: &str = "1";

/// Seekable media stream (file or decrypted container blob).
pub trait MediaRead: Read + Seek + Send {
    fn len(&self) -> u64;
}

enum Kind {
    Folder(VaultPaths),
    Container { path: PathBuf, key: Zeroizing<String> },
    Vault { dir: PathBuf, mk: MasterKey, db: Zeroizing<String> },
}

#[derive(Clone)]
pub struct Library {
    kind: Arc<Kind>,
}

/// Hex-encode the password so it can never be mistaken for SQLCipher's raw-key syntax (x'..').
fn passphrase(password: &str) -> Zeroizing<String> {
    let mut s = String::with_capacity(2 + password.len() * 2);
    s.push_str("p:");
    for b in password.as_bytes() {
        s.push_str(&format!("{b:02x}"));
    }
    Zeroizing::new(s)
}

fn unlock_connection(conn: &Connection, key: &str) -> Result<()> {
    conn.pragma_update(None, "key", key)?;
    conn.pragma_update(None, "cipher_page_size", PAGE_SIZE)?;
    Ok(())
}

fn verify_key(conn: &Connection) -> Result<()> {
    match conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get::<_, i64>(0)) {
        Ok(_) => Ok(()),
        Err(rusqlite::Error::SqliteFailure(e, _))
            if e.code == rusqlite::ErrorCode::NotADatabase =>
        {
            Err(Error::BadPassword)
        }
        Err(e) => Err(e.into()),
    }
}

const CONTAINER_SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS blobs (
  id TEXT PRIMARY KEY,
  size INTEGER NOT NULL DEFAULT 0,
  complete INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS blob_chunks (
  blob_id TEXT NOT NULL,
  idx INTEGER NOT NULL,
  data BLOB NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS blob_chunks_pk ON blob_chunks(blob_id, idx);
"#;

impl Library {
    pub fn folder(paths: VaultPaths) -> Self {
        Self { kind: Arc::new(Kind::Folder(paths)) }
    }

    /// Create a new, empty encrypted library file.
    pub fn create_container(path: &Path, password: &str) -> Result<Self> {
        if path.exists() {
            return Err(Error::Other("同名のファイルが既に存在します".into()));
        }
        let key = passphrase(password);
        let conn = {
            let _guard = sqlcipher_lock();
            let conn = Connection::open_with_flags(
                path,
                OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
            )?;
            unlock_connection(&conn, &key)?;
            conn
        };
        conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
        db::apply_pragmas(&conn)?;
        db::ensure_schema(&conn)?;
        conn.execute_batch(CONTAINER_SCHEMA)?;
        conn.execute("INSERT OR REPLACE INTO meta VALUES ('format', 'pmvault')", [])?;
        conn.execute("INSERT OR REPLACE INTO meta VALUES ('version', ?1)", [FORMAT_VERSION])?;
        conn.execute_batch(&format!("PRAGMA user_version = {}", migrate::SCHEMA_VERSION))?;
        db::close_connection(conn)?;
        Ok(Self { kind: Arc::new(Kind::Container { path: path.to_path_buf(), key }) })
    }

    /// Open an existing library file; fails with `BadPassword` on a wrong password.
    /// Does not clean up after a crash: an import may still be running. Call `recover` for that.
    pub fn open_container(path: &Path, password: &str) -> Result<Self> {
        let key = passphrase(password);
        let lib = Self { kind: Arc::new(Kind::Container { path: path.to_path_buf(), key }) };
        let conn = lib.open_connection()?;
        db::close_connection(conn)?;
        Ok(lib)
    }

    /// Create (or reuse) a plain v0.1.0-style folder library. Nothing is encrypted here.
    pub fn create_plain(dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(dir)?;
        let paths = VaultPaths::new(dir);
        migrate::migrate(&paths)?;
        Ok(Self::folder(paths))
    }

    /// Create a new encrypted folder library (the folder must be empty or not exist).
    pub fn create_vault(dir: &Path, password: &str) -> Result<Self> {
        let mk = vaultdir::create(dir, password)?;
        let db = vaultdir::db_key(&mk);
        let conn = {
            let _guard = sqlcipher_lock();
            let conn = Connection::open_with_flags(
                dir.join(vaultdir::DB_FILE),
                OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
            )?;
            conn.pragma_update(None, "key", &*db)?;
            conn
        };
        db::apply_pragmas(&conn)?;
        db::ensure_schema(&conn)?;
        conn.execute_batch(&format!("PRAGMA user_version = {}", migrate::SCHEMA_VERSION))?;
        db::close_connection(conn)?;
        Ok(Self { kind: Arc::new(Kind::Vault { dir: dir.to_path_buf(), mk, db }) })
    }

    /// Open an existing encrypted folder library; `BadPassword` on a wrong password.
    /// Does not clean up after a crash: an import may still be running. Call `recover` for that.
    pub fn open_vault(dir: &Path, password: &str) -> Result<Self> {
        let mk = vaultdir::unlock(dir, password)?;
        let db = vaultdir::db_key(&mk);
        let lib = Self { kind: Arc::new(Kind::Vault { dir: dir.to_path_buf(), mk, db }) };
        let conn = lib.open_connection()?;
        db::close_connection(conn)?;
        Ok(lib)
    }

    /// True for the single-file library.
    pub fn is_container(&self) -> bool {
        matches!(*self.kind, Kind::Container { .. })
    }

    pub fn is_vault(&self) -> bool {
        matches!(*self.kind, Kind::Vault { .. })
    }

    /// Encrypted with a password (single file or encrypted folder).
    pub fn has_password(&self) -> bool {
        !matches!(*self.kind, Kind::Folder(_))
    }

    pub fn vault_dir(&self) -> Option<&Path> {
        match &*self.kind {
            Kind::Vault { dir, .. } => Some(dir),
            _ => None,
        }
    }

    /// Where this library lives on disk (file or folder), if it is an encrypted one.
    pub fn location(&self) -> Option<&Path> {
        self.container_path().or_else(|| self.vault_dir())
    }

    /// Deterministic destination for a media blob. Used by the import queue so an
    /// interrupted write can be found and removed even when the process died.
    pub fn media_ref(&self, id: &str, kind: MediaType, ext: &str) -> String {
        match &*self.kind {
            Kind::Folder(paths) => {
                let suffix = if ext.is_empty() { String::new() } else { format!(".{ext}") };
                paths.media_dir().join(kind.as_str()).join(format!("{id}{suffix}")).to_string_lossy().into_owned()
            }
            _ => format!("{REF_PREFIX}{id}"),
        }
    }

    /// Deterministic destination for a thumbnail, matching `store_thumbnail`.
    pub fn thumb_ref(&self, id: &str) -> String {
        match &*self.kind {
            Kind::Folder(paths) => paths.thumbnail_for(id).to_string_lossy().into_owned(),
            _ => format!("{REF_PREFIX}{id}.thumb"),
        }
    }

    /// `KEY` clause to ATTACH this encrypted library's database from another connection.
    pub fn attach_sql(&self) -> Option<(String, String, Vec<(&'static str, String)>)> {
        match &*self.kind {
            Kind::Container { path, key } => Some((
                path.to_string_lossy().into_owned(),
                key.to_string(),
                vec![("cipher_page_size", PAGE_SIZE.to_string())],
            )),
            Kind::Vault { dir, db, .. } => {
                Some((dir.join(vaultdir::DB_FILE).to_string_lossy().into_owned(), db.to_string(), vec![]))
            }
            Kind::Folder(p) => Some((p.db().to_string_lossy().into_owned(), String::new(), vec![])),
        }
    }

    pub fn container_path(&self) -> Option<&Path> {
        match &*self.kind {
            Kind::Container { path, .. } => Some(path),
            _ => None,
        }
    }

    pub fn folder_paths(&self) -> Option<&VaultPaths> {
        match &*self.kind {
            Kind::Folder(p) => Some(p),
            _ => None,
        }
    }

    /// A fresh connection (each thread uses its own; opening costs one key derivation).
    pub fn open_connection(&self) -> Result<Connection> {
        match &*self.kind {
            Kind::Folder(paths) => db::open_connection(paths),
            Kind::Vault { dir, db, .. } => {
                let conn = {
                    let _guard = sqlcipher_lock();
                    let conn = Connection::open_with_flags(dir.join(vaultdir::DB_FILE), OpenFlags::SQLITE_OPEN_READ_WRITE)?;
                    conn.pragma_update(None, "key", &**db)?;
                    verify_key(&conn)?;
                    conn
                };
                db::apply_pragmas(&conn)?;
                db::ensure_schema(&conn)?;
                Ok(conn)
            }
            Kind::Container { path, key } => {
                let conn = {
                    let _guard = sqlcipher_lock();
                    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
                    unlock_connection(&conn, key)?;
                    verify_key(&conn)?;
                    conn
                };
                db::apply_pragmas(&conn)?;
                db::ensure_schema(&conn)?;
                conn.execute_batch(CONTAINER_SCHEMA)?;
                Ok(conn)
            }
        }
    }

    /// Drop half-written blobs and temp files left by a crash. The caller must make sure no import
    /// is running (it deletes what an import is still writing).
    pub fn recover(&self, conn: &Connection) -> Result<()> {
        if let Kind::Vault { dir, .. } = &*self.kind {
            vaultdir::clean_temp(dir);
            return Ok(());
        }
        if let Kind::Folder(paths) = &*self.kind {
            clean_folder_temp(paths);
            return Ok(());
        }
        let ids: Vec<String> = {
            let mut st = conn.prepare("SELECT id FROM blobs WHERE complete = 0")?;
            let rows = st.query_map([], |r| r.get(0))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        for id in ids {
            self.drop_blob(conn, &id)?;
        }
        // A crash between "blob complete" and "media row committed" leaves a complete blob.
        // Keep anything referenced by media or by the durable import queue.
        let orphan = "SELECT b.id FROM blobs b WHERE b.complete = 1
            AND b.id NOT IN (SELECT substr(m.file_path, 5) FROM media m WHERE m.file_path LIKE 'pmv:%')
            AND b.id NOT IN (SELECT substr(m.thumbnail_path, 5) FROM media m WHERE m.thumbnail_path LIKE 'pmv:%')
            AND b.id NOT IN (SELECT substr(q.file_ref, 5) FROM import_queue q WHERE q.file_ref LIKE 'pmv:%')
            AND b.id NOT IN (SELECT substr(q.thumb_ref, 5) FROM import_queue q WHERE q.thumb_ref LIKE 'pmv:%')";
        conn.execute(&format!("DELETE FROM blob_chunks WHERE blob_id IN ({orphan})"), [])?;
        conn.execute(&format!("DELETE FROM blobs WHERE complete = 1 AND id IN ({orphan})"), [])?;
        let _ = conn.execute_batch("PRAGMA incremental_vacuum");
        Ok(())
    }

    // ---- writing ----------------------------------------------------------------------------

    /// Store a media file. Returns the reference to save in `media.file_path`.
    pub fn store_media(&self, conn: &Connection, id: &str, src: &Path, kind: MediaType) -> Result<String> {
        self.store_media_cancellable(conn, id, src, kind, &AtomicBool::new(false))
    }

    /// `store_media` that stops with an error soon after `cancel` is set. Partial data is
    /// removed the same way as for any other failed write.
    pub fn store_media_cancellable(
        &self,
        conn: &Connection,
        id: &str,
        src: &Path,
        kind: MediaType,
        cancel: &AtomicBool,
    ) -> Result<String> {
        self.store_media_cancellable_with(conn, id, src, kind, cancel, &mut |_| {})
    }

    /// Like `store_media_cancellable`, and reports the plaintext bytes written so far.
    pub fn store_media_cancellable_with(
        &self,
        conn: &Connection,
        id: &str,
        src: &Path,
        kind: MediaType,
        cancel: &AtomicBool,
        on_bytes: &mut dyn FnMut(u64),
    ) -> Result<String> {
        let open = || -> Result<CancelRead<'_, File>> { Ok(CancelRead { inner: File::open(src)?, cancel }) };
        match &*self.kind {
            Kind::Folder(_) => {
                let ext = src.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
                let r = self.media_ref(id, kind, &ext);
                atomic_write_from_with(&mut open()?, Path::new(&r), on_bytes)?;
                Ok(r)
            }
            Kind::Container { .. } => {
                self.put_blob_with(conn, id, &mut open()?, on_bytes)?;
                Ok(format!("{REF_PREFIX}{id}"))
            }
            Kind::Vault { .. } => {
                let mut f = open()?;
                let size = f.inner.metadata()?.len();
                let ext = src.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
                let ext = ext.as_str();
                self.store_stream_with(conn, id, &mut f, size, kind, ext, on_bytes)
            }
        }
    }

    /// Store media read from any stream (used when converting between library formats).
    pub fn store_stream(&self, conn: &Connection, id: &str, src: &mut dyn Read, size: u64, kind: MediaType, ext: &str) -> Result<String> {
        self.store_stream_with(conn, id, src, size, kind, ext, &mut |_| {})
    }

    /// `store_stream` with a callback for the plaintext bytes written so far.
    #[allow(clippy::too_many_arguments)]
    pub fn store_stream_with(
        &self,
        conn: &Connection,
        id: &str,
        src: &mut dyn Read,
        size: u64,
        kind: MediaType,
        ext: &str,
        on_bytes: &mut dyn FnMut(u64),
    ) -> Result<String> {
        match &*self.kind {
            Kind::Vault { dir, mk, .. } => {
                vaultdir::put_with_progress(dir, mk, id, src, size, CHUNK, on_bytes)?;
                Ok(format!("{REF_PREFIX}{id}"))
            }
            Kind::Container { .. } => {
                self.put_blob_with(conn, id, src, on_bytes)?;
                Ok(format!("{REF_PREFIX}{id}"))
            }
            Kind::Folder(_) => {
                let r = self.media_ref(id, kind, ext);
                atomic_write_from_with(src, Path::new(&r), on_bytes)?;
                Ok(r)
            }
        }
    }

    pub fn store_thumbnail(&self, conn: &Connection, id: &str, jpeg: &[u8]) -> Result<String> {
        match &*self.kind {
            Kind::Folder(paths) => {
                let dst = paths.thumbnail_for(id);
                atomic_write(&dst, jpeg)?;
                Ok(dst.to_string_lossy().into_owned())
            }
            Kind::Vault { dir, mk, .. } => {
                let name = format!("{id}.thumb");
                vaultdir::put(dir, mk, &name, &mut &jpeg[..], jpeg.len() as u64, CHUNK)?;
                Ok(format!("{REF_PREFIX}{name}"))
            }
            Kind::Container { .. } => {
                let blob = format!("{id}.thumb");
                self.put_blob(conn, &blob, &mut &jpeg[..])?;
                Ok(format!("{REF_PREFIX}{blob}"))
            }
        }
    }

    fn put_blob(&self, conn: &Connection, id: &str, f: &mut dyn Read) -> Result<()> {
        self.put_blob_with(conn, id, f, &mut |_| {})
    }

    fn put_blob_with(&self, conn: &Connection, id: &str, f: &mut dyn Read, on_bytes: &mut dyn FnMut(u64)) -> Result<()> {
        self.drop_blob(conn, id)?;
        conn.execute("INSERT INTO blobs (id, size, complete) VALUES (?1, 0, 0)", [id])?;
        let result = (|| -> Result<u64> {
            let mut buf = vec![0u8; CHUNK];
            let (mut idx, mut total) = (0i64, 0u64);
            conn.execute_batch("BEGIN")?;
            loop {
                let n = read_full(f, &mut buf)?;
                if n == 0 {
                    break;
                }
                conn.execute(
                    "INSERT INTO blob_chunks (blob_id, idx, data) VALUES (?1, ?2, ?3)",
                    params![id, idx, &buf[..n]],
                )?;
                idx += 1;
                total += n as u64;
                on_bytes(total);
                if idx as usize % BATCH_CHUNKS == 0 {
                    conn.execute_batch("COMMIT; BEGIN")?;
                }
                if n < CHUNK {
                    break;
                }
            }
            conn.execute_batch("COMMIT")?;
            Ok(total)
        })();
        match result {
            Ok(total) => {
                let updated = conn.execute("UPDATE blobs SET size = ?2, complete = 1 WHERE id = ?1", params![id, total as i64])?;
                if updated != 1 {
                    // The blob row was removed while we were writing (e.g. by a recovery run).
                    let _ = self.drop_blob(conn, id);
                    return Err(Error::Other("保存中のデータが失われました。もう一度インポートしてください".into()));
                }
                Ok(())
            }
            Err(e) => {
                let _ = conn.execute_batch("ROLLBACK");
                let _ = self.drop_blob(conn, id);
                Err(e)
            }
        }
    }

    fn drop_blob(&self, conn: &Connection, id: &str) -> Result<()> {
        conn.execute("DELETE FROM blob_chunks WHERE blob_id = ?1", [id])?;
        conn.execute("DELETE FROM blobs WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Remove a media file and its thumbnail (best effort for folders).
    pub fn delete(&self, conn: &Connection, file_ref: &str, thumb_ref: Option<&str>) -> Result<()> {
        self.remove_refs(conn, Some(file_ref), thumb_ref)
    }

    /// Remove stored files without touching the media table (import rollback / recovery).
    pub fn remove_refs(&self, conn: &Connection, file_ref: Option<&str>, thumb_ref: Option<&str>) -> Result<()> {
        match &*self.kind {
            Kind::Folder(_) => {
                for r in [file_ref, thumb_ref].into_iter().flatten() {
                    let p = r.split('?').next().unwrap_or(r);
                    if !p.is_empty() {
                        let _ = std::fs::remove_file(p);
                    }
                }
            }
            Kind::Vault { dir, .. } => {
                for r in [file_ref, thumb_ref].into_iter().flatten() {
                    if let Some(name) = r.strip_prefix(REF_PREFIX) {
                        vaultdir::remove(dir, name);
                    }
                }
            }
            Kind::Container { .. } => {
                for r in [file_ref, thumb_ref].into_iter().flatten() {
                    if let Some(id) = r.strip_prefix(REF_PREFIX) {
                        self.drop_blob(conn, id)?;
                    }
                }
                // Hand freed pages back so the file actually shrinks.
                let _ = conn.execute_batch("PRAGMA incremental_vacuum");
            }
        }
        Ok(())
    }

    /// Reclaim all free space (Settings -> 最適化).
    pub fn optimize(&self, conn: &Connection) -> Result<()> {
        if self.is_container() {
            conn.execute_batch("PRAGMA incremental_vacuum")?;
        }
        let _ = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
        Ok(())
    }

    /// Re-encrypt the container with a new password (rewrites the whole file).
    pub fn change_password(&self, conn: &Connection, new_password: &str) -> Result<Library> {
        if let Kind::Vault { dir, mk, .. } = &*self.kind {
            vaultdir::rewrap(dir, mk, new_password)?;
            return Ok(self.clone());
        }
        let Kind::Container { path, .. } = &*self.kind else {
            return Err(Error::Other("このライブラリはパスワードを使いません".into()));
        };
        let key = passphrase(new_password);
        conn.pragma_update(None, "rekey", &*key)?;
        Ok(Self { kind: Arc::new(Kind::Container { path: path.clone(), key }) })
    }

    /// Check the password against the open library without changing it or running recovery.
    /// Plain folder libraries have no password and always return `Ok(false)`.
    pub fn verify_password(&self, password: &str) -> Result<bool> {
        match &*self.kind {
            Kind::Folder(_) => Ok(false),
            Kind::Vault { dir, .. } => match vaultdir::unlock(dir, password) {
                Ok(_) => Ok(true),
                Err(Error::BadPassword) => Ok(false),
                Err(e) => Err(e),
            },
            Kind::Container { path, .. } => {
                let key = passphrase(password);
                let _guard = sqlcipher_lock();
                let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
                unlock_connection(&conn, &key)?;
                let result = match verify_key(&conn) {
                    Ok(()) => Ok(true),
                    Err(Error::BadPassword) => Ok(false),
                    Err(e) => Err(e),
                };
                drop(conn);
                result
            }
        }
    }

    // ---- reading ----------------------------------------------------------------------------

    pub fn read_all(&self, file_ref: &str) -> Result<Vec<u8>> {
        match &*self.kind {
            Kind::Folder(_) => Ok(std::fs::read(file_ref.split('?').next().unwrap_or(file_ref))?),
            Kind::Container { .. } | Kind::Vault { .. } => {
                let mut r = self.open_reader(file_ref)?;
                let mut out = Vec::with_capacity(r.len() as usize);
                r.read_to_end(&mut out)?;
                Ok(out)
            }
        }
    }

    /// Read a (small) stored blob using an existing connection, e.g. a thumbnail. Workers keep one
    /// connection open so each read avoids a fresh key derivation.
    pub fn read_with(&self, conn: &Connection, file_ref: &str) -> Result<Vec<u8>> {
        match &*self.kind {
            Kind::Folder(_) => Ok(std::fs::read(file_ref.split('?').next().unwrap_or(file_ref))?),
            Kind::Vault { .. } => self.read_all(file_ref),
            Kind::Container { .. } => {
                let id = file_ref
                    .strip_prefix(REF_PREFIX)
                    .ok_or_else(|| Error::Other("bad media reference".into()))?;
                let mut out = Vec::new();
                let mut st = conn.prepare_cached("SELECT data FROM blob_chunks WHERE blob_id = ?1 ORDER BY idx")?;
                let rows = st.query_map([id], |r| r.get::<_, Vec<u8>>(0))?;
                for chunk in rows {
                    out.extend_from_slice(&chunk?);
                }
                Ok(out)
            }
        }
    }

    /// Seekable stream over a stored media file, with its own connection.
    pub fn open_reader(&self, file_ref: &str) -> Result<Box<dyn MediaRead>> {
        match &*self.kind {
            Kind::Folder(_) => {
                let f = File::open(file_ref.split('?').next().unwrap_or(file_ref))?;
                let len = f.metadata()?.len();
                Ok(Box::new(FileReader { f, len }))
            }
            Kind::Vault { dir, mk, .. } => {
                let name = file_ref
                    .strip_prefix(REF_PREFIX)
                    .ok_or_else(|| Error::Other("bad media reference".into()))?;
                Ok(Box::new(vaultdir::BlobFile::open(dir, mk, name, CHUNK)?))
            }
            Kind::Container { .. } => {
                let id = file_ref
                    .strip_prefix(REF_PREFIX)
                    .ok_or_else(|| Error::Other("bad media reference".into()))?;
                let conn = self.open_connection()?;
                let size: i64 = conn.query_row("SELECT size FROM blobs WHERE id = ?1 AND complete = 1", [id], |r| r.get(0))?;
                Ok(Box::new(BlobReader { conn, id: id.to_string(), size: size as u64, pos: 0, cache: Vec::new() }))
            }
        }
    }
}

impl MediaRead for vaultdir::BlobFile {
    fn len(&self) -> u64 {
        vaultdir::BlobFile::len(self)
    }
}

fn read_full(f: &mut dyn Read, buf: &mut [u8]) -> io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match f.read(&mut buf[n..])? {
            0 => break,
            k => n += k,
        }
    }
    Ok(n)
}

/// Write a sibling temp file, fsync it, then rename into place. A crash leaves either the
/// old file or the complete new one, plus (at worst) a temp file that `recover` removes.
fn atomic_write_from(src: &mut dyn Read, dst: &Path) -> Result<()> {
    atomic_write_from_with(src, dst, &mut |_| {})
}

fn atomic_write_from_with(src: &mut dyn Read, dst: &Path, on_bytes: &mut dyn FnMut(u64)) -> Result<()> {
    let parent = dst.parent().ok_or_else(|| Error::Other("保存先が不正です".into()))?;
    std::fs::create_dir_all(parent)?;
    let tmp = parent.join(format!(".{}.pmv-tmp", uuid::Uuid::new_v4()));
    let result = (|| -> Result<()> {
        let mut out = std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        let mut buf = vec![0u8; CHUNK];
        let mut total = 0u64;
        loop {
            let n = read_full(src, &mut buf)?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n])?;
            total += n as u64;
            on_bytes(total);
            if n < buf.len() {
                break;
            }
        }
        out.sync_all()?;
        Ok(())
    })();
    match result {
        Ok(()) => {
            if let Err(e) = std::fs::rename(&tmp, dst) {
                let _ = std::fs::remove_file(&tmp);
                return Err(e.into());
            }
            sync_dir(parent);
            Ok(())
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

/// Reader that fails once `cancel` is set, so a long copy stops between reads.
struct CancelRead<'a, R> {
    inner: R,
    cancel: &'a AtomicBool,
}

impl<R: Read> Read for CancelRead<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.cancel.load(Ordering::Relaxed) {
            // Not `Interrupted`: std copy loops retry that kind forever.
            return Err(io::Error::other("インポートを中止しました"));
        }
        self.inner.read(buf)
    }
}

fn atomic_write(dst: &Path, bytes: &[u8]) -> Result<()> {
    atomic_write_from(&mut &bytes[..], dst)
}

fn sync_dir(dir: &Path) {
    // Makes the rename durable on power loss. Not supported everywhere; best effort.
    if let Ok(d) = File::open(dir) {
        let _ = d.sync_all();
    }
}

/// Remove temp files left by an interrupted folder-library import.
fn clean_folder_temp(paths: &VaultPaths) {
    for root in [paths.media_dir(), paths.thumbnails_dir()] {
        for entry in WalkDir::new(root).into_iter().filter_map(|e| e.ok()) {
            if entry.file_type().is_file()
                && entry.path().extension().is_some_and(|e| e == "pmv-tmp")
            {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
}

struct FileReader {
    f: File,
    len: u64,
}
impl Read for FileReader {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        self.f.read(b)
    }
}
impl Seek for FileReader {
    fn seek(&mut self, p: SeekFrom) -> io::Result<u64> {
        self.f.seek(p)
    }
}
impl MediaRead for FileReader {
    fn len(&self) -> u64 {
        self.len
    }
}

const CACHE_CHUNKS: usize = 6;

struct BlobReader {
    conn: Connection,
    id: String,
    size: u64,
    pos: u64,
    cache: Vec<(i64, Arc<Vec<u8>>)>,
}

impl BlobReader {
    fn chunk(&mut self, idx: i64) -> io::Result<Arc<Vec<u8>>> {
        if let Some(i) = self.cache.iter().position(|(k, _)| *k == idx) {
            let hit = self.cache.remove(i);
            let data = hit.1.clone();
            self.cache.push(hit);
            return Ok(data);
        }
        let data: Vec<u8> = self
            .conn
            .query_row(
                "SELECT data FROM blob_chunks WHERE blob_id = ?1 AND idx = ?2",
                params![self.id, idx],
                |r| r.get(0),
            )
            .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
        let data = Arc::new(data);
        if self.cache.len() >= CACHE_CHUNKS {
            self.cache.remove(0);
        }
        self.cache.push((idx, data.clone()));
        Ok(data)
    }
}

impl Read for BlobReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.size || out.is_empty() {
            return Ok(0);
        }
        let idx = (self.pos / CHUNK as u64) as i64;
        let off = (self.pos % CHUNK as u64) as usize;
        let chunk = self.chunk(idx)?;
        let n = out.len().min(chunk.len().saturating_sub(off));
        out[..n].copy_from_slice(&chunk[off..off + n]);
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for BlobReader {
    fn seek(&mut self, p: SeekFrom) -> io::Result<u64> {
        let new = match p {
            SeekFrom::Start(n) => n as i128,
            SeekFrom::End(d) => self.size as i128 + d as i128,
            SeekFrom::Current(d) => self.pos as i128 + d as i128,
        };
        if new < 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "seek before start"));
        }
        self.pos = new as u64;
        Ok(self.pos)
    }
}

impl MediaRead for BlobReader {
    fn len(&self) -> u64 {
        self.size
    }
}
