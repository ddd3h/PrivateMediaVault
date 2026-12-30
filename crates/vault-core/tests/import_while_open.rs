use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};
use vault_core::{db, MediaType, Library};

fn insert_unfinished_blob(conn: &rusqlite::Connection, id: &str) {
    conn.execute("INSERT INTO blobs (id, size, complete) VALUES (?1, 0, 0)", [id]).unwrap();
    conn.execute("INSERT INTO blob_chunks (blob_id, idx, data) VALUES (?1, 0, x'0102')", [id]).unwrap();
}

fn count(conn: &rusqlite::Connection, sql: &str) -> i64 {
    conn.query_row(sql, [], |r| r.get(0)).unwrap()
}

#[test]
fn closing_does_not_wait_for_a_running_import() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("lib.pmvault");
    let lib = Library::create_container(&file, "pw").unwrap();
    let a = lib.open_connection().unwrap();
    let b = lib.open_connection().unwrap();

    // The import holds the write lock.
    a.execute_batch("BEGIN IMMEDIATE").unwrap();
    let started = Instant::now();
    let res = db::close_connection(b);
    let elapsed = started.elapsed();
    assert!(res.is_ok(), "close failed: {:?}", res.err());
    assert!(elapsed < Duration::from_secs(1), "close waited {:?}", elapsed);
    a.execute_batch("COMMIT").unwrap();
}

#[test]
fn opening_a_container_keeps_a_running_import() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("lib.pmvault");
    let lib = Library::create_container(&file, "pw").unwrap();
    let conn = lib.open_connection().unwrap();
    insert_unfinished_blob(&conn, "x");
    db::close_connection(conn).unwrap();

    // Unlocking again while the import is still writing must not remove its data.
    let lib = Library::open_container(&file, "pw").unwrap();
    let conn = lib.open_connection().unwrap();
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM blobs WHERE id = 'x'"), 1);
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM blob_chunks WHERE blob_id = 'x'"), 1);

    // Cleanup after a crash still works when it is asked for explicitly.
    lib.recover(&conn).unwrap();
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM blobs WHERE id = 'x'"), 0);
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM blob_chunks WHERE blob_id = 'x'"), 0);
}

#[test]
fn opening_a_vault_keeps_a_running_import() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("MyVault");
    let lib = Library::create_vault(&root, "pw").unwrap();
    let shard = root.join("blobs").join("ab");
    std::fs::create_dir_all(&shard).unwrap();
    let tmp = shard.join("abcdef.tmp");
    std::fs::write(&tmp, b"partial").unwrap();
    drop(lib);

    let lib = Library::open_vault(&root, "pw").unwrap();
    assert!(tmp.exists(), "open_vault removed a temp file of a running import");

    lib.recover(&lib.open_connection().unwrap()).unwrap();
    assert!(!tmp.exists(), "recover should remove temp files");
}

#[test]
fn reports_an_import_whose_data_was_removed() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("lib.pmvault");
    let lib = Library::create_container(&file, "pw").unwrap();
    let conn = lib.open_connection().unwrap();

    // Several MB so that the import writes more than one chunk.
    let src = dir.path().join("big.png");
    let data: Vec<u8> = (0..4_000_000u32).map(|i| (i.wrapping_mul(2654435761) >> 24) as u8).collect();
    std::fs::write(&src, &data).unwrap();

    let res = lib.store_media_cancellable_with(
        &conn,
        "x",
        &src,
        MediaType::Video,
        &AtomicBool::new(false),
        &mut |_| {
            // Simulates the blob row being removed while the import runs (e.g. by a recovery).
            conn.execute("DELETE FROM blobs WHERE id = 'x'", []).unwrap();
        },
    );
    assert!(res.is_err(), "import reported success although its data was removed");
    assert_eq!(count(&conn, "SELECT COUNT(*) FROM blob_chunks WHERE blob_id = 'x'"), 0);
}
