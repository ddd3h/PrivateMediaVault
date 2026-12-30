//! Passwords are typed in Latin characters: while a password field has keyboard focus, macOS
//! only allows ASCII-capable input sources, even if a Japanese input mode was active before.
//! Other text fields are not affected. Other platforms do nothing.

use egui::{Context, Id, Response};
use std::time::Duration;

fn focus_flag() -> Id {
    Id::new("password_field_focused")
}

/// Call with the response of every password field, on each frame that shows it.
pub fn track_password_field(r: &Response) {
    if r.has_focus() {
        r.ctx.data_mut(|d| d.insert_temp(focus_flag(), true));
    }
}

/// Whether a password field had focus in this frame. Clears the mark, so a field that is no
/// longer shown stops counting.
fn take_password_focus(ctx: &Context) -> bool {
    ctx.data_mut(|d| d.remove_temp::<bool>(focus_flag())).unwrap_or(false)
}

/// The change to make, if any. The limit belongs to this window's text input, so it does not
/// reach other apps and can only be changed while the window is focused.
fn change_needed(ascii_only: bool, field_focused: bool, window_focused: bool) -> Option<bool> {
    (window_focused && ascii_only != field_focused).then_some(field_focused)
}

#[derive(Default)]
pub struct InputSource {
    ascii_only: bool,
}

impl InputSource {
    /// Call once at the end of every frame.
    pub fn sync(&mut self, ctx: &Context) {
        self.sync_with(ctx, native::set_ascii_only);
    }

    fn sync_with(&mut self, ctx: &Context, set: impl FnOnce(bool) -> bool) {
        let field_focused = take_password_focus(ctx);
        let window_focused = ctx.input(|i| i.focused);
        if let Some(on) = change_needed(self.ascii_only, field_focused, window_focused) {
            if set(on) {
                self.ascii_only = on;
            } else {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
    }
}

#[cfg(target_os = "macos")]
mod native {
    extern "C" {
        fn pmv_input_source_set_ascii_only(on: bool) -> bool;
    }

    pub fn set_ascii_only(on: bool) -> bool {
        // SAFETY: called from the UI thread during a frame, as AppKit requires.
        unsafe { pmv_input_source_set_ascii_only(on) }
    }
}

#[cfg(not(target_os = "macos"))]
mod native {
    pub fn set_ascii_only(_on: bool) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{CentralPanel, RawInput, TextEdit};

    #[derive(Clone, Copy, PartialEq)]
    enum Focus {
        Password,
        Search,
    }

    /// Run one frame and return what was asked of the system, if anything.
    fn frame(ctx: &Context, src: &mut InputSource, window: bool, show_password: bool, focus: Focus, ok: bool) -> Option<bool> {
        let mut asked = None;
        let input = RawInput { focused: window, ..Default::default() };
        let _ = ctx.run(input, |ctx| {
            CentralPanel::default().show(ctx, |ui| {
                let (mut password, mut search) = (String::new(), String::new());
                if show_password {
                    let r = ui.add(TextEdit::singleline(&mut password).id_salt("password").password(true));
                    if focus == Focus::Password {
                        r.request_focus();
                    }
                    track_password_field(&r);
                }
                let r = ui.add(TextEdit::singleline(&mut search).id_salt("search"));
                if focus == Focus::Search {
                    r.request_focus();
                }
            });
            src.sync_with(ctx, |on| {
                asked = Some(on);
                ok
            });
        });
        asked
    }

    #[test]
    fn follows_password_field_focus() {
        let (ctx, mut src) = (Context::default(), InputSource::default());
        assert_eq!(frame(&ctx, &mut src, true, true, Focus::Search, true), None);
        assert_eq!(frame(&ctx, &mut src, true, true, Focus::Password, true), Some(true));
        // Only changes reach the system.
        assert_eq!(frame(&ctx, &mut src, true, true, Focus::Password, true), None);
        // The mark is set before the search field takes focus, so the change shows one frame later.
        frame(&ctx, &mut src, true, true, Focus::Search, true);
        frame(&ctx, &mut src, true, true, Focus::Search, true);
        assert!(!src.ascii_only);
    }

    #[test]
    fn lifts_the_limit_when_the_field_is_gone() {
        let (ctx, mut src) = (Context::default(), InputSource::default());
        assert_eq!(frame(&ctx, &mut src, true, true, Focus::Password, true), Some(true));
        assert_eq!(frame(&ctx, &mut src, true, false, Focus::Password, true), Some(false));
    }

    #[test]
    fn waits_for_window_focus() {
        let (ctx, mut src) = (Context::default(), InputSource::default());
        assert_eq!(frame(&ctx, &mut src, false, true, Focus::Password, true), None);
        assert_eq!(frame(&ctx, &mut src, true, true, Focus::Password, true), Some(true));
        assert_eq!(frame(&ctx, &mut src, false, false, Focus::Password, true), None);
        assert_eq!(frame(&ctx, &mut src, true, false, Focus::Password, true), Some(false));
    }

    #[test]
    fn retries_after_a_failed_change() {
        let (ctx, mut src) = (Context::default(), InputSource::default());
        assert_eq!(frame(&ctx, &mut src, true, true, Focus::Password, false), Some(true));
        assert_eq!(frame(&ctx, &mut src, true, true, Focus::Password, true), Some(true));
        assert_eq!(frame(&ctx, &mut src, true, true, Focus::Password, true), None);
    }
}
