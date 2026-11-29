//! macOS menu bar. The app menu gets a "設定…" (⌘,) item next to the standard ones.

use muda::accelerator::{Accelerator, Code, Modifiers};
use muda::{Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use std::sync::mpsc::{channel, Receiver};

const SETTINGS_ID: &str = "settings";

pub struct AppMenu {
    _menu: Menu,
    rx: Receiver<String>,
}

impl AppMenu {
    /// Must run on the main thread after the event loop has started (eframe's creator callback).
    pub fn install(ctx: &egui::Context) -> Self {
        let menu = Menu::new();
        let app = Submenu::new("Private Media Vault", true);
        let settings = MenuItem::with_id(
            SETTINGS_ID,
            "設定…",
            true,
            Some(Accelerator::new(Some(Modifiers::META), Code::Comma)),
        );
        let sep = || PredefinedMenuItem::separator();
        let _ = app.append_items(&[
            &PredefinedMenuItem::about(None, None),
            &sep(),
            &settings,
            &sep(),
            &PredefinedMenuItem::services(None),
            &sep(),
            &PredefinedMenuItem::hide(None),
            &PredefinedMenuItem::hide_others(None),
            &PredefinedMenuItem::show_all(None),
            &sep(),
            &PredefinedMenuItem::quit(None),
        ]);
        let _ = menu.append(&app);
        menu.init_for_nsapp();

        // Menu clicks arrive outside egui's event loop: forward them and wake the UI.
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
            let _ = tx.send(e.id.0.clone());
            ctx.request_repaint();
        }));
        Self { _menu: menu, rx }
    }

    /// True once per click on "設定…".
    pub fn settings_requested(&self) -> bool {
        let mut hit = false;
        while let Ok(id) = self.rx.try_recv() {
            hit |= id == SETTINGS_ID;
        }
        hit
    }
}
