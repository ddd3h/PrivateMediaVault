use crate::MediaType;
use std::path::Path;

pub const THUMB_WIDTH: u32 = 320;

#[derive(Debug, Clone, Default)]
pub struct Probe {
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub duration: Option<f64>,
}

/// Video metadata + frame grab. Implemented by libvlc in `vault-player`;
/// core stays free of native video dependencies. `Sync` because import analyses the
/// next files on a helper thread.
pub trait VideoBackend: Sync {
    fn probe(&self, path: &Path) -> Probe;
    /// JPEG bytes (width 320) of a representative frame.
    fn thumbnail(&self, src: &Path) -> Option<Vec<u8>>;
}

/// Backend that knows nothing about video; imports still succeed without thumbs.
pub struct NoVideo;
impl VideoBackend for NoVideo {
    fn probe(&self, _: &Path) -> Probe {
        Probe::default()
    }
    fn thumbnail(&self, _: &Path) -> Option<Vec<u8>> {
        None
    }
}

const VIDEO_EXT: &[&str] = &["mp4", "mov", "mkv", "avi", "webm", "m4v", "flv", "wmv"];
const IMAGE_EXT: &[&str] = &["jpg", "jpeg", "png", "gif", "webp", "heic", "bmp", "tiff", "tif"];

pub fn classify(path: &Path) -> Option<MediaType> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    if VIDEO_EXT.contains(&ext.as_str()) {
        Some(MediaType::Video)
    } else if IMAGE_EXT.contains(&ext.as_str()) {
        Some(MediaType::Image)
    } else {
        None
    }
}

pub fn mime_for(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref() {
        Some("mp4") | Some("m4v") => "video/mp4",
        Some("mov") => "video/quicktime",
        Some("mkv") => "video/x-matroska",
        Some("avi") => "video/x-msvideo",
        Some("webm") => "video/webm",
        Some("flv") => "video/x-flv",
        Some("wmv") => "video/x-ms-wmv",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("png") => "image/png",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("heic") => "image/heic",
        Some("bmp") => "image/bmp",
        Some("tiff") | Some("tif") => "image/tiff",
        _ => "application/octet-stream",
    }
}

pub fn probe_image(path: &Path) -> Probe {
    match image::image_dimensions(path) {
        Ok((w, h)) => Probe { width: Some(w as i64), height: Some(h as i64), duration: None },
        Err(_) => Probe::default(),
    }
}

/// JPEG bytes (width 320) for any image the `image` crate can decode.
pub fn image_thumbnail(src: &Path) -> Option<Vec<u8>> {
    let img = image::open(src).ok()?;
    let rgb = img.thumbnail(THUMB_WIDTH, u32::MAX).to_rgb8();
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 85).encode_image(&rgb).ok()?;
    Some(out)
}
