use std::path::Path;
use vault_core::{media, thumbnail::NoVideo, ImportOptions, Library};

fn noisy_png(path: &Path, w: u32, h: u32) {
    image::RgbImage::from_fn(w, h, |x, y| {
        image::Rgb([
            (x.wrapping_mul(7).wrapping_add(y)) as u8,
            (x ^ y) as u8,
            (x.wrapping_mul(y)) as u8,
        ])
    })
    .save(path)
    .unwrap();
}

fn check(lib: &Library, dir: &Path) {
    let png_path = dir.join("big.png");
    noisy_png(&png_path, 5000, 3000);

    let video_path = dir.join("clip.mp4");
    let video_bytes: Vec<u8> = (0..(3 << 20) + 123u32)
        .map(|i| (i.wrapping_mul(2654435761) >> 24) as u8)
        .collect();
    std::fs::write(&video_path, &video_bytes).unwrap();

    let conn = lib.open_connection().unwrap();
    let res = media::import_files(
        &conn,
        lib,
        &NoVideo,
        &[png_path.clone(), video_path.clone()],
        &ImportOptions::default(),
        &mut |_| {},
    );
    assert_eq!(res.imported.len(), 2, "{:?}", res.failed);

    for id in &res.imported {
        let item = media::get(&conn, id).unwrap().unwrap();
        let source = match item.original_filename.as_str() {
            "big.png" => &png_path,
            "clip.mp4" => &video_path,
            other => panic!("unexpected imported file: {other}"),
        };
        let stored = lib.read_all(&item.file_path).unwrap();
        let original = std::fs::read(source).unwrap();
        assert_eq!(stored.len(), original.len(), "length differs for {}", item.original_filename);
        assert!(stored == original, "bytes differ for {}", item.original_filename);

        if item.original_filename == "big.png" {
            assert_eq!(item.width, Some(5000));
            assert_eq!(item.height, Some(3000));
        }
    }
    vault_core::db::close_connection(conn).unwrap();
}

#[test]
fn plain_folder_import_is_lossless() {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::create_plain(&dir.path().join("lib")).unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    check(&lib, &src);
}

#[test]
fn container_import_is_lossless() {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::create_container(&dir.path().join("t.pmvault"), "pw").unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    check(&lib, &src);
}

#[test]
fn vault_import_is_lossless() {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::create_vault(&dir.path().join("vault"), "pw").unwrap();
    let src = dir.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    check(&lib, &src);
}
