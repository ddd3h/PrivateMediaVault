use rusqlite::Connection;
use vault_core::{db, media, migrate, search, thumbnail::NoVideo, ImportOptions, Library, VaultPaths};

/// A DB as an old v0.1.0 build wrote it: no category_id/memo/rating/captured_at/thumbnail_path,
/// no FTS table, stale tag counts.
fn old_v010_vault(root: &std::path::Path) -> VaultPaths {
    let paths = VaultPaths::new(root);
    let conn = Connection::open(paths.db()).unwrap();
    conn.execute_batch(
        "CREATE TABLE tags (id TEXT PRIMARY KEY, name TEXT NOT NULL UNIQUE, usage_count INTEGER NOT NULL DEFAULT 0);
         CREATE TABLE media (id TEXT PRIMARY KEY, title TEXT NOT NULL, original_filename TEXT NOT NULL,
            file_path TEXT NOT NULL UNIQUE, media_type TEXT NOT NULL, mime_type TEXT NOT NULL,
            file_size INTEGER NOT NULL, width INTEGER, height INTEGER, duration REAL,
            favorite INTEGER NOT NULL DEFAULT 0,
            created_at TEXT NOT NULL DEFAULT '2025-01-01T00:00:00.000Z',
            updated_at TEXT NOT NULL DEFAULT '2025-01-01T00:00:00.000Z');
         CREATE TABLE media_tags (media_id TEXT NOT NULL, tag_id TEXT NOT NULL, PRIMARY KEY (media_id, tag_id));
         INSERT INTO media (id,title,original_filename,file_path,media_type,mime_type,file_size,width,height)
            VALUES ('m1','Holiday','h.mp4','/Volumes/SecretLibrary/media/video/a.mp4','video','video/mp4',10,1920,1080);
         INSERT INTO tags VALUES ('t1','beach',99);
         INSERT INTO media_tags VALUES ('m1','t1');",
    )
    .unwrap();
    drop(conn);
    paths
}

#[test]
fn migrates_old_db_in_place_with_backup() {
    let dir = tempfile::tempdir().unwrap();
    let paths = old_v010_vault(dir.path());

    let r = migrate::migrate(&paths).unwrap();
    assert!(r.backed_up && r.fts_rebuilt && !r.already_migrated);
    assert!(paths.db_backup().exists());

    let conn = db::open_connection(&paths).unwrap();
    let usage: i64 = conn.query_row("SELECT usage_count FROM tags WHERE id='t1'", [], |r| r.get(0)).unwrap();
    assert_eq!(usage, 1, "stale tag count fixed");
    let item = media::get(&conn, "m1").unwrap().unwrap();
    assert_eq!(item.tags, vec!["beach"]);
    assert_eq!(item.rating, 0);
    let (hits, total) = search::search(&conn, "tag:beach width:>=1920 Holiday", 50, 0).unwrap();
    assert_eq!((hits.len(), total), (1, 1));

    let again = migrate::migrate(&paths).unwrap();
    assert!(again.already_migrated);
}

#[test]
fn import_roundtrip_and_rollback_compat() {
    let dir = tempfile::tempdir().unwrap();
    let vault = dir.path().join("vault");
    std::fs::create_dir_all(&vault).unwrap();
    let paths = VaultPaths::new(&vault);
    migrate::migrate(&paths).unwrap();
    let conn = db::open_connection(&paths).unwrap();

    let png = dir.path().join("pic.png");
    image::RgbImage::new(64, 32).save(&png).unwrap();
    let lib = Library::folder(paths.clone());
    let res = media::import_files(
        &conn, &lib, &NoVideo, &[png.clone(), dir.path().join("missing.png")],
        &ImportOptions { tags: vec!["a".into(), "b".into()], favorite: true, ..Default::default() },
        &mut |_| {},
    );
    assert_eq!((res.imported.len(), res.failed.len()), (1, 1));
    assert_eq!(res.failures.len(), 1);
    assert!(!res.failures[0].reason.is_empty());
    let item = media::get(&conn, &res.imported[0]).unwrap().unwrap();
    assert_eq!((item.width, item.height, item.favorite), (Some(64), Some(32), true));
    assert!(std::path::Path::new(item.thumbnail_path.as_ref().unwrap()).exists());

    // FTS entry exists and the v0.1.0 query shapes still work.
    let n: i64 = conn.query_row("SELECT COUNT(*) FROM media_fts", [], |r| r.get(0)).unwrap();
    assert_eq!(n, 1);

    media::delete(&conn, &lib, &item.id).unwrap();
    assert!(media::get(&conn, &item.id).unwrap().is_none());
    let (_, total) = media::list(&conn, None, 50, 0).unwrap();
    assert_eq!(total, 0);
}

#[test]
fn interrupted_folder_import_resumes_from_queue() {
    let dir = tempfile::tempdir().unwrap();
    let vault = dir.path().join("vault");
    std::fs::create_dir_all(&vault).unwrap();
    let paths = VaultPaths::new(&vault);
    migrate::migrate(&paths).unwrap();
    let lib = Library::folder(paths);
    let conn = lib.open_connection().unwrap();

    let src = dir.path().join("holiday.png");
    image::RgbImage::new(40, 30).save(&src).unwrap();
    let opts = ImportOptions { tags: vec!["trip".into()], ..Default::default() };
    let queued = media::enqueue_imports(&conn, &lib, &[src], &opts).unwrap();
    assert_eq!(queued.ids.len(), 1);
    let id = queued.ids[0].clone();

    // Simulate a crash after the file write but before the media row commit.
    let file_ref: String = conn
        .query_row("SELECT file_ref FROM import_queue WHERE id = ?1", [&id], |r| r.get(0))
        .unwrap();
    let path = std::path::Path::new(&file_ref);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, b"half-written").unwrap();
    conn.execute("UPDATE import_queue SET status = 'importing' WHERE id = ?1", [&id]).unwrap();

    lib.recover(&conn).unwrap();
    let ids = media::resume_imports(&conn, &lib).unwrap();
    assert_eq!(ids, vec![id.clone()]);
    assert!(!path.exists(), "partial file was not removed");
    assert_eq!(media::list(&conn, None, 10, 0).unwrap().1, 0);

    let res = media::run_import_queue(&conn, &lib, &NoVideo, &ids, &mut |_| {});
    assert_eq!(res.imported, vec![id.clone()], "{:?}", res.failures);
    assert_eq!(media::list(&conn, None, 10, 0).unwrap().1, 1);
    assert_eq!(media::get(&conn, &id).unwrap().unwrap().tags, vec!["trip".to_string()]);
    let queue: i64 = conn.query_row("SELECT COUNT(*) FROM import_queue", [], |r| r.get(0)).unwrap();
    assert_eq!(queue, 0);
}

#[test]
fn failed_import_can_be_retried() {
    let dir = tempfile::tempdir().unwrap();
    let vault = dir.path().join("vault");
    std::fs::create_dir_all(&vault).unwrap();
    let paths = VaultPaths::new(&vault);
    migrate::migrate(&paths).unwrap();
    let lib = Library::folder(paths);
    let conn = lib.open_connection().unwrap();

    let src = dir.path().join("gone.png");
    image::RgbImage::new(20, 20).save(&src).unwrap();
    let queued = media::enqueue_imports(&conn, &lib, &[src.clone()], &ImportOptions::default()).unwrap();
    let file_ref: String = conn
        .query_row("SELECT file_ref FROM import_queue WHERE id = ?1", [&queued.ids[0]], |r| r.get(0))
        .unwrap();
    std::fs::create_dir_all(std::path::Path::new(&file_ref).parent().unwrap()).unwrap();
    std::fs::write(&file_ref, b"partial").unwrap();
    std::fs::remove_file(&src).unwrap();

    let res = media::run_import_queue(&conn, &lib, &NoVideo, &queued.ids, &mut |_| {});
    assert_eq!(res.imported.len(), 0);
    assert_eq!(res.failures.len(), 1);
    assert!(!res.failures[0].reason.is_empty());
    assert!(!std::path::Path::new(&file_ref).exists());
    assert_eq!(media::failed_import_count(&conn).unwrap(), 1);
    assert_eq!(media::list(&conn, None, 10, 0).unwrap().1, 0);

    // The cause is fixed (the source is back): retry the same queue entry.
    image::RgbImage::new(20, 20).save(&src).unwrap();
    let ids = media::retry_failed_imports(&conn, &lib).unwrap();
    assert_eq!(ids, queued.ids);
    let res = media::run_import_queue(&conn, &lib, &NoVideo, &ids, &mut |_| {});
    assert_eq!(res.imported, ids);
    assert_eq!(media::list(&conn, None, 10, 0).unwrap().1, 1);
    assert_eq!(media::failed_import_count(&conn).unwrap(), 0);
}
