use std::time::{Duration, Instant};
use vault_core::{Library, VaultPaths};
use vault_player::{snapshot_jpeg, Player, Vlc};

/// usage: fps <video> [container-password]   (with a password the video is first stored in a
/// temporary encrypted container and played back through the decrypting stream)
fn main() {
    let src = std::env::args().nth(1).unwrap();
    let vlc = Vlc::load().unwrap();
    let p = match std::env::args().nth(2) {
        None => Player::open(&vlc, std::path::Path::new(&src), false).unwrap(),
        Some(pw) => {
            let dir = std::env::temp_dir().join(format!("pmv-fps-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let lib = Library::create_container(&dir.join("t.pmvault"), &pw).unwrap();
            let conn = lib.open_connection().unwrap();
            let t = Instant::now();
            let r = lib.store_media(&conn, "v", std::path::Path::new(&src), vault_core::MediaType::Video).unwrap();
            println!("stored in {:?}", t.elapsed());
            let _ = VaultPaths::default();
            Player::open_stream(&vlc, lib.open_reader(&r).unwrap(), false).unwrap()
        }
    };
    p.play();
    let start = Instant::now();
    let (mut n, mut max_gap, mut last, mut first) = (0u32, Duration::ZERO, Instant::now(), None);
    while start.elapsed() < Duration::from_secs(6) {
        if p.take_frame().is_some() {
            first.get_or_insert(start.elapsed());
            n += 1;
            max_gap = max_gap.max(last.elapsed());
            last = Instant::now();
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    println!("first frame after {:?}; frames={n} in 6s, max gap={max_gap:?}", first);
    p.set_paused(true);
    println!("snapshot jpeg bytes = {:?}", snapshot_jpeg(&p).map(|j| j.len()));
}
