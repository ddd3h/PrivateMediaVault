use crate::ffi::*;
use std::ffi::{c_char, c_int, c_uint, c_void, CString};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use vault_core::library::MediaRead;
use vault_core::thumbnail::{Probe, VideoBackend, THUMB_WIDTH};

/// How decoded pictures are handed to us.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoOutput {
    /// Packed RGBA, scaled down to at most `max_width` (thumbnails, fallback display path).
    Rgba { max_width: u32 },
    /// Planar YUV 4:2:0 at the source resolution, scaled down only when a side exceeds
    /// `max_side`. Converted to RGB on the GPU, so VLC does no colour conversion or scaling.
    I420 { max_side: u32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelFormat {
    Rgba,
    I420,
}

/// One plane inside a frame buffer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Plane {
    pub offset: usize,
    /// Bytes per row.
    pub pitch: u32,
    pub lines: u32,
}

/// Size and plane arrangement of the frames VLC writes for us.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub format: PixelFormat,
    pub width: u32,
    pub height: u32,
    pub planes: [Plane; 3],
    pub plane_count: usize,
    /// Total bytes of one frame buffer.
    pub size: usize,
}

/// Output size for a `src_w` x `src_h` source, aspect ratio kept, both sides even.
pub fn output_size(src_w: u32, src_h: u32, out: VideoOutput) -> (u32, u32) {
    let (w, h) = (src_w.max(2) as u64, src_h.max(2) as u64);
    let (w, h) = match out {
        VideoOutput::Rgba { max_width } if w > max_width as u64 => (max_width as u64, h * max_width as u64 / w),
        VideoOutput::I420 { max_side } if w.max(h) > max_side as u64 => {
            if w >= h {
                (max_side as u64, h * max_side as u64 / w)
            } else {
                (w * max_side as u64 / h, max_side as u64)
            }
        }
        _ => (w, h),
    };
    ((w as u32 & !1).max(2), (h as u32 & !1).max(2))
}

/// Plane arrangement of one `w` x `h` frame (`w` and `h` even), packed without row padding.
pub fn plane_layout(format: PixelFormat, w: u32, h: u32) -> Layout {
    let mut planes = [Plane::default(); 3];
    let (plane_count, size) = match format {
        PixelFormat::Rgba => {
            planes[0] = Plane { offset: 0, pitch: w * 4, lines: h };
            (1, (w * 4 * h) as usize)
        }
        PixelFormat::I420 => {
            let luma = (w * h) as usize;
            let chroma = ((w / 2) * (h / 2)) as usize;
            planes[0] = Plane { offset: 0, pitch: w, lines: h };
            planes[1] = Plane { offset: luma, pitch: w / 2, lines: h / 2 };
            planes[2] = Plane { offset: luma + chroma, pitch: w / 2, lines: h / 2 };
            (3, luma + 2 * chroma)
        }
    };
    Layout { format, width: w, height: h, planes, plane_count, size }
}

/// YUV to RGB coefficients for limited-range 8-bit video: `[Rv, Gu, Gv, Bu]` in
/// R = 1.164383 (Y - 16) + Rv (V - 128), G = ... - Gu (U - 128) - Gv (V - 128), B = ... + Bu (U - 128).
/// The GPU shader uses the same numbers, so snapshots match what is on screen.
pub fn yuv_coefficients(bt709: bool) -> [f32; 4] {
    if bt709 {
        [1.792741, 0.213249, 0.532909, 2.112402]
    } else {
        [1.596027, 0.391762, 0.812968, 2.017232]
    }
}

/// libvlc 3 does not report the colour matrix, so use the usual convention:
/// HD and larger is BT.709, SD is BT.601.
pub fn uses_bt709(width: u32, height: u32) -> bool {
    width >= 1280 || height >= 720
}

pub const LUMA_SCALE: f32 = 1.164383;

/// Texture-coordinate scale and clamp limits that show only the `visible` part of a padded
/// `width` x `height` I420 frame: `[scale_x, scale_y, max_x, max_y, chroma_max_x, chroma_max_y]`.
/// The maxima sit on the centre of the last visible texel, so linear filtering never blends in
/// padding (the chroma planes have half the texels, so their last visible texel differs).
pub fn crop_uv(width: u32, height: u32, visible: (u32, u32)) -> [f32; 6] {
    let (w, h) = (width as f32, height as f32);
    let (vw, vh) = (visible.0 as f32, visible.1 as f32);
    [
        vw / w,
        vh / h,
        (vw - 0.5) / w,
        (vh - 0.5) / h,
        (vw / 2.0 - 0.5) / (w / 2.0),
        (vh / 2.0 - 0.5) / (h / 2.0),
    ]
}

pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub layout: Layout,
    /// Part of the frame VLC filled, `(width, height)` in luma pixels. VLC asks for the coded
    /// size (e.g. 1920x1088 for 1080p); rows and columns beyond this are padding left at zero.
    pub visible: (u32, u32),
    pub data: Vec<u8>,
    pub seq: u64,
}

impl Frame {
    pub fn plane(&self, i: usize) -> &[u8] {
        let p = self.layout.planes[i];
        &self.data[p.offset..p.offset + (p.pitch * p.lines) as usize]
    }

    /// Full-resolution RGB copy (CPU). Used for snapshots and thumbnails only.
    pub fn to_rgb(&self) -> Option<image::RgbImage> {
        let (w, h) = (self.width, self.height);
        match self.layout.format {
            PixelFormat::Rgba => {
                let img = image::RgbaImage::from_raw(w, h, self.data.clone())?;
                Some(image::DynamicImage::ImageRgba8(img).to_rgb8())
            }
            PixelFormat::I420 => {
                let [rv, gu, gv, bu] = yuv_coefficients(uses_bt709(w, h));
                let (yp, up, vp) = (self.plane(0), self.plane(1), self.plane(2));
                let (ys, cs) = (self.layout.planes[0].pitch as usize, self.layout.planes[1].pitch as usize);
                let (vw, vh) = self.visible;
                let mut out = image::RgbImage::new(vw, vh);
                for (y, row) in out.rows_mut().enumerate() {
                    for (x, px) in row.enumerate() {
                        let l = LUMA_SCALE * (yp[y * ys + x] as f32 - 16.0);
                        let ci = (y / 2) * cs + x / 2;
                        let (u, v) = (up[ci] as f32 - 128.0, vp[ci] as f32 - 128.0);
                        let q = |c: f32| c.round().clamp(0.0, 255.0) as u8;
                        *px = image::Rgb([q(l + rv * v), q(l - gu * u - gv * v), q(l + bu * u)]);
                    }
                }
                Some(out)
            }
        }
    }
}

impl Clone for Frame {
    fn clone(&self) -> Self {
        Frame {
            width: self.width,
            height: self.height,
            layout: self.layout,
            visible: self.visible,
            data: self.data.clone(),
            seq: self.seq,
        }
    }
}

/// Frame buffers that finished their trip (VLC -> UI -> GPU) and can be written again.
/// Reusing them avoids allocating and zeroing a whole frame (12-33 MB at 4K) per picture.
#[derive(Default)]
struct Pool {
    /// (buffer size, free buffers); size changes drop all buffers of the old size.
    inner: Mutex<(usize, Vec<Vec<u8>>)>,
}

const POOL_MAX: usize = 4;

impl Pool {
    fn reset(&self, size: usize) {
        *self.inner.lock().unwrap() = (size, Vec::new());
    }
    fn take(&self) -> Vec<u8> {
        let mut g = self.inner.lock().unwrap();
        let size = g.0;
        g.1.pop().unwrap_or_else(|| vec![0u8; size])
    }
    fn put(&self, buf: Vec<u8>) {
        let mut g = self.inner.lock().unwrap();
        if buf.len() == g.0 && g.1.len() < POOL_MAX {
            g.1.push(buf);
        }
    }
}

/// Hands displayed frames back to their player for reuse. Cheap to clone.
/// `Recycler::default()` is detached: it drops every frame it gets (used by tests).
#[derive(Clone, Default)]
pub struct Recycler(Arc<Pool>);

impl Recycler {
    pub fn recycle(&self, frame: Frame) {
        self.0.put(frame.data);
    }
}

#[derive(Default)]
struct State {
    layout: Option<Layout>,
    /// Buffer VLC is writing into (between lock and unlock).
    back: Option<Vec<u8>>,
    /// Finished frame waiting for its display time.
    pending: Option<Frame>,
    /// Newest displayed frame not yet taken by the UI, handed over without copying.
    ready: Option<Frame>,
    /// Last frame, only kept when `keep_copy` (headless thumbnailing).
    keep: Option<Frame>,
    keep_copy: bool,
    seq: u64,
}

type Wake = Arc<dyn Fn() + Send + Sync>;

struct Shared {
    output: VideoOutput,
    state: Mutex<State>,
    pool: Arc<Pool>,
    wake: Mutex<Option<Wake>>,
}

impl Shared {
    fn new(output: VideoOutput) -> Self {
        Shared { output, state: Mutex::new(State::default()), pool: Arc::default(), wake: Mutex::new(None) }
    }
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
    let (ow, oh) = output_size(*w, *h, shared.output);
    let (format, fourcc) = match shared.output {
        VideoOutput::Rgba { .. } => (PixelFormat::Rgba, b"RGBA"),
        VideoOutput::I420 { .. } => (PixelFormat::I420, b"I420"),
    };
    let layout = plane_layout(format, ow, oh);
    std::ptr::copy_nonoverlapping(fourcc.as_ptr() as *const c_char, chroma, 4);
    *w = ow;
    *h = oh;
    for (i, p) in layout.planes[..layout.plane_count].iter().enumerate() {
        *pitches.add(i) = p.pitch;
        *lines.add(i) = p.lines;
    }
    shared.pool.reset(layout.size);
    let mut st = shared.state.lock().unwrap();
    st.layout = Some(layout);
    st.back = None;
    st.pending = None;
    st.ready = None;
    st.keep = None;
    1
}

unsafe extern "C" fn cb_cleanup(_: Ptr) {}

unsafe extern "C" fn cb_lock(opaque: Ptr, planes: *mut *mut c_void) -> Ptr {
    let shared = &*(opaque as *const Shared);
    let mut st = shared.state.lock().unwrap();
    let layout = st.layout.expect("format set up before lock");
    let buf = st.back.get_or_insert_with(|| shared.pool.take());
    for (i, p) in layout.planes[..layout.plane_count].iter().enumerate() {
        *planes.add(i) = buf.as_mut_ptr().add(p.offset) as *mut c_void;
    }
    std::ptr::null_mut()
}

unsafe extern "C" fn cb_unlock(opaque: Ptr, _: Ptr, _: *const *mut c_void) {
    let shared = &*(opaque as *const Shared);
    let mut st = shared.state.lock().unwrap();
    let (Some(layout), Some(data)) = (st.layout, st.back.take()) else { return };
    st.seq += 1;
    // The finished buffer moves on without a memcpy; it is shown at display time.
    let frame = Frame {
        width: layout.width,
        height: layout.height,
        layout,
        visible: (layout.width, layout.height),
        data,
        seq: st.seq,
    };
    if st.keep_copy {
        st.keep = Some(frame.clone());
    }
    if let Some(old) = st.pending.replace(frame) {
        shared.pool.put(old.data);
    }
}

unsafe extern "C" fn cb_display(opaque: Ptr, _: Ptr) {
    let shared = &*(opaque as *const Shared);
    {
        let mut st = shared.state.lock().unwrap();
        if let Some(frame) = st.pending.take() {
            if let Some(old) = st.ready.replace(frame) {
                shared.pool.put(old.data); // the UI skipped this one
            }
        }
    }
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
    pub fn open(vlc: &Arc<Vlc>, path: &Path, with_audio: bool, output: VideoOutput) -> Result<Player, String> {
        let c = CString::new(path.to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
        let media = unsafe { (vlc.fns.libvlc_media_new_path)(vlc.instance, c.as_ptr()) };
        Self::from_media(vlc, media, None, with_audio, output)
    }

    /// Play from a seekable stream (e.g. a decrypted blob inside the encrypted library).
    pub fn open_stream(
        vlc: &Arc<Vlc>,
        reader: Box<dyn MediaRead>,
        with_audio: bool,
        output: VideoOutput,
    ) -> Result<Player, String> {
        let cell = Arc::new(ReaderCell(Mutex::new(reader)));
        let media = unsafe {
            (vlc.fns.libvlc_media_new_callbacks)(
                vlc.instance, io_open, io_read, io_seek, io_close, Arc::as_ptr(&cell) as Ptr,
            )
        };
        Self::from_media(vlc, media, Some(cell), with_audio, output)
    }

    fn from_media(
        vlc: &Arc<Vlc>,
        media: Ptr,
        reader: Option<Arc<ReaderCell>>,
        with_audio: bool,
        output: VideoOutput,
    ) -> Result<Player, String> {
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
            let shared = Arc::into_raw(Arc::new(Shared::new(output)));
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
    /// Where to send frames from `take_frame` once they are no longer needed.
    pub fn recycler(&self) -> Recycler {
        Recycler(unsafe { &*self.shared }.pool.clone())
    }
    /// Takes the newest displayed frame not taken yet (zero-copy hand-over).
    pub fn take_frame(&self) -> Option<Frame> {
        let mut frame = unsafe { &*self.shared }.state.lock().unwrap().ready.take()?;
        self.apply_visible(&mut frame);
        Some(frame)
    }
    pub fn current_frame(&self) -> Option<Frame> {
        let mut frame = unsafe { &*self.shared }.state.lock().unwrap().keep.clone()?;
        self.apply_visible(&mut frame);
        Some(frame)
    }
    /// Visible size of the video as VLC reports it, once the video output exists.
    pub fn visible_size(&self) -> Option<(u32, u32)> {
        let (mut w, mut h): (c_uint, c_uint) = (0, 0);
        let rc = unsafe { (self.vlc.fns.libvlc_video_get_size)(self.mp, 0, &mut w, &mut h) };
        (rc == 0 && w > 0 && h > 0).then_some((w, h))
    }
    /// I420 frames only: record the area VLC really filled. Anything implausible keeps the full frame.
    fn apply_visible(&self, frame: &mut Frame) {
        if frame.layout.format != PixelFormat::I420 {
            return;
        }
        if let Some((w, h)) = self.visible_size() {
            if w <= frame.width && h <= frame.height {
                frame.visible = (w, h);
            }
        }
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
    let rgb = frame.to_rgb()?;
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
        // Twice the stored width is enough for a sharp 320 px JPEG and keeps import fast.
        let output = VideoOutput::Rgba { max_width: THUMB_WIDTH * 2 };
        let player = Player::open(&self.vlc, src, false, output).ok()?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_size_keeps_4k_and_8k_for_i420() {
        let out = VideoOutput::I420 { max_side: 16384 };
        assert_eq!(output_size(3840, 2160, out), (3840, 2160));
        assert_eq!(output_size(7680, 4320, out), (7680, 4320));
        assert_eq!(output_size(1080, 1920, out), (1080, 1920));
    }

    #[test]
    fn output_size_limits_longer_side() {
        let small = VideoOutput::I420 { max_side: 4096 };
        assert_eq!(output_size(7680, 4320, small), (4096, 2304));
        assert_eq!(output_size(2160, 7680, small), (1152, 4096));
        let big = VideoOutput::I420 { max_side: 16384 };
        assert_eq!(output_size(1921, 1081, big), (1920, 1080));
    }

    #[test]
    fn output_size_rgba_limits_width_only() {
        let out = VideoOutput::Rgba { max_width: 640 };
        assert_eq!(output_size(3840, 2160, out), (640, 360));
        assert_eq!(output_size(1080, 1920, out), (640, 1136));
        assert_eq!(output_size(320, 240, out), (320, 240));
    }

    #[test]
    fn plane_layout_i420() {
        let l = plane_layout(PixelFormat::I420, 8, 4);
        assert_eq!(l.plane_count, 3);
        assert_eq!(l.planes[0], Plane { offset: 0, pitch: 8, lines: 4 });
        assert_eq!(l.planes[1], Plane { offset: 32, pitch: 4, lines: 2 });
        assert_eq!(l.planes[2], Plane { offset: 40, pitch: 4, lines: 2 });
        assert_eq!(l.size, 48);

        let r = plane_layout(PixelFormat::Rgba, 8, 4);
        assert_eq!(r.plane_count, 1);
        assert_eq!(r.planes[0], Plane { offset: 0, pitch: 32, lines: 4 });
        assert_eq!(r.size, 128);
    }

    fn solid(w: u32, h: u32, y: u8, u: u8, v: u8) -> Frame {
        let layout = plane_layout(PixelFormat::I420, w, h);
        let mut data = vec![0u8; layout.size];
        for (i, val) in [y, u, v].into_iter().enumerate() {
            let p = layout.planes[i];
            data[p.offset..p.offset + (p.pitch * p.lines) as usize].fill(val);
        }
        Frame { width: w, height: h, layout, visible: (w, h), data, seq: 1 }
    }

    fn close(a: [u8; 3], b: [u8; 3]) -> bool {
        (0..3).all(|i| (a[i] as i32 - b[i] as i32).abs() <= 2)
    }

    fn assert_pixel(img: &image::RgbImage, x: u32, y: u32, expected: [u8; 3]) {
        let p = img.get_pixel(x, y).0;
        assert!(close(p, expected), "pixel ({x},{y}): got {p:?}, expected {expected:?}");
    }

    #[test]
    fn i420_to_rgb_colors() {
        let cases: [(u8, u8, u8, [u8; 3]); 4] = [
            (235, 128, 128, [255, 255, 255]),
            (16, 128, 128, [0, 0, 0]),
            (63, 102, 240, [255, 0, 0]),
            (32, 240, 118, [0, 0, 255]),
        ];
        for (y, u, v, expected) in cases {
            let img = solid(1280, 720, y, u, v).to_rgb().unwrap();
            assert_pixel(&img, 0, 0, expected);
            assert_pixel(&img, 1279, 719, expected);
        }
        // SD source uses BT.601.
        let img = solid(640, 480, 81, 90, 240).to_rgb().unwrap();
        assert_pixel(&img, 0, 0, [255, 0, 0]);
        assert_pixel(&img, 639, 479, [255, 0, 0]);
    }

    #[test]
    fn to_rgb_crops_to_visible() {
        let mut f = solid(1280, 720, 235, 128, 128);
        f.visible = (1272, 700);
        let img = f.to_rgb().unwrap();
        assert_eq!(img.dimensions(), (1272, 700));
    }

    #[test]
    fn crop_uv_full_frame_is_identity_scale() {
        let c = crop_uv(1920, 1080, (1920, 1080));
        assert_eq!(c[0], 1.0);
        assert_eq!(c[1], 1.0);
    }

    #[test]
    fn crop_uv_excludes_padding_rows() {
        let c = crop_uv(1920, 1088, (1920, 1080));
        assert!((c[1] - 1080.0 / 1088.0).abs() < 1e-6);
        assert!((c[3] - 1079.5 / 1088.0).abs() < 1e-6);
        assert!((c[5] - 539.5 / 544.0).abs() < 1e-6);
        assert_eq!(c[0], 1.0);
    }

    #[test]
    fn callbacks_publish_at_display_and_recycle() {
        let shared = Arc::new(Shared::new(VideoOutput::I420 { max_side: 16384 }));
        let mut opaque: Ptr = Arc::as_ptr(&shared) as Ptr;
        let mut chroma = [0 as c_char; 5];
        let (mut w, mut h) = (64 as c_uint, 32 as c_uint);
        let mut pitches = [0 as c_uint; 5];
        let mut lines = [0 as c_uint; 5];
        unsafe {
            assert_eq!(cb_setup(&mut opaque, chroma.as_mut_ptr(), &mut w, &mut h, pitches.as_mut_ptr(), lines.as_mut_ptr()), 1);
        }
        let fourcc: Vec<u8> = chroma[..4].iter().map(|&c| c as u8).collect();
        assert_eq!(&fourcc, b"I420");
        assert_eq!((w, h), (64, 32));
        assert_eq!(&pitches[..3], &[64, 32, 32]);
        assert_eq!(&lines[..3], &[32, 16, 16]);

        let take = |s: &Shared| s.state.lock().unwrap().ready.take();
        let mut planes = [std::ptr::null_mut::<c_void>(); 5];
        unsafe {
            cb_lock(opaque, planes.as_mut_ptr());
            assert!(!planes[0].is_null() && !planes[1].is_null() && !planes[2].is_null());
            *(planes[0] as *mut u8) = 7;
            cb_unlock(opaque, std::ptr::null_mut(), planes.as_ptr());
        }
        assert!(take(&shared).is_none(), "frame must not be visible before display");
        unsafe { cb_display(opaque, std::ptr::null_mut()) };
        let frame = take(&shared).expect("frame after display");
        assert_eq!((frame.width, frame.height, frame.seq), (64, 32, 1));
        assert_eq!(frame.visible, (64, 32));
        assert_eq!(frame.data[0], 7);
        let ptr = frame.data.as_ptr();

        // Recycled buffer is reused by the next lock (no new allocation).
        Recycler(shared.pool.clone()).recycle(frame);
        unsafe { cb_lock(opaque, planes.as_mut_ptr()) };
        assert_eq!(planes[0] as *const u8, ptr);
        unsafe { cb_unlock(opaque, std::ptr::null_mut(), planes.as_ptr()) };

        // A displayed frame the UI never took goes back to the pool when the next one is displayed.
        unsafe { cb_display(opaque, std::ptr::null_mut()) };
        unsafe {
            cb_lock(opaque, planes.as_mut_ptr());
            cb_unlock(opaque, std::ptr::null_mut(), planes.as_ptr());
            cb_display(opaque, std::ptr::null_mut());
        }
        assert_eq!(shared.pool.inner.lock().unwrap().1.len(), 1);
        assert_eq!(take(&shared).unwrap().seq, 3);
    }
}
