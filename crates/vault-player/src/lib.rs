//! libvlc (VLC 3.x) player, loaded at runtime with dlopen so the app has no link-time
//! dependency and can use either a bundled copy or an installed VLC.app.
//! Decoded frames are delivered to us as RGBA via video callbacks (no VLC window).

mod ffi;
mod player;

pub use ffi::Vlc;
pub use player::{frame_to_jpeg, snapshot_jpeg, Frame, Player, VlcVideoBackend};
