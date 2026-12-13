//! libvlc (VLC 3.x) player, loaded at runtime with dlopen so the app has no link-time
//! dependency and can use either a bundled copy or an installed VLC.app.
//! Decoded frames are delivered to us via video callbacks (no VLC window): planar I420 for
//! on-screen playback (converted to RGB on the GPU) and RGBA for thumbnails.

mod ffi;
pub mod install;
mod player;

pub use ffi::Vlc;
pub use player::{
    crop_uv, frame_to_jpeg, output_size, plane_layout, snapshot_jpeg, uses_bt709, yuv_coefficients, Frame, Layout,
    PixelFormat, Plane, Player, Recycler, VideoOutput, VlcVideoBackend, LUMA_SCALE,
};
