use crate::migrate::{recount_tag_usage, sync_fts_row};
use crate::thumbnail::{self, VideoBackend};
use crate::{
    Category, Error, ImportFailure, ImportOptions, ImportPhase, ImportProgress, ImportResult,
    Library, MediaItem, MediaType, MediaUpdate, QueuedImports, Result, Tag,
};
use rusqlite::{params, Connection, OptionalExtension, Row};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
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

/// Add files to the durable queue and run them in one go (used by tests and conversions).
pub fn import_files(
    conn: &Connection,
    lib: &Library,
    video: &dyn VideoBackend,
    files: &[PathBuf],
    opts: &ImportOptions,
    progress: &mut dyn FnMut(ImportProgress),
) -> ImportResult {
    let mut result = ImportResult::default();
    let queued = match enqueue_imports(conn, lib, files, opts) {
        Ok(queued) => queued,
        Err(e) => {
            for src in files {
                push_failure(&mut result, file_name(src), e.to_string());
            }
            return result;
        }
    };
    for f in queued.failures {
        push_failure(&mut result, f.filename, f.reason);
    }
    let run = run_import_queue(conn, lib, video, &queued.ids, progress);
    result.imported = run.imported;
    for f in run.failures {
        push_failure(&mut result, f.filename, f.reason);
    }
    result
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn push_failure(result: &mut ImportResult, filename: impl Into<String>, reason: impl Into<String>) {
    let filename = filename.into();
    result.failed.push(filename.clone());
    result.failures.push(ImportFailure { filename, reason: reason.into() });
}

/// Persist the whole batch before any file is touched. The queue is committed with
/// `synchronous=FULL`, so even a power loss cannot lose the knowledge of what was running.
pub fn enqueue_imports(
    conn: &Connection,
    lib: &Library,
    files: &[PathBuf],
    opts: &ImportOptions,
) -> Result<QueuedImports> {
    let options = serde_json::to_string(opts)?;
    let mut out = QueuedImports::default();
    conn.pragma_update(None, "synchronous", "FULL")?;
    let _ = conn.pragma_update(None, "fullfsync", "ON");
    let result = (|| -> Result<()> {
        let tx = conn.unchecked_transaction()?;
        for src in files {
            let Some(kind) = thumbnail::classify(src) else {
                out.failures.push(ImportFailure {
                    filename: file_name(src),
                    reason: "対応していない形式です".into(),
                });
                continue;
            };
            let id = uuid::Uuid::new_v4().to_string();
            let ext = src.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
            let file_ref = lib.media_ref(&id, kind, &ext);
            let thumb_ref = lib.thumb_ref(&id);
            tx.execute(
                "INSERT INTO import_queue (id, source, options, file_ref, thumb_ref, status)
                 VALUES (?1, ?2, ?3, ?4, ?5, 'pending')",
                params![id, src.to_string_lossy(), options, file_ref, thumb_ref],
            )?;
            out.ids.push(id);
        }
        tx.commit()?;
        Ok(())
    })();
    let _ = conn.pragma_update(None, "synchronous", "NORMAL");
    result.map(|()| out)
}

struct QueueRow {
    id: String,
    source: String,
    options: String,
    file_ref: String,
    thumb_ref: String,
}

fn load_queue_row(conn: &Connection, id: &str) -> Result<Option<QueueRow>> {
    conn.query_row(
        "SELECT id, source, options, file_ref, thumb_ref FROM import_queue WHERE id = ?1",
        [id],
        |r| {
            Ok(QueueRow {
                id: r.get(0)?,
                source: r.get(1)?,
                options: r.get(2)?,
                file_ref: r.get(3)?,
                thumb_ref: r.get(4)?,
            })
        },
    )
    .optional()
    .map_err(Into::into)
}

/// Clean partial files left by an interrupted batch and return the items to retry.
/// Safe to call more than once: the queue rows stay until the retry actually commits.
pub fn resume_imports(conn: &Connection, lib: &Library) -> Result<Vec<String>> {
    let rows: Vec<(String, String, String, String)> = {
        let mut st = conn.prepare(
            "SELECT id, status, file_ref, thumb_ref FROM import_queue
             WHERE status IN ('pending', 'importing') ORDER BY created_at, id",
        )?;
        let it = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
        it.collect::<rusqlite::Result<_>>()?
    };
    let mut ids = Vec::new();
    for (id, status, file_ref, thumb_ref) in rows {
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM media WHERE id = ?1)",
            [&id],
            |r| r.get(0),
        )?;
        if exists {
            // The media transaction committed; only the queue deletion is missing.
            conn.execute("DELETE FROM import_queue WHERE id = ?1", [&id])?;
            continue;
        }
        if status == "importing" {
            // Only an item that started writing can have files to remove.
            let _ = lib.remove_refs(conn, Some(&file_ref), Some(&thumb_ref));
        }
        conn.execute(
            "UPDATE import_queue SET status = 'pending', error = NULL WHERE id = ?1",
            [&id],
        )?;
        ids.push(id);
    }
    Ok(ids)
}

/// How many sources the helper thread may analyse ahead of the one being stored.
const LOOKAHEAD: usize = 2;

/// Process queue entries. Each item either commits completely or leaves no media row;
/// transient/partial files are removed before the failure is reported.
///
/// A helper thread probes and thumbnails the next sources while this thread encrypts and
/// stores the current one, so each file costs roughly max(analysis, storage) instead of
/// their sum. Only one analysis runs at a time, as before. All DB work stays on this thread.
pub fn run_import_queue(
    conn: &Connection,
    lib: &Library,
    video: &dyn VideoBackend,
    ids: &[String],
    progress: &mut dyn FnMut(ImportProgress),
) -> ImportResult {
    run_import_queue_cancellable(conn, lib, video, ids, &AtomicBool::new(false), progress)
}

/// How often byte progress is forwarded while one file is being stored.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

/// Stage of the file currently being imported (see `media::import_one`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum ItemStage {
    Storing,
    Finishing,
}

/// Forwards progress to the UI, at most once per `PROGRESS_INTERVAL` unless forced.
/// Byte callbacks fire for every chunk, so without this the channel would flood.
struct Reporter<'a> {
    cb: &'a mut dyn FnMut(ImportProgress),
    last: Option<Instant>,
}

impl<'a> Reporter<'a> {
    fn new(cb: &'a mut dyn FnMut(ImportProgress)) -> Self {
        Self { cb, last: None }
    }

    fn send(&mut self, p: ImportProgress, force: bool) {
        let now = Instant::now();
        let due = self.last.is_none_or(|t| now.duration_since(t) >= PROGRESS_INTERVAL);
        if force || due {
            (self.cb)(p);
            self.last = Some(now);
        }
    }

    /// Let the next byte update through immediately (first chunk of a file).
    fn flush_next(&mut self) {
        self.last = None;
    }
}

/// `run_import_queue` that the user can stop. Once `cancel` is set, the file being stored
/// stops at its next read and is cleaned up, and it and every remaining entry are removed
/// from the queue (counted in `ImportResult::cancelled`), so they are not resumed later.
/// Files that were already committed stay in the library.
pub fn run_import_queue_cancellable(
    conn: &Connection,
    lib: &Library,
    video: &dyn VideoBackend,
    ids: &[String],
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(ImportProgress),
) -> ImportResult {
    let mut result = ImportResult::default();
    let _ = conn.pragma_update(None, "synchronous", "FULL");
    let _ = conn.pragma_update(None, "fullfsync", "ON");
    let total = ids.len();
    let mut done = 0usize;
    let mut failed = 0usize;
    let mut report = Reporter::new(progress);

    // Pass 1: settle entries that need no file work, keep the rest in queue order.
    let mut work: Vec<(usize, QueueRow, String, ImportOptions, u64)> = Vec::new();
    for (i, id) in ids.iter().enumerate() {
        let row = match load_queue_row(conn, id) {
            Ok(Some(row)) => row,
            Ok(None) => continue,
            Err(e) => {
                push_failure(&mut result, id.clone(), e.to_string());
                done += 1;
                failed += 1;
                continue;
            }
        };
        let name = file_name(Path::new(&row.source));
        let already: bool = match conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM media WHERE id = ?1)",
            [&row.id],
            |r| r.get(0),
        ) {
            Ok(v) => v,
            Err(e) => {
                push_failure(&mut result, name, e.to_string());
                done += 1;
                failed += 1;
                continue;
            }
        };
        if already {
            let _ = conn.execute("DELETE FROM import_queue WHERE id = ?1", [&row.id]);
            result.imported.push(row.id);
            done += 1;
            continue;
        }
        let opts: ImportOptions = match serde_json::from_str(&row.options) {
            Ok(opts) => opts,
            Err(e) => {
                let _ = lib.remove_refs(conn, Some(&row.file_ref), Some(&row.thumb_ref));
                mark_failed(conn, &row.id, &format!("取り込み設定が壊れています: {e}"));
                push_failure(&mut result, name, format!("取り込み設定が壊れています: {e}"));
                done += 1;
                failed += 1;
                continue;
            }
        };
        let size = std::fs::metadata(&row.source).map_or(0, |m| m.len());
        work.push((i, row, name, opts, size));
    }

    // Byte offsets per (original) batch index, so the bar can show whole-batch progress.
    let mut bases = vec![0u64; total];
    let mut batch_total = 0u64;
    for (i, _, _, _, size) in &work {
        bases[*i] = batch_total;
        batch_total += size;
    }

    // Pass 2: analyse ahead on a helper thread, store and commit here.
    let sources: Vec<PathBuf> = work.iter().map(|(_, row, _, _, _)| PathBuf::from(&row.source)).collect();
    std::thread::scope(|s| {
        let (tx, rx) = std::sync::mpsc::sync_channel::<Prepared>(LOOKAHEAD);
        s.spawn(move || {
            for src in &sources {
                if cancel.load(Ordering::Relaxed) || tx.send(prepare(video, src)).is_err() {
                    break;
                }
            }
        });
        for (i, row, name, opts, file_size) in work {
            if cancel.load(Ordering::Relaxed) {
                // Never claimed: no files were written for this entry.
                drop_cancelled(conn, &row.id);
                result.cancelled += 1;
                continue;
            }
            let base = bases[i];
            let mut p = ImportProgress {
                current: i + 1,
                total,
                done,
                failed,
                filename: name.clone(),
                file_size,
                batch_done: base,
                batch_total,
                ..Default::default()
            };
            report.send(p.clone(), true);
            report.flush_next();
            let src = Path::new(&row.source);
            let claimed = conn
                .execute(
                    "UPDATE import_queue SET status = 'importing', error = NULL WHERE id = ?1 AND status = 'pending'",
                    [&row.id],
                )
                .map(|n| n == 1)
                .unwrap_or(false);
            if !claimed {
                let _ = rx.recv(); // keep the helper's results aligned with `work`
                continue;
            }
            // Store first, then take the analysis the helper made meanwhile. The helper only
            // stops early if it died; then analyse here instead.
            let prepared = || rx.recv().unwrap_or_else(|_| prepare(video, src));
            let outcome = import_one(
                conn,
                lib,
                &row.id,
                src,
                &opts,
                &row.file_ref,
                &row.thumb_ref,
                cancel,
                prepared,
                &mut |stage, bytes| {
                    match stage {
                        ItemStage::Storing => {
                            p.phase = ImportPhase::Storing;
                            p.file_done = bytes.min(file_size);
                        }
                        ItemStage::Finishing => {
                            p.phase = ImportPhase::Finishing;
                            p.file_done = file_size;
                        }
                    }
                    p.batch_done = base + p.file_done;
                    report.send(p.clone(), stage == ItemStage::Finishing);
                },
            );
            match outcome {
                Ok(id) => {
                    result.imported.push(id);
                    done += 1;
                }
                Err(_) if cancel.load(Ordering::Relaxed) => {
                    let _ = lib.remove_refs(conn, Some(&row.file_ref), Some(&row.thumb_ref));
                    drop_cancelled(conn, &row.id);
                    result.cancelled += 1;
                    continue;
                }
                Err(e) => {
                    let _ = lib.remove_refs(conn, Some(&row.file_ref), Some(&row.thumb_ref));
                    // Keep the failed entry: the source may reappear (external drive) or the
                    // disk may have been full. The UI offers an explicit retry.
                    mark_failed(conn, &row.id, &e.to_string());
                    push_failure(&mut result, name, e.to_string());
                    done += 1;
                    failed += 1;
                }
            }
            p.done = done;
            p.failed = failed;
            p.phase = ImportPhase::Finishing;
            p.file_done = file_size;
            p.batch_done = base + file_size;
            report.send(p, true);
        }
    });
    result
}

/// Forget a queue entry the user stopped, unless its media row already committed.
fn drop_cancelled(conn: &Connection, id: &str) {
    let _ = conn.execute(
        "DELETE FROM import_queue WHERE id = ?1 AND NOT EXISTS (SELECT 1 FROM media WHERE id = ?1)",
        [id],
    );
}

fn mark_failed(conn: &Connection, id: &str, error: &str) {
    let _ = conn.execute(
        "UPDATE import_queue SET status = 'failed', error = ?2 WHERE id = ?1",
        params![id, error],
    );
}

/// Number of failed items kept for an explicit retry.
pub fn failed_import_count(conn: &Connection) -> Result<i64> {
    Ok(conn.query_row("SELECT COUNT(*) FROM import_queue WHERE status = 'failed'", [], |r| r.get(0))?)
}

/// Mark every not-yet-finished entry as failed (used when the whole worker dies,
/// e.g. an unexpected panic) so the UI can offer a retry instead of leaving them stuck.
pub fn fail_pending_imports(conn: &Connection, reason: &str) -> Result<usize> {
    Ok(conn.execute(
        "UPDATE import_queue SET status = 'failed', error = ?1 WHERE status IN ('pending', 'importing')",
        [reason],
    )?)
}

/// Move failed entries back to pending after clearing their partial files. The caller
/// then runs them with `run_import_queue`, so a missing external drive can be reattached.
pub fn retry_failed_imports(conn: &Connection, lib: &Library) -> Result<Vec<String>> {
    let rows: Vec<(String, String, String)> = {
        let mut st = conn.prepare(
            "SELECT id, file_ref, thumb_ref FROM import_queue
             WHERE status = 'failed' ORDER BY created_at, id",
        )?;
        let it = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        it.collect::<rusqlite::Result<_>>()?
    };
    let mut ids = Vec::new();
    for (id, file_ref, thumb_ref) in rows {
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM media WHERE id = ?1)",
            [&id],
            |r| r.get(0),
        )?;
        if exists {
            conn.execute("DELETE FROM import_queue WHERE id = ?1", [&id])?;
            continue;
        }
        let _ = lib.remove_refs(conn, Some(&file_ref), Some(&thumb_ref));
        conn.execute(
            "UPDATE import_queue SET status = 'pending', error = NULL WHERE id = ?1",
            [&id],
        )?;
        ids.push(id);
    }
    Ok(ids)
}

#[derive(Debug, PartialEq)]
struct SourceStamp {
    len: u64,
    modified: Option<std::time::SystemTime>,
}

impl SourceStamp {
    fn read(src: &Path) -> Result<Self> {
        let m = std::fs::metadata(src)?;
        Ok(Self { len: m.len(), modified: m.modified().ok() })
    }

    /// Refuse to import a file that changed while it was being probed/copied.
    fn verify(&self, src: &Path) -> Result<()> {
        let m = std::fs::metadata(src)?;
        if m.len() != self.len || m.modified().ok() != self.modified {
            return Err(Error::Other("読み込み中にファイルが変更されました".into()));
        }
        Ok(())
    }
}

/// Metadata and thumbnail of one source, computed before it is stored.
struct Prepared {
    stamp: Result<SourceStamp>,
    probe: thumbnail::Probe,
    thumb: Option<Vec<u8>>,
}

/// Read the source's stamp, then probe and thumbnail it. A panic inside the image decoder
/// or video backend only costs this file its metadata and thumbnail.
fn prepare(video: &dyn VideoBackend, src: &Path) -> Prepared {
    let stamp = SourceStamp::read(src);
    if stamp.is_err() {
        return Prepared { stamp, probe: thumbnail::Probe::default(), thumb: None };
    }
    let analysed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match thumbnail::classify(src) {
        Some(MediaType::Image) => (thumbnail::probe_image(src), thumbnail::image_thumbnail(src)),
        Some(MediaType::Video) => (video.probe(src), video.thumbnail(src)),
        None => (thumbnail::Probe::default(), None),
    }));
    let (probe, thumb) = analysed.unwrap_or_default();
    Prepared { stamp, probe, thumb }
}

#[allow(clippy::too_many_arguments)]
fn import_one(
    conn: &Connection,
    lib: &Library,
    id: &str,
    src: &Path,
    opts: &ImportOptions,
    expected_file_ref: &str,
    expected_thumb_ref: &str,
    cancel: &AtomicBool,
    prepared: impl FnOnce() -> Prepared,
    progress: &mut dyn FnMut(ItemStage, u64),
) -> Result<String> {
    // Every early return still collects the analysis, to stay aligned with the helper.
    let Some(kind) = thumbnail::classify(src) else {
        let _ = prepared();
        return Err(Error::Other("unsupported".into()));
    };
    let stamp = match SourceStamp::read(src) {
        Ok(stamp) => stamp,
        Err(e) => {
            let _ = prepared();
            return Err(e);
        }
    };
    let stored = lib.store_media_cancellable_with(conn, id, src, kind, cancel, &mut |n| {
        progress(ItemStage::Storing, n);
    });
    if stored.is_ok() {
        // The bytes are in; the remaining wait is the thumbnail/metadata finalisation.
        progress(ItemStage::Finishing, 0);
    }
    let Prepared { stamp: probed, probe, thumb } = prepared();
    let file_ref = stored?;
    if file_ref != expected_file_ref {
        let _ = lib.remove_refs(conn, Some(&file_ref), None);
        let _ = lib.remove_refs(conn, Some(expected_file_ref), None);
        return Err(Error::Other("保存先が一致しません".into()));
    }
    // The probe stamp was taken before analysis, this one before storing: both must match the
    // file as it is now, so metadata, thumbnail and stored bytes all come from the same file.
    if probed? != stamp {
        return Err(Error::Other("読み込み中にファイルが変更されました".into()));
    }
    stamp.verify(src)?;
    let thumb_ref = match &thumb {
        Some(bytes) => match lib.store_thumbnail(conn, id, bytes) {
            Ok(r) if r == expected_thumb_ref => Some(r),
            Ok(r) => {
                let _ = lib.remove_refs(conn, Some(&r), None);
                let _ = lib.remove_refs(conn, None, Some(expected_thumb_ref));
                None
            }
            Err(_) => {
                let _ = lib.remove_refs(conn, None, Some(expected_thumb_ref));
                None
            }
        },
        None => None,
    };
    stamp.verify(src)?;

    let original = file_name(src);
    let title = opts.title.clone().unwrap_or_else(|| {
        src.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| original.clone())
    });

    let commit = (|| -> Result<()> {
        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO media (id, title, original_filename, file_path, media_type, mime_type, file_size,
                width, height, duration, thumbnail_path, category_id, memo, favorite, rating, captured_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16)",
            params![
                id, title, original, file_ref, kind.as_str(), thumbnail::mime_for(src), stamp.len as i64,
                probe.width, probe.height, probe.duration, thumb_ref,
                opts.category_id, opts.memo, opts.favorite as i64, opts.rating.clamp(0, 5), opts.captured_at,
            ],
        )?;
        set_tags(&tx, id, &opts.tags)?;
        tx.execute("DELETE FROM import_queue WHERE id = ?1", [id])?;
        tx.commit()?;
        Ok(())
    })();
    if let Err(e) = commit {
        let _ = lib.remove_refs(conn, Some(&file_ref), thumb_ref.as_deref());
        return Err(e);
    }
    Ok(id.to_string())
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

/// Categories in list order with the number of videos in each, and the number of all videos.
pub fn categories_with_video_counts(conn: &Connection) -> Result<(Vec<(Category, i64)>, i64)> {
    let mut st = conn.prepare(
        "SELECT category_id, COUNT(*) FROM media WHERE media_type = 'video' GROUP BY category_id",
    )?;
    let counts = st
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<HashMap<Option<String>, i64>>>()?;
    let total = counts.values().sum();
    let categories = list_categories(conn)?
        .into_iter()
        .map(|c| {
            let n = counts.get(&Some(c.id.clone())).copied().unwrap_or(0);
            (c, n)
        })
        .collect();
    Ok((categories, total))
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
