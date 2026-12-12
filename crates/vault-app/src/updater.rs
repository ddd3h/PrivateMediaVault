//! Sparkle owns the scheduler, signature verification and atomic .app replacement.
//! The app also asks Sparkle for one background check at launch, in addition to its
//! hourly schedule. Keep its controller on the UI thread for the lifetime of the application.

#[cfg(target_os = "macos")]
mod native {
    use std::ffi::{c_char, c_void, CStr};
    use std::ptr::NonNull;

    extern "C" {
        fn pmv_updater_create(error: *mut c_char, capacity: usize) -> *mut c_void;
        fn pmv_updater_release(updater: *mut c_void);
        fn pmv_updater_can_check(updater: *mut c_void) -> bool;
        fn pmv_updater_check(updater: *mut c_void);
        fn pmv_updater_check_at_launch(updater: *mut c_void);
        fn pmv_updater_automatic(updater: *mut c_void) -> bool;
        fn pmv_updater_set_automatic(updater: *mut c_void, enabled: bool);
        fn pmv_updater_set_busy(updater: *mut c_void, busy: bool);
    }

    pub struct Updater(NonNull<c_void>);

    impl Updater {
        /// Called by eframe's creation callback, after AppKit has started.
        /// Standalone development binaries do not enable updates.
        pub fn new() -> Result<Option<Self>, String> {
            let mut error = [0 as c_char; 1024];
            // SAFETY: all bridge calls run on the UI thread. The bridge returns a
            // retained controller; NonNull also prevents moving it to a worker.
            let ptr = unsafe { pmv_updater_create(error.as_mut_ptr(), error.len()) };
            if let Some(ptr) = NonNull::new(ptr) {
                Ok(Some(Self(ptr)))
            } else if error[0] == 0 {
                Ok(None)
            } else {
                Err(unsafe { CStr::from_ptr(error.as_ptr()) }
                    .to_string_lossy()
                    .into_owned())
            }
        }

        pub fn can_check(&self) -> bool {
            unsafe { pmv_updater_can_check(self.0.as_ptr()) }
        }

        pub fn check(&self) {
            if self.can_check() {
                unsafe { pmv_updater_check(self.0.as_ptr()) }
            }
        }

        /// Check once right after launch, in addition to Sparkle's hourly schedule.
        /// This respects the user's automatic-update setting.
        pub fn check_at_launch(&self) {
            unsafe { pmv_updater_check_at_launch(self.0.as_ptr()) }
        }

        pub fn automatic(&self) -> bool {
            unsafe { pmv_updater_automatic(self.0.as_ptr()) }
        }

        pub fn set_automatic(&self, enabled: bool) {
            unsafe { pmv_updater_set_automatic(self.0.as_ptr(), enabled) }
        }

        pub fn set_busy(&self, busy: bool) {
            unsafe { pmv_updater_set_busy(self.0.as_ptr(), busy) }
        }
    }

    impl Drop for Updater {
        fn drop(&mut self) {
            unsafe { pmv_updater_release(self.0.as_ptr()) }
        }
    }
}

#[cfg(target_os = "macos")]
pub use native::Updater;

// Distribution currently targets macOS. Other platforms never contact the feed.
#[cfg(not(target_os = "macos"))]
pub struct Updater;

#[cfg(not(target_os = "macos"))]
impl Updater {
    pub fn new() -> Result<Option<Self>, String> {
        Ok(None)
    }
    pub fn can_check(&self) -> bool {
        false
    }
    pub fn check(&self) {}
    pub fn check_at_launch(&self) {}
    pub fn automatic(&self) -> bool {
        false
    }
    pub fn set_automatic(&self, _enabled: bool) {}
    pub fn set_busy(&self, _busy: bool) {}
}
