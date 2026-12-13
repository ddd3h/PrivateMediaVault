//! Playback benchmark: plays a video for 6 seconds and reports frame rate, gaps and skipped frames.
//!
//! usage: fps <video> [password] [--rgba N | --i420]
//!
//! - `password` (optional): the video is first stored in a temporary encrypted container and
//!   played back through the decrypting stream.
//! - `--rgba N`: packed RGBA scaled to at most N pixels wide.
//! - `--i420` (default): planar YUV 4:2:0 at source resolution (at most 16384 px per side).
//!
//! Set `VAULT_VLC_VERBOSE=1` to print VLC's log (decoder, hardware decoding, chroma conversion).

use std::time::{Duration, Instant};
use vault_core::Library;
use vault_player::{snapshot_jpeg, Player, VideoOutput, Vlc};

const USAGE: &str = "usage: fps <video> [password] [--rgba N | --i420]";

fn main() {
    let mut positional = Vec::new();
    let mut output = VideoOutput::I420 { max_side: 16384 };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--i420" => output = VideoOutput::I420 { max_side: 16384 },
            "--rgba" => {
                let n = args.next().and_then(|v| v.parse::<u32>().ok());
                match n {
                    Some(max_width) => output = VideoOutput::Rgba { max_width },
                    None => {
                        eprintln!("{USAGE}");
                        std::process::exit(2);
                    }
                }
            }
            a if a.starts_with("--") => {
                eprintln!("unknown flag {a}\n{USAGE}");
                std::process::exit(2);
            }
            _ => positional.push(arg),
        }
    }
    let mut positional = positional.into_iter();
    let Some(src) = positional.next() else {
        eprintln!("{USAGE}");
        std::process::exit(2);
    };
    let password = positional.next();

    let vlc = Vlc::load().unwrap();
    let mut temp_dir = None;
    let p = match password {
        None => Player::open(&vlc, std::path::Path::new(&src), false, output).unwrap(),
        Some(pw) => {
            let dir = std::env::temp_dir().join(format!("pmv-fps-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let lib = Library::create_container(&dir.join("t.pmvault"), &pw).unwrap();
            let conn = lib.open_connection().unwrap();
            let t = Instant::now();
            let r = lib.store_media(&conn, "v", std::path::Path::new(&src), vault_core::MediaType::Video).unwrap();
            println!("stored in {:?}", t.elapsed());
            temp_dir = Some(dir);
            Player::open_stream(&vlc, lib.open_reader(&r).unwrap(), false, output).unwrap()
        }
    };

    let recycler = p.recycler();
    p.play();
    let start = Instant::now();
    let mut frames = 0u32;
    let mut max_gap = Duration::ZERO;
    let mut last_arrival = Instant::now();
    let mut first_frame: Option<Instant> = None;
    let mut last_seq = 0u64;
    let mut skipped = 0u64;
    let (mut width, mut height, mut format) = (0, 0, None);
    let mut visible = (0, 0);
    while start.elapsed() < Duration::from_secs(6) {
        if let Some(f) = p.take_frame() {
            let now = Instant::now();
            if first_frame.is_none() {
                first_frame = Some(now);
            } else {
                max_gap = max_gap.max(now - last_arrival);
            }
            last_arrival = now;
            frames += 1;
            if last_seq != 0 && f.seq > last_seq + 1 {
                skipped += f.seq - last_seq - 1;
            }
            last_seq = f.seq;
            width = f.width;
            height = f.height;
            visible = f.visible;
            format = Some(f.layout.format);
            recycler.recycle(f);
        }
        std::thread::sleep(Duration::from_millis(1));
    }

    let end = Instant::now();
    let secs = (end - start).as_secs_f64();
    let first_after = first_frame.map(|t| t.duration_since(start));
    let avg_fps = match first_frame {
        Some(t) => frames.saturating_sub(1) as f64 / (end - t).as_secs_f64(),
        None => 0.0,
    };
    println!(
        "output={width}x{height} visible={}x{} {format:?} first_frame={first_after:?} frames={frames} in {secs:.1}s avg_fps={avg_fps:.1} max_gap={max_gap:?} skipped={skipped}",
        visible.0, visible.1
    );
    p.set_paused(true);
    println!("snapshot jpeg bytes = {:?}", snapshot_jpeg(&p).map(|j| j.len()));

    drop(p);
    if let Some(dir) = temp_dir {
        let _ = std::fs::remove_dir_all(dir);
    }
}
