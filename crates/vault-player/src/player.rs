use crate::ffi::*;
use std::ffi::{c_char, c_int, c_uint, c_void, CString};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use vault_core::library::MediaRead;
use vault_core::thumbnail::{Probe, VideoBackend, THUMB_WIDTH};

const MAX_W: u32 = 1920;

#[derive(Clone)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub seq: u64,
}

#[derive(Default)]
struct State {
    back: Vec<u8>,
    /// Newest undisplayed frame, handed over without copying.
    ready: Option<Frame>,
    /// Last frame, only kept when `keep_copy` (headless thumbnailing).
    keep: Option<Frame>,
    keep_copy: bool,
    seq: u64,
    width: u32,
    height: u32,
}

type Wake = Arc<dyn Fn() + Send + Sync>;

struct Shared {
    state: Mutex<State>,
    wake: Mutex<Option<Wake>>,
}

unsafe extern "C" fn cb_setup(
    opaque: *mut Ptr,
    chroma: *mut c_char,
    w: *mut c_uint,
    h: *mut c_uint,
    pitches: *mut c_uint,
    lines: *mut c_uint,
) -> c_uint {
    let shared = &*(*opaque as *const Shared);
    let (mut ow, mut oh) = (*w, *h);
    if ow > MAX_W {
        oh = (oh as u64 * MAX_W as u64 / ow as u64) as u32;
        ow = MAX_W;
    }
    ow &= !1;
    oh &= !1;
    std::ptr::copy_nonoverlapping(b"RGBA".as_ptr() as *const c_char, chroma, 4);
    *w = ow;
    *h = oh;
    *pitches = ow * 4;
    *lines = oh;
    let mut st = shared.state.lock().unwrap();
    st.width = ow;
    st.height = oh;
    st.back = vec![0; (ow * oh * 4) as usize];
    1
}

unsafe extern "C" fn cb_cleanup(_: Ptr) {}

unsafe extern "C" fn cb_lock(opaque: Ptr, planes: *mut *mut c_void) -> Ptr {
    let shared = &*(opaque as *const Shared);
    let mut st = shared.state.lock().unwrap();
    *planes = st.back.as_mut_ptr() as *mut c_void;
    std::ptr::null_mut()
}

unsafe extern "C" fn cb_unlock(opaque: Ptr, _: Ptr, _: *const *mut c_void) {
    let shared = &*(opaque as *const Shared);
    let mut st = shared.state.lock().unwrap();
    st.seq += 1;
    let n = st.back.len();
    // Move the finished buffer out and give VLC a fresh one: no per-frame memcpy.
    let full = std::mem::replace(&mut st.back, vec![0u8; n]);
    if st.keep_copy {
        st.keep = Some(Frame { width: st.width, height: st.height, rgba: full.clone(), seq: st.seq });
    }
    st.ready = Some(Frame { width: st.width, height: st.height, rgba: full, seq: st.seq });
}

unsafe extern "C" fn cb_display(opaque: Ptr, _: Ptr) {
    let shared = &*(opaque as *const Shared);
    let wake = shared.wake.lock().unwrap().clone();
    if let Some(w) = wake {
        w();
    }
}

/// Streams decrypted media bytes to libvlc (no plaintext file is ever created).
struct ReaderCell(Mutex<Box<dyn MediaRead>>);

unsafe extern "C" fn io_open(opaque: Ptr, datap: *mut Ptr, sizep: *mut u64) -> c_int {
    let cell = &*(opaque as *const ReaderCell);
    let mut r = cell.0.lock().unwrap();
    if r.seek(SeekFrom::Start(0)).is_err() {
        return -1;
    }
    *datap = opaque;
    *sizep = r.len();
    0
}
unsafe extern "C" fn io_read(opaque: Ptr, buf: *mut u8, len: usize) -> isize {
    let cell = &*(opaque as *const ReaderCell);
    let out = std::slice::from_raw_parts_mut(buf, len);
    match cell.0.lock().unwrap().read(out) {
        Ok(n) => n as isize,
        Err(_) => -1,
    }
}
unsafe extern "C" fn io_seek(opaque: Ptr, offset: u64) -> c_int {
    let cell = &*(opaque as *const ReaderCell);
    match cell.0.lock().unwrap().seek(SeekFrom::Start(offset)) {
        Ok(_) => 0,
        Err(_) => -1,
    }
}
unsafe extern "C" fn io_close(_: Ptr) {}

pub struct Player {
    vlc: Arc<Vlc>,
    media: Ptr,
    mp: Ptr,
    shared: *const Shared,
    _reader: Option<Arc<ReaderCell>>,
}

unsafe impl Send for Player {}

impl Player {
    pub fn open(vlc: &Arc<Vlc>, path: &Path, with_audio: bool) -> Result<Player, String> {
        let c = CString::new(path.to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
        let media = unsafe { (vlc.fns.libvlc_media_new_path)(vlc.instance, c.as_ptr()) };
        Self::from_media(vlc, media, None, with_audio)
    }

    /// Play from a seekable stream (e.g. a decrypted blob inside the encrypted library).
    pub fn open_stream(vlc: &Arc<Vlc>, reader: Box<dyn MediaRead>, with_audio: bool) -> Result<Player, String> {
        let cell = Arc::new(ReaderCell(Mutex::new(reader)));
        let media = unsafe {
            (vlc.fns.libvlc_media_new_callbacks)(
                vlc.instance, io_open, io_read, io_seek, io_close, Arc::as_ptr(&cell) as Ptr,
            )
        };
        Self::from_media(vlc, media, Some(cell), with_audio)
    }

    fn from_media(vlc: &Arc<Vlc>, media: Ptr, reader: Option<Arc<ReaderCell>>, with_audio: bool) -> Result<Player, String> {
        unsafe {
            let f = &vlc.fns;
            if media.is_null() {
                return Err("media_new failed".into());
            }
            if !with_audio {
                let o = CString::new(":no-audio").unwrap();
                (f.libvlc_media_add_option)(media, o.as_ptr());
            }
            let mp = (f.libvlc_media_player_new_from_media)(media);
            if mp.is_null() {
                (f.libvlc_media_release)(media);
                return Err("player_new failed".into());
            }
            let shared = Arc::into_raw(Arc::new(Shared { state: Mutex::new(State::default()), wake: Mutex::new(None) }));
            (f.libvlc_video_set_callbacks)(mp, cb_lock, cb_unlock, cb_display, shared as Ptr);
            (f.libvlc_video_set_format_callbacks)(mp, cb_setup, cb_cleanup);
            Ok(Player { vlc: vlc.clone(), media, mp, shared, _reader: reader })
        }
    }

    pub fn play(&self) {
        unsafe { (self.vlc.fns.libvlc_media_player_play)(self.mp) };
    }
    pub fn set_paused(&self, paused: bool) {
        unsafe { (self.vlc.fns.libvlc_media_player_set_pause)(self.mp, paused as c_int) };
    }
    pub fn stop(&self) {
        unsafe { (self.vlc.fns.libvlc_media_player_stop)(self.mp) };
    }
    pub fn is_playing(&self) -> bool {
        unsafe { (self.vlc.fns.libvlc_media_player_is_playing)(self.mp) != 0 }
    }
    /// libvlc_Ended = 6
    pub fn has_ended(&self) -> bool {
        unsafe { (self.vlc.fns.libvlc_media_player_get_state)(self.mp) == 6 }
    }
    pub fn time_ms(&self) -> i64 {
        unsafe { (self.vlc.fns.libvlc_media_player_get_time)(self.mp) }
    }
    pub fn length_ms(&self) -> i64 {
        unsafe { (self.vlc.fns.libvlc_media_player_get_length)(self.mp) }
    }
    pub fn seek_ms(&self, ms: i64) {
        unsafe { (self.vlc.fns.libvlc_media_player_set_time)(self.mp, ms.max(0)) };
    }
    pub fn set_rate(&self, rate: f32) {
        unsafe { (self.vlc.fns.libvlc_media_player_set_rate)(self.mp, rate) };
    }
    pub fn set_volume(&self, percent: i32) {
        unsafe { (self.vlc.fns.libvlc_audio_set_volume)(self.mp, percent) };
    }
    pub fn set_mute(&self, mute: bool) {
        unsafe { (self.vlc.fns.libvlc_audio_set_mute)(self.mp, mute as c_int) };
    }

    /// Called from VLC's thread whenever a new frame is ready (use it to wake the UI).
    pub fn set_wake(&self, f: impl Fn() + Send + Sync + 'static) {
        *unsafe { &*self.shared }.wake.lock().unwrap() = Some(Arc::new(f));
    }
    /// Keep a copy of the latest frame for `current_frame` (costs one memcpy per frame).
    pub fn set_keep_copy(&self, keep: bool) {
        let mut st = unsafe { &*self.shared }.state.lock().unwrap();
        st.keep_copy = keep;
        st.keep = None; // forget any stale frame so the next one is guaranteed fresh
    }
    /// Takes the newest undisplayed frame (zero-copy hand-over).
    pub fn take_frame(&self) -> Option<Frame> {
        unsafe { &*self.shared }.state.lock().unwrap().ready.take()
    }
    pub fn current_frame(&self) -> Option<Frame> {
        unsafe { &*self.shared }.state.lock().unwrap().keep.clone()
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        unsafe {
            let f = &self.vlc.fns;
            (f.libvlc_media_player_stop)(self.mp);
            (f.libvlc_media_player_release)(self.mp);
            (f.libvlc_media_release)(self.media);
            drop(Arc::from_raw(self.shared));
        }
    }
}

pub fn frame_to_jpeg(frame: &Frame, max_width: Option<u32>) -> Option<Vec<u8>> {
    let img = image::RgbaImage::from_raw(frame.width, frame.height, frame.rgba.clone())?;
    let rgb = image::DynamicImage::ImageRgba8(img).to_rgb8();
    let rgb = match max_width {
        Some(w) if rgb.width() > w => {
            let h = (rgb.height() as u64 * w as u64 / rgb.width() as u64).max(1) as u32;
            image::imageops::resize(&rgb, w, h, image::imageops::FilterType::Triangle)
        }
        _ => rgb,
    };
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 85)
        .encode_image(&rgb)
        .ok()?;
    Some(out)
}

/// JPEG (width 320) of the frame currently on screen. Works while paused; nothing touches disk.
pub fn snapshot_jpeg(player: &Player) -> Option<Vec<u8>> {
    player.set_keep_copy(true);
    let was_playing = player.is_playing();
    if !was_playing {
        // Re-seeking to the same spot makes VLC display the frame once more.
        player.seek_ms(player.time_ms());
    }
    let mut got = wait_until(Duration::from_millis(1500), || player.current_frame().is_some());
    if !got && !was_playing {
        player.set_paused(false);
        got = wait_until(Duration::from_millis(1000), || player.current_frame().is_some());
        player.set_paused(true);
    }
    let frame = if got { player.current_frame() } else { None };
    player.set_keep_copy(false);
    frame_to_jpeg(&frame?, Some(THUMB_WIDTH))
}

pub struct VlcVideoBackend {
    pub vlc: Arc<Vlc>,
}

fn wait_until(timeout: Duration, mut cond: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if cond() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    cond()
}

impl VideoBackend for VlcVideoBackend {
    fn probe(&self, path: &Path) -> Probe {
        let Ok(c) = CString::new(path.to_string_lossy().as_bytes()) else { return Probe::default() };
        unsafe {
            let f = &self.vlc.fns;
            let media = (f.libvlc_media_new_path)(self.vlc.instance, c.as_ptr());
            if media.is_null() {
                return Probe::default();
            }
            (f.libvlc_media_parse_with_options)(media, 0, 5000);
            wait_until(Duration::from_secs(6), || (f.libvlc_media_is_parsed)(media) != 0);
            let dur = (f.libvlc_media_get_duration)(media);
            let mut probe = Probe { duration: (dur > 0).then(|| dur as f64 / 1000.0), ..Default::default() };
            let mut tracks: *mut *mut c_void = std::ptr::null_mut();
            let n = (f.libvlc_media_tracks_get)(media, &mut tracks);
            for i in 0..n as usize {
                let t = *tracks.add(i) as *const u8;
                // libvlc_media_track_t: 6x u32/i32 header, then union ptr; i_type at offset 12 (1 = video)
                let kind = *(t.add(12) as *const i32);
                if kind == 1 {
                    let video = *(t.add(24) as *const *const u32);
                    if !video.is_null() {
                        probe.height = Some(*video as i64);
                        probe.width = Some(*video.add(1) as i64);
                    }
                    break;
                }
            }
            if !tracks.is_null() {
                (f.libvlc_media_tracks_release)(tracks, n);
            }
            (f.libvlc_media_release)(media);
            probe
        }
    }

    fn thumbnail(&self, src: &Path) -> Option<Vec<u8>> {
        let player = Player::open(&self.vlc, src, false).ok()?;
        player.set_keep_copy(true);
        player.play();
        if !wait_until(Duration::from_secs(8), || player.current_frame().is_some()) {
            return None;
        }
        // Prefer ~5 s in (v0.1.0 behaviour), or the middle of short clips.
        let len = player.length_ms();
        let target = if len > 10_000 { 5_000 } else { (len / 2).max(0) };
        if target > 0 {
            let before = player.current_frame().map(|f| f.seq).unwrap_or(0);
            player.seek_ms(target);
            wait_until(Duration::from_secs(4), || {
                player.current_frame().map(|f| f.seq > before + 1).unwrap_or(false)
                    && (player.time_ms() - target).abs() < 2_000
            });
        }
        player.set_paused(true);
        frame_to_jpeg(&player.current_frame()?, Some(THUMB_WIDTH))
    }
}
