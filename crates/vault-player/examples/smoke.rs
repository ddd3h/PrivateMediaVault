use std::path::Path;
use vault_core::thumbnail::VideoBackend;
use vault_player::{Vlc, VlcVideoBackend};

fn main() {
    let src = std::env::args().nth(1).expect("video path");
    let dst = std::env::args().nth(2).expect("thumb path");
    let vlc = Vlc::load().expect("libvlc");
    let b = VlcVideoBackend { vlc };
    println!("{:?}", b.probe(Path::new(&src)));
    let t = b.thumbnail(Path::new(&src));
    println!("thumb bytes = {:?}", t.as_ref().map(|v| v.len()));
    if let Some(t) = t { std::fs::write(dst, t).unwrap(); }
}
