mod app;
mod busy;
mod dialogs;
mod home;
mod input_source;
mod lan;
mod menu;
mod player_view;
mod settings_ui;
mod theme;
mod thumbs;
mod unlock;
mod updater;
mod util;
mod video_gl;
mod vlc_setup;
mod viewer;

fn main() -> eframe::Result {
    let settings = vault_core::settings::Settings::load(vault_core::settings::default_settings_path());
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Private Media Vault")
        .with_inner_size([1280.0, 800.0])
        .with_min_inner_size([960.0, 600.0])
        .with_drag_and_drop(true);
    // In a .app bundle macOS takes the Dock icon from icon.icns at full resolution.
    // Setting an icon at runtime would replace it. eframe falls back to the egui logo when
    // no icon is given, so pass an empty icon, which eframe skips (see `ViewportBuilder::icon`).
    let in_bundle = cfg!(target_os = "macos")
        && std::env::current_exe().is_ok_and(|p| p.to_string_lossy().contains(".app/Contents/MacOS/"));
    if in_bundle {
        viewport = viewport.with_icon(egui::IconData::default());
    } else if let Some(icon) = theme::window_icon() {
        viewport = viewport.with_icon(icon);
    }
    if let Some(b) = settings.get("windowBounds").filter(|v| v.is_object()) {
        let f = |k: &str| b.get(k).and_then(|v| v.as_f64()).map(|v| v as f32);
        if let (Some(x), Some(y), Some(w), Some(h)) = (f("x"), f("y"), f("width"), f("height")) {
            viewport = viewport.with_position([x, y]).with_inner_size([w.max(960.0), h.max(600.0)]);
        }
    }
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    eframe::run_native(
        "Private Media Vault",
        options,
        Box::new(|cc| Ok(Box::new(app::App::new(cc, settings)))),
    )
}
