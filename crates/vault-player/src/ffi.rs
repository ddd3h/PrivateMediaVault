use libloading::Library;
use std::ffi::{c_char, c_int, c_uint, c_void, CString};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub type Ptr = *mut c_void;

pub type LockCb = unsafe extern "C" fn(Ptr, *mut *mut c_void) -> Ptr;
pub type UnlockCb = unsafe extern "C" fn(Ptr, Ptr, *const *mut c_void);
pub type DisplayCb = unsafe extern "C" fn(Ptr, Ptr);
pub type SetupCb =
    unsafe extern "C" fn(*mut Ptr, *mut c_char, *mut c_uint, *mut c_uint, *mut c_uint, *mut c_uint) -> c_uint;
pub type CleanupCb = unsafe extern "C" fn(Ptr);
pub type OpenCb = unsafe extern "C" fn(Ptr, *mut Ptr, *mut u64) -> c_int;
pub type ReadCb = unsafe extern "C" fn(Ptr, *mut u8, usize) -> isize;
pub type SeekCb = unsafe extern "C" fn(Ptr, u64) -> c_int;
pub type CloseCb = unsafe extern "C" fn(Ptr);

macro_rules! vlc_fns {
    ($($name:ident : fn($($arg:ty),*) $(-> $ret:ty)?),* $(,)?) => {
        #[allow(non_snake_case)]
        pub struct Fns { $(pub $name: unsafe extern "C" fn($($arg),*) $(-> $ret)?),* }
        impl Fns {
            fn load(lib: &Library) -> Result<Self, libloading::Error> {
                unsafe { Ok(Self { $($name: *lib.get(concat!(stringify!($name), "\0").as_bytes())?),* }) }
            }
        }
    };
}

vlc_fns! {
    libvlc_new: fn(c_int, *const *const c_char) -> Ptr,
    libvlc_release: fn(Ptr),
    libvlc_media_new_path: fn(Ptr, *const c_char) -> Ptr,
    libvlc_media_new_callbacks: fn(Ptr, OpenCb, ReadCb, SeekCb, CloseCb, Ptr) -> Ptr,
    libvlc_media_release: fn(Ptr),
    libvlc_media_add_option: fn(Ptr, *const c_char),
    libvlc_media_parse_with_options: fn(Ptr, c_int, c_int) -> c_int,
    libvlc_media_is_parsed: fn(Ptr) -> c_int,
    libvlc_media_get_duration: fn(Ptr) -> i64,
    libvlc_media_tracks_get: fn(Ptr, *mut *mut *mut c_void) -> c_uint,
    libvlc_media_tracks_release: fn(*mut *mut c_void, c_uint),
    libvlc_media_player_new_from_media: fn(Ptr) -> Ptr,
    libvlc_media_player_release: fn(Ptr),
    libvlc_media_player_play: fn(Ptr) -> c_int,
    libvlc_media_player_set_pause: fn(Ptr, c_int),
    libvlc_media_player_stop: fn(Ptr),
    libvlc_media_player_is_playing: fn(Ptr) -> c_int,
    libvlc_media_player_get_time: fn(Ptr) -> i64,
    libvlc_media_player_set_time: fn(Ptr, i64),
    libvlc_media_player_get_length: fn(Ptr) -> i64,
    libvlc_media_player_set_rate: fn(Ptr, f32) -> c_int,
    libvlc_media_player_get_state: fn(Ptr) -> c_int,
    libvlc_audio_set_volume: fn(Ptr, c_int) -> c_int,
    libvlc_audio_set_mute: fn(Ptr, c_int),
    libvlc_video_get_size: fn(Ptr, c_uint, *mut c_uint, *mut c_uint) -> c_int,
    libvlc_video_set_callbacks: fn(Ptr, LockCb, UnlockCb, DisplayCb, Ptr),
    libvlc_video_set_format_callbacks: fn(Ptr, SetupCb, CleanupCb),
}

pub struct Vlc {
    _core: Option<Library>,
    _lib: Library,
    /// The libvlc.dylib that was loaded.
    pub path: PathBuf,
    pub fns: Fns,
    pub instance: Ptr,
}

unsafe impl Send for Vlc {}
unsafe impl Sync for Vlc {}

fn candidates() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(p) = std::env::var_os("VAULT_LIBVLC") {
        v.push(PathBuf::from(p));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            // .app/Contents/MacOS/<exe> -> ../Frameworks/libvlc.dylib
            v.push(dir.join("../Frameworks/libvlc.dylib"));
        }
    }
    if let Some(p) = crate::install::installed_lib() {
        v.push(p);
    }
    v.push("/Applications/VLC.app/Contents/MacOS/lib/libvlc.dylib".into());
    v
}

impl Vlc {
    pub fn load() -> Result<Arc<Vlc>, String> {
        for lib_path in candidates() {
            if !lib_path.exists() {
                continue;
            }
            let plugins = lib_path.parent().map(|d| d.join("../plugins")).filter(|p| p.exists());
            if let Some(p) = plugins {
                if let Ok(p) = p.canonicalize() {
                    std::env::set_var("VLC_PLUGIN_PATH", p);
                }
            }
            return Self::open(&lib_path).map(Arc::new);
        }
        Err("libVLC が見つかりません".into())
    }

    fn open(path: &Path) -> Result<Vlc, String> {
        unsafe {
            // libvlc depends on @rpath/libvlccore; pre-load it from the same directory
            // so dyld resolves the dependency without an rpath on our binary.
            let core = path
                .parent()
                .map(|d| d.join("libvlccore.dylib"))
                .filter(|p| p.exists())
                .and_then(|p| Library::new(p).ok());
            let lib = Library::new(path).map_err(|e| e.to_string())?;
            let fns = Fns::load(&lib).map_err(|e| e.to_string())?;
            // VAULT_VLC_VERBOSE=1 prints VLC's log (decoder, hardware decoding, chroma conversion) for diagnosis.
            let log_level = if std::env::var("VAULT_VLC_VERBOSE").as_deref() == Ok("1") { "-vv" } else { "--quiet" };
            let args: Vec<CString> = [
                log_level,
                "--no-stats",
                "--no-osd",
                "--no-video-title-show",
                "--no-plugins-cache",
                "--no-snapshot-preview",
                "--no-media-library",
            ]
            .iter()
            .map(|s| CString::new(*s).unwrap())
            .collect();
            let ptrs: Vec<*const c_char> = args.iter().map(|a| a.as_ptr()).collect();
            let instance = (fns.libvlc_new)(ptrs.len() as c_int, ptrs.as_ptr());
            if instance.is_null() {
                return Err("libvlc_new failed".into());
            }
            Ok(Vlc { _core: core, _lib: lib, path: path.to_path_buf(), fns, instance })
        }
    }
}

impl Vlc {
    /// Where the loaded libVLC comes from, for the settings screen.
    pub fn source_label(&self) -> String {
        let downloaded = crate::install::base_dir().is_some_and(|b| self.path.starts_with(b));
        if downloaded {
            format!("ダウンロード版 libVLC {}", crate::install::RELEASE.version)
        } else if self.path.to_string_lossy().contains("/VLC.app/") {
            "VLC.app".into()
        } else if self.path.to_string_lossy().contains("/Frameworks/") {
            "アプリ同梱".into()
        } else {
            self.path.display().to_string()
        }
    }
}

impl Drop for Vlc {
    fn drop(&mut self) {
        unsafe { (self.fns.libvlc_release)(self.instance) }
    }
}
