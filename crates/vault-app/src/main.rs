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
mod window_bounds;

fn main() -> eframe::Result {
    let settings = vault_core::settings::Settings::load(vault_core::settings::default_settings_path());
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Private Media Vault")
        .with_inner_size(window_bounds::DEFAULT_SIZE)
        .with_min_inner_size(window_bounds::MIN_SIZE)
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
    if let Some((position, size)) = window_bounds::restore(settings.get("windowBounds")) {
        viewport = viewport.with_position(position).with_inner_size(size);
    }
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    eframe::run_native(
        "Private Media Vault",
        options,
        Box::new(|cc| Ok(Box::new(app::App::new(cc, settings)))),
    )
}
