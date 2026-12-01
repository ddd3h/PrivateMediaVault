use std::io::{Read, Seek, SeekFrom};
use vault_core::{legacy, media, search, thumbnail::NoVideo, Error, ImportOptions, Library, MediaType};

fn png(dir: &std::path::Path, name: &str, w: u32, h: u32) -> std::path::PathBuf {
    let p = dir.join(name);
    image::RgbImage::from_fn(w, h, |x, y| image::Rgb([(x % 251) as u8, (y % 241) as u8, 7])).save(&p).unwrap();
    p
}

fn all_files(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    walkdir::WalkDir::new(dir).into_iter().flatten().filter(|e| e.file_type().is_file()).map(|e| e.into_path()).collect()
}

#[test]
fn create_import_search_wrong_password_and_no_plaintext() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("MyVault");
    let lib = Library::create_vault(&root, "pa'ss x'00'").unwrap();
    let conn = lib.open_connection().unwrap();
    let src = png(dir.path(), "cat.png", 640, 480);
    let res = media::import_files(
        &conn, &lib, &NoVideo, &[src],
        &ImportOptions { tags: vec!["pet".into()], ..Default::default() }, &mut |_| {},
    );
    assert_eq!(res.imported.len(), 1, "{:?}", res.failed);
    let item = media::get(&conn, &res.imported[0]).unwrap().unwrap();
    assert!(item.file_path.starts_with("pmv:"));
    let (hits, _) = search::search(&conn, "tag:pet cat", 10, 0).unwrap();
    assert_eq!(hits.len(), 1);
    vault_core::db::close_connection(conn).unwrap();

    // Every file on disk is ciphertext.
    for f in all_files(&root) {
        let name = f.file_name().unwrap().to_string_lossy().into_owned();
        if name == "vault.pmv" {
            continue;
        }
        let raw = std::fs::read(&f).unwrap();
        assert!(!raw.windows(4).any(|w| w == b"\x89PNG"), "{name}");
        assert!(!raw.windows(6).any(|w| w == b"SQLite"), "{name}");
        assert!(!raw.windows(2).any(|w| w == b"\xff\xd8") || raw.len() > 64, "{name}");
    }
    // Names are random ids, never the original file name.
    assert!(all_files(&root).iter().all(|f| !f.to_string_lossy().contains("cat")));

    assert!(matches!(Library::open_vault(&root, "wrong"), Err(Error::BadPassword)));
    let again = Library::open_vault(&root, "pa'ss x'00'").unwrap();
    let conn = again.open_connection().unwrap();
    assert_eq!(media::list(&conn, None, 10, 0).unwrap().1, 1);
    assert!(again.read_all(&item.file_path).unwrap().starts_with(b"\x89PNG"));
    let thumb = again.read_all(item.thumbnail_path.as_deref().unwrap()).unwrap();
    assert_eq!(&thumb[..2], b"\xff\xd8");

    // Delete removes both files.
    let before = all_files(&root).len();
    media::delete(&conn, &again, &item.id).unwrap();
    assert_eq!(all_files(&root).len(), before - 2);
}

#[test]
fn streams_seeks_and_detects_tampering() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("v");
    let lib = Library::create_vault(&root, "pw").unwrap();
    let conn = lib.open_connection().unwrap();
    let data: Vec<u8> = (0..2_621_440u32).map(|i| (i.wrapping_mul(2654435761) >> 24) as u8).collect();
    let src = dir.path().join("blob.bin");
    std::fs::write(&src, &data).unwrap();
    let r = lib.store_media(&conn, "m1", &src, MediaType::Video).unwrap();

    let mut rd = lib.open_reader(&r).unwrap();
    assert_eq!(rd.len(), data.len() as u64);
    let mut all = Vec::new();
    rd.read_to_end(&mut all).unwrap();
    assert_eq!(all, data);
    rd.seek(SeekFrom::Start(1_048_570)).unwrap();
    let mut buf = [0u8; 16];
    rd.read_exact(&mut buf).unwrap();
    assert_eq!(&buf[..], &data[1_048_570..1_048_586]);
    rd.seek(SeekFrom::End(-4)).unwrap();
    let mut tail = Vec::new();
    rd.read_to_end(&mut tail).unwrap();
    assert_eq!(tail, &data[data.len() - 4..]);

    // Empty and exact-chunk-size files.
    for (n, id) in [(0usize, "e0"), (1 << 20, "e1")] {
        let p = dir.path().join(format!("{id}.bin"));
        std::fs::write(&p, vec![9u8; n]).unwrap();
        let r = lib.store_media(&conn, id, &p, MediaType::Image).unwrap();
        assert_eq!(lib.read_all(&r).unwrap().len(), n);
    }

    // Truncating the last chunk or flipping a byte must fail, not return wrong data.
    let blob = root.join("blobs/m1/m1.bin");
    let good = std::fs::read(&blob).unwrap();
    let mut bad = good.clone();
    bad[100] ^= 1;
    std::fs::write(&blob, &bad).unwrap();
    assert!(lib.read_all(&r).is_err());
    std::fs::write(&blob, &good[..good.len() - (1 << 20) - 16]).unwrap(); // drop one whole chunk
    assert!(lib.read_all(&r).is_err());
}

#[test]
fn password_change_is_instant_and_keeps_media() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("v");
    let lib = Library::create_vault(&root, "old").unwrap();
    let conn = lib.open_connection().unwrap();
    let res = media::import_files(&conn, &lib, &NoVideo, &[png(dir.path(), "a.png", 50, 50)], &ImportOptions::default(), &mut |_| {});
    assert_eq!(res.imported.len(), 1);
    let blob_files: Vec<_> = all_files(&root.join("blobs")).iter().map(|f| std::fs::metadata(f).unwrap().modified().unwrap()).collect();
    lib.change_password(&conn, "new").unwrap();
    drop(conn);
    assert!(matches!(Library::open_vault(&root, "old"), Err(Error::BadPassword)));
    let again = Library::open_vault(&root, "new").unwrap();
    assert_eq!(media::list(&again.open_connection().unwrap(), None, 10, 0).unwrap().1, 1);
    // Media files were not rewritten.
    let after: Vec<_> = all_files(&root.join("blobs")).iter().map(|f| std::fs::metadata(f).unwrap().modified().unwrap()).collect();
    assert_eq!(blob_files, after);
}

#[test]
fn converts_single_file_library_to_folder_library() {
    let dir = tempfile::tempdir().unwrap();
    let file = Library::create_container(&dir.path().join("a.pmvault"), "pw").unwrap();
    let c = file.open_connection().unwrap();
    let cat = media::create_category(&c, "旅行", None).unwrap();
    let res = media::import_files(
        &c, &file, &NoVideo, &[png(dir.path(), "a.png", 100, 50), png(dir.path(), "b.png", 80, 80)],
        &ImportOptions { tags: vec!["t1".into()], category_id: Some(cat.id.clone()), rating: 4, favorite: true, ..Default::default() },
        &mut |_| {},
    );
    assert_eq!(res.imported.len(), 2);
    vault_core::db::close_connection(c).unwrap();

    let folder = Library::create_vault(&dir.path().join("v"), "pw2").unwrap();
    let stats = legacy::convert_library(&file, &folder, &mut |_, _| {}).unwrap();
    assert_eq!((stats.migrated, stats.missing_files.len()), (2, 0));
    let conn = folder.open_connection().unwrap();
    let (items, total) = media::list(&conn, None, 10, 0).unwrap();
    assert_eq!(total, 2);
    for m in &items {
        assert_eq!((m.rating, m.favorite, m.category_id.as_deref(), m.tags.as_slice()), (4, true, Some(cat.id.as_str()), &["t1".to_string()][..]));
        assert!(folder.read_all(&m.file_path).unwrap().starts_with(b"\x89PNG"));
        assert_eq!(&folder.read_all(m.thumbnail_path.as_deref().unwrap()).unwrap()[..2], b"\xff\xd8");
    }
    let again = legacy::convert_library(&file, &folder, &mut |_, _| {}).unwrap();
    assert_eq!((again.migrated, again.skipped_existing), (0, 2));
}

#[test]
fn interrupted_vault_import_resumes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("v");
    let lib = Library::create_vault(&root, "pw").unwrap();
    let conn = lib.open_connection().unwrap();
    let src = png(dir.path(), "resume.png", 30, 20);
    let queued = media::enqueue_imports(&conn, &lib, &[src.clone()], &ImportOptions::default()).unwrap();
    let id = queued.ids[0].clone();

    lib.store_media(&conn, &id, &src, MediaType::Image).unwrap();
    conn.execute("UPDATE import_queue SET status = 'importing' WHERE id = ?1", [id.as_str()]).unwrap();
    lib.recover(&conn).unwrap();
    // The complete blob is still referenced by the queue, so recovery keeps it.
    assert!(all_files(&root.join("blobs")).iter().any(|f| f.file_name().unwrap().to_string_lossy() == format!("{id}.bin")));

    let ids = media::resume_imports(&conn, &lib).unwrap();
    assert_eq!(ids, vec![id.clone()]);
    assert!(!all_files(&root.join("blobs")).iter().any(|f| f.file_name().unwrap().to_string_lossy() == format!("{id}.bin")));

    let res = media::run_import_queue(&conn, &lib, &NoVideo, &ids, &mut |_| {});
    assert_eq!(res.imported, vec![id.clone()], "{:?}", res.failures);
    assert_eq!(media::list(&conn, None, 10, 0).unwrap().1, 1);
    assert!(lib.read_all(&format!("pmv:{id}")).unwrap().starts_with(b"\x89PNG"));
    let queue: i64 = conn.query_row("SELECT COUNT(*) FROM import_queue", [], |r| r.get(0)).unwrap();
    assert_eq!(queue, 0);
}

#[test]
fn converts_between_all_three_types() {
    let dir = tempfile::tempdir().unwrap();
    let file = Library::create_container(&dir.path().join("a.pmvault"), "pw").unwrap();
    let c = file.open_connection().unwrap();
    let res = media::import_files(
        &c, &file, &NoVideo, &[png(dir.path(), "a.png", 100, 50)],
        &ImportOptions { tags: vec!["t1".into()], rating: 3, ..Default::default() }, &mut |_| {},
    );
    assert_eq!(res.imported.len(), 1);
    vault_core::db::close_connection(c).unwrap();

    // file -> plain folder
    let plain = Library::create_plain(&dir.path().join("plain")).unwrap();
    let st = legacy::convert_library(&file, &plain, &mut |_, _| {}).unwrap();
    assert_eq!(st.migrated, 1);
    let pc = plain.open_connection().unwrap();
    let (items, _) = media::list(&pc, None, 10, 0).unwrap();
    assert!(items[0].file_path.ends_with(".png"), "{}", items[0].file_path);
    assert!(std::fs::read(&items[0].file_path).unwrap().starts_with(b"\x89PNG"));
    assert_eq!((items[0].rating, items[0].tags.as_slice()), (3, &["t1".to_string()][..]));
    vault_core::db::close_connection(pc).unwrap();

    // plain folder -> encrypted folder -> single file
    let vault = Library::create_vault(&dir.path().join("vault"), "pw").unwrap();
    assert_eq!(legacy::convert_library(&plain, &vault, &mut |_, _| {}).unwrap().migrated, 1);
    let back = Library::create_container(&dir.path().join("b.pmvault"), "pw").unwrap();
    assert_eq!(legacy::convert_library(&vault, &back, &mut |_, _| {}).unwrap().migrated, 1);
    let bc = back.open_connection().unwrap();
    let (items, _) = media::list(&bc, None, 10, 0).unwrap();
    assert!(back.read_all(&items[0].file_path).unwrap().starts_with(b"\x89PNG"));
}
