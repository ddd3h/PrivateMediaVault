use std::io::{Read, Seek, SeekFrom};
use vault_core::{legacy, media, search, thumbnail::NoVideo, Error, ImportOptions, Library, VaultPaths};

fn png(dir: &std::path::Path, name: &str, w: u32, h: u32) -> std::path::PathBuf {
    let p = dir.join(name);
    image::RgbImage::from_fn(w, h, |x, y| image::Rgb([(x % 251) as u8, (y % 241) as u8, 7])).save(&p).unwrap();
    p
}

#[test]
fn create_open_import_search_and_wrong_password() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("lib.pmvault");
    let lib = Library::create_container(&file, "pa'ss x'00'").unwrap();
    let conn = lib.open_connection().unwrap();

    let src = png(dir.path(), "cat.png", 640, 480);
    let res = media::import_files(
        &conn, &lib, &NoVideo, &[src],
        &ImportOptions { tags: vec!["pet".into()], ..Default::default() }, &mut |_| {},
    );
    assert_eq!(res.imported.len(), 1, "{:?}", res.failed);
    let item = media::get(&conn, &res.imported[0]).unwrap().unwrap();
    assert!(item.file_path.starts_with("pmv:") && item.thumbnail_path.as_deref().unwrap().starts_with("pmv:"));
    let (hits, _) = search::search(&conn, "tag:pet cat", 10, 0).unwrap();
    assert_eq!(hits.len(), 1);
    drop(conn);

    // Nothing readable on disk: the plaintext PNG signature must not appear in the container.
    let raw = std::fs::read(&file).unwrap();
    assert!(!raw.windows(4).any(|w| w == b"\x89PNG"));
    assert!(!raw.windows(6).any(|w| w == b"SQLite"));

    assert!(matches!(Library::open_container(&file, "wrong"), Err(Error::BadPassword)));
    let again = Library::open_container(&file, "pa'ss x'00'").unwrap();
    let conn = again.open_connection().unwrap();
    assert_eq!(media::list(&conn, None, 10, 0).unwrap().1, 1);
    let thumb = again.read_all(item.thumbnail_path.as_deref().unwrap()).unwrap();
    assert_eq!(&thumb[..2], b"\xff\xd8"); // JPEG
}

#[test]
fn reader_streams_and_seeks_across_chunks() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("lib.pmvault");
    let lib = Library::create_container(&file, "pw").unwrap();
    let conn = lib.open_connection().unwrap();

    // 2.5 MiB of recognisable bytes -> 3 chunks. Stored under an image extension so it imports.
    let data: Vec<u8> = (0..2_621_440u32).map(|i| (i.wrapping_mul(2654435761) >> 24) as u8).collect();
    let src = dir.path().join("blob.png");
    std::fs::write(&src, &data).unwrap();
    let r = lib.store_media(&conn, "m1", &src, vault_core::MediaType::Image).unwrap();

    let mut rd = lib.open_reader(&r).unwrap();
    assert_eq!(rd.len(), data.len() as u64);
    let mut all = Vec::new();
    rd.read_to_end(&mut all).unwrap();
    assert_eq!(all, data);

    rd.seek(SeekFrom::Start(1_048_570)).unwrap(); // straddles chunk 0/1
    let mut buf = [0u8; 16];
    rd.read_exact(&mut buf).unwrap();
    assert_eq!(&buf[..], &data[1_048_570..1_048_586]);
    rd.seek(SeekFrom::End(-4)).unwrap();
    let mut tail = Vec::new();
    rd.read_to_end(&mut tail).unwrap();
    assert_eq!(tail, &data[data.len() - 4..]);

    // Deleting frees the data and the file shrinks after vacuum.
    conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(())).unwrap();
    let before = std::fs::metadata(&file).unwrap().len();
    assert!(before > 2_000_000);
    lib.delete(&conn, &r, None).unwrap();
    vault_core::db::close_connection(conn).unwrap();
    assert!(std::fs::metadata(&file).unwrap().len() < before);
}

#[test]
fn migrates_old_folder_library_into_container() {
    let dir = tempfile::tempdir().unwrap();
    let old_root = dir.path().join("SecretLibrary");
    std::fs::create_dir_all(&old_root).unwrap();
    let old = VaultPaths::new(&old_root);
    let old_lib = Library::folder(old.clone());
    vault_core::migrate::migrate(&old).unwrap();
    let oc = old_lib.open_connection().unwrap();
    let cat = media::create_category(&oc, "旅行", None).unwrap();
    let res = media::import_files(
        &oc, &old_lib, &NoVideo,
        &[png(dir.path(), "a.png", 100, 50), png(dir.path(), "b.png", 80, 80)],
        &ImportOptions { tags: vec!["t1".into()], category_id: Some(cat.id.clone()), rating: 4, favorite: true, ..Default::default() },
        &mut |_| {},
    );
    assert_eq!(res.imported.len(), 2);
    vault_core::db::close_connection(oc).unwrap();

    let new_lib = Library::create_container(&dir.path().join("new.pmvault"), "pw").unwrap();
    let mut seen = 0;
    let stats = legacy::migrate_folder_to_container(&old, &new_lib, &mut |d, _| seen = d).unwrap();
    assert_eq!((stats.migrated, stats.missing_files.len(), seen), (2, 0, 2));

    let conn = new_lib.open_connection().unwrap();
    let (items, total) = media::list(&conn, None, 10, 0).unwrap();
    assert_eq!(total, 2);
    for m in &items {
        assert!(m.file_path.starts_with("pmv:"));
        assert_eq!((m.rating, m.favorite, m.category_id.as_deref(), m.tags.as_slice()), (4, true, Some(cat.id.as_str()), &["t1".to_string()][..]));
        assert!(new_lib.read_all(&m.file_path).unwrap().starts_with(b"\x89PNG"));
    }
    let tags = media::list_tags(&conn).unwrap();
    assert_eq!(tags[0].usage_count, 2);
    // Repeatable: second run skips everything.
    let again = legacy::migrate_folder_to_container(&old, &new_lib, &mut |_, _| {}).unwrap();
    assert_eq!((again.migrated, again.skipped_existing), (0, 2));
    // Old library untouched.
    assert_eq!(media::list(&old_lib.open_connection().unwrap(), None, 10, 0).unwrap().1, 2);
}

#[test]
fn password_change_reencrypts() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("lib.pmvault");
    let lib = Library::create_container(&file, "old").unwrap();
    let conn = lib.open_connection().unwrap();
    let lib2 = lib.change_password(&conn, "new").unwrap();
    vault_core::db::close_connection(conn).unwrap();
    assert!(matches!(Library::open_container(&file, "old"), Err(Error::BadPassword)));
    Library::open_container(&file, "new").unwrap();
    let _ = lib2;
}
