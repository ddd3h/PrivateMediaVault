use std::io::{Read, Seek, SeekFrom};
use vault_core::{legacy, media, search, thumbnail::NoVideo, Error, ImportOptions, ImportPhase, Library, MediaType};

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

fn read_blob(dir: &std::path::Path, mk: &vault_core::vaultdir::MasterKey, name: &str, chunk: usize) -> Vec<u8> {
    let mut f = vault_core::vaultdir::BlobFile::open(dir, mk, name, chunk).unwrap();
    let mut out = Vec::new();
    f.read_to_end(&mut out).unwrap();
    assert_eq!(out.len() as u64, f.len());
    out
}

#[test]
fn blob_written_by_v0_2_1_still_decrypts() {
    // Sealed one chunk at a time by the v0.2.1 code on x86_64. Guards the on-disk format
    // against changes in batching and in the ChaCha20 backend (e.g. NEON on Apple Silicon).
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/blob-v1");
    let mk = zeroize::Zeroizing::new([7u8; 32]);
    let expected: Vec<u8> = (0..10_000u32).map(|i| (i * 7 + 3) as u8).collect();
    assert_eq!(read_blob(&dir, &mk, "fixture", 4096), expected);
}

#[test]
fn parallel_sealing_round_trips_at_batch_boundaries() {
    let dir = tempfile::tempdir().unwrap();
    let mk = zeroize::Zeroizing::new([9u8; 32]);
    let chunk = 64;
    for size in [0, 1, chunk - 1, chunk, chunk + 1, 7 * chunk, 8 * chunk, 8 * chunk + 1, 17 * chunk + 5, 40 * chunk] {
        let data: Vec<u8> = (0..size).map(|i| (i * 13 + size) as u8).collect();
        let name = format!("b{size}");
        vault_core::vaultdir::put(dir.path(), &mk, &name, &mut &data[..], size as u64, chunk).unwrap();
        assert_eq!(read_blob(dir.path(), &mk, &name, chunk), data, "size {size}");
        let path = vault_core::vaultdir::blob_path(dir.path(), &name).unwrap();
        let len = std::fs::metadata(path).unwrap().len();
        assert_eq!(len, 32 + size.div_ceil(chunk).max(1) as u64 * 16 + size as u64, "size {size}");
    }
    // A source shorter than announced is rejected and leaves no blob behind.
    let short = vec![1u8; 3 * chunk];
    assert!(vault_core::vaultdir::put(dir.path(), &mk, "short", &mut &short[..], 20 * chunk as u64, chunk).is_err());
    assert!(!vault_core::vaultdir::blob_path(dir.path(), "short").unwrap().exists());
}

/// Fake backend that is slow and tags each thumbnail with the source's file name.
struct NamedThumbs;
impl vault_core::thumbnail::VideoBackend for NamedThumbs {
    fn probe(&self, path: &std::path::Path) -> vault_core::thumbnail::Probe {
        let n = path.file_stem().unwrap().to_string_lossy().trim_start_matches("clip").parse::<i64>().unwrap();
        vault_core::thumbnail::Probe { width: Some(n), height: Some(1), duration: Some(n as f64) }
    }
    fn thumbnail(&self, src: &std::path::Path) -> Option<Vec<u8>> {
        std::thread::sleep(std::time::Duration::from_millis(30));
        let name = src.file_name().unwrap().to_string_lossy();
        (!name.contains('3')).then(|| format!("\u{ff}\u{d8}{name}").into_bytes())
    }
}

#[test]
fn lookahead_analysis_matches_each_file() {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::create_vault(&dir.path().join("V"), "pw").unwrap();
    let conn = lib.open_connection().unwrap();
    let mut files = Vec::new();
    for n in 0..6 {
        let p = dir.path().join(format!("clip{n}.mp4"));
        std::fs::write(&p, vec![n as u8; 3000 + n * 1000]).unwrap();
        files.push(p);
    }
    // A missing source fails alone; the others keep their own metadata.
    files.insert(2, dir.path().join("clip9.mp4"));
    let mut starts = Vec::new();
    let mut last = None;
    let res = media::import_files(&conn, &lib, &NamedThumbs, &files, &ImportOptions::default(), &mut |p| {
        if starts.last() != Some(&p.filename) {
            starts.push(p.filename.clone());
        }
        last = Some(p);
    });
    assert_eq!(res.imported.len(), 6, "{:?}", res.failures);
    assert_eq!(res.failed, vec!["clip9.mp4".to_string()]);
    assert_eq!(
        starts,
        ["clip0.mp4", "clip1.mp4", "clip9.mp4", "clip2.mp4", "clip3.mp4", "clip4.mp4", "clip5.mp4"]
            .map(String::from)
            .to_vec()
    );
    let last = last.unwrap();
    assert_eq!((last.total, last.done, last.failed), (7, 7, 1));
    assert_eq!(last.batch_done, last.batch_total);
    assert_eq!(last.batch_total, (0..6).map(|n| 3000 + n * 1000).sum::<u64>());
    for id in &res.imported {
        let item = media::get(&conn, id).unwrap().unwrap();
        let n: i64 = item.original_filename.trim_start_matches("clip").trim_end_matches(".mp4").parse().unwrap();
        assert_eq!(item.width, Some(n));
        assert_eq!(item.file_size, 3000 + n * 1000);
        assert_eq!(lib.read_all(&item.file_path).unwrap(), vec![n as u8; (3000 + n * 1000) as usize]);
        match item.thumbnail_path.as_deref() {
            Some(t) => assert_eq!(lib.read_all(t).unwrap(), format!("\u{ff}\u{d8}{}", item.original_filename).into_bytes()),
            None => assert_eq!(n, 3),
        }
    }
}

#[test]
fn import_reports_byte_progress_for_each_backend() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("big.mp4");
    let size: usize = (10 << 20) + 123;
    std::fs::write(&src, vec![7u8; size]).unwrap();
    for (name, lib) in [
        ("vault", Library::create_vault(&dir.path().join("V"), "pw").unwrap()),
        ("container", Library::create_container(&dir.path().join("C.pmvault"), "pw").unwrap()),
        ("plain", Library::create_plain(&dir.path().join("P")).unwrap()),
    ] {
        let conn = lib.open_connection().unwrap();
        let mut events = Vec::new();
        let res = media::import_files(
            &conn,
            &lib,
            &NoVideo,
            std::slice::from_ref(&src),
            &ImportOptions::default(),
            &mut |p| events.push(p),
        );
        assert_eq!(res.imported.len(), 1, "{name}: {:?}", res.failures);
        let expected = size as u64;
        assert_eq!(events.iter().map(|p| p.batch_total).max(), Some(expected), "{name}");
        assert!(
            events
                .iter()
                .any(|p| p.phase == ImportPhase::Storing && p.file_done > 0 && p.file_done < expected),
            "{name}: no intermediate byte progress"
        );
        let last = events.last().unwrap();
        assert_eq!((last.file_done, last.batch_done), (expected, expected), "{name}");
        assert_eq!((last.done, last.failed), (1, 0), "{name}");
    }
}

#[test]
fn cancelled_import_keeps_finished_files_and_forgets_the_rest() {
    for stop_at in [0, 3] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("V");
        let lib = Library::create_vault(&root, "pw").unwrap();
        let conn = lib.open_connection().unwrap();
        let files: Vec<_> = (0..6)
            .map(|n| {
                let p = dir.path().join(format!("clip{n}.mp4"));
                std::fs::write(&p, vec![n as u8; 200_000]).unwrap();
                p
            })
            .collect();
        let queued = media::enqueue_imports(&conn, &lib, &files, &ImportOptions::default()).unwrap();
        let cancel = std::sync::atomic::AtomicBool::new(false);
        // Stop deterministically when the worker reaches clip{stop_at}; the progress callback
        // runs on the worker thread before that file is claimed.
        let res = media::run_import_queue_cancellable(&conn, &lib, &NoVideo, &queued.ids, &cancel, &mut |p| {
            if p.current == stop_at + 1 {
                cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        });
        assert!(res.failures.is_empty(), "{:?}", res.failures);
        assert_eq!(res.imported.len(), stop_at, "stop_at {stop_at}");
        assert_eq!(res.cancelled, 6 - stop_at, "stop_at {stop_at}");
        // Nothing is left to resume or retry, and no partial or orphan blob remains.
        let queue: i64 = conn.query_row("SELECT COUNT(*) FROM import_queue", [], |r| r.get(0)).unwrap();
        assert_eq!(queue, 0);
        assert!(media::resume_imports(&conn, &lib).unwrap().is_empty());
        let mut expected_blobs = res.imported.len();
        for id in &res.imported {
            let item = media::get(&conn, id).unwrap().unwrap();
            assert_eq!(lib.read_all(&item.file_path).unwrap().len(), 200_000);
            if item.thumbnail_path.is_some() {
                expected_blobs += 1;
            }
        }
        assert_eq!(all_files(&root.join("blobs")).len(), expected_blobs, "stop_at {stop_at}");
    }
}

#[test]
fn store_stops_when_cancelled_and_leaves_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("big.mp4");
    std::fs::write(&src, vec![5u8; 3 << 20]).unwrap();
    let cancel = std::sync::atomic::AtomicBool::new(true);
    for (name, lib) in [
        ("vault", Library::create_vault(&dir.path().join("V"), "pw").unwrap()),
        ("container", Library::create_container(&dir.path().join("c.pmvault"), "pw").unwrap()),
        ("plain", Library::create_plain(&dir.path().join("P")).unwrap()),
    ] {
        let conn = lib.open_connection().unwrap();
        assert!(lib.store_media_cancellable(&conn, "m1", &src, MediaType::Video, &cancel).is_err(), "{name}");
        let r = lib.media_ref("m1", MediaType::Video, "mp4");
        assert!(lib.read_all(&r).is_err(), "{name}");
    }
    assert!(all_files(&dir.path().join("V/blobs")).is_empty());
}
