use crate::theme;
use egui::{Color32, Context, RichText, Sense, Ui, Vec2};
use vault_core::Library;

struct QrMatrix {
    width: usize,
    modules: Vec<bool>,
}

impl QrMatrix {
    fn new(text: &str) -> Option<Self> {
        let code = qrcode::QrCode::with_error_correction_level(text.as_bytes(), qrcode::EcLevel::M).ok()?;
        let width = code.width();
        let modules = code.to_colors().into_iter().map(|c| c == qrcode::Color::Dark).collect();
        Some(Self { width, modules })
    }
}

/// Owns the local-network HTTPS server while the library is unlocked.
#[derive(Default)]
pub struct LanShare {
    server: Option<vault_web::WebServer>,
    qr: Option<QrMatrix>,
    /// Whether the on-demand QR/URL popup is currently shown.
    pub open: bool,
    pub error: Option<String>,
}

impl LanShare {
    /// Start sharing the unlocked library. Plain (unencrypted) folder libraries have no
    /// password, so they are never published.
    pub fn start(&mut self, lib: &Library) {
        self.stop();
        self.error = None;
        if !lib.has_password() {
            return;
        }
        let cert_dir = vault_core::settings::default_settings_path()
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| std::path::PathBuf::from("."));
        match vault_web::WebServer::start(lib.clone(), cert_dir) {
            Ok(server) => {
                self.qr = QrMatrix::new(server.url());
                self.server = Some(server);
            }
            Err(e) => {
                self.error = Some(e);
            }
        }
    }

    pub fn stop(&mut self) {
        if let Some(mut server) = self.server.take() {
            server.stop();
        }
        self.qr = None;
        self.open = false;
    }

    /// True when the phone-access button should be offered.
    pub fn available(&self) -> bool {
        self.server.is_some() || self.error.is_some()
    }

    /// Popup shown only when the user presses the phone button: URL, copy button and QR code.
    pub fn show_window(&mut self, ctx: &Context) {
        if !self.open {
            return;
        }
        let p = theme::palette(ctx);
        let url = self.server.as_ref().map(|s| s.url().to_string());
        let error = self.error.clone();
        let mut open = true;
        egui::Window::new("スマホから見る")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(360.0)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().max_height((ctx.screen_rect().height() - 90.0).max(200.0)).show(ui, |ui| {
                    ui.set_width(330.0);
                    ui.vertical_centered(|ui| {
                        if let Some(url) = &url {
                            if let Some(qr) = &self.qr {
                                draw_qr(ui, qr, 220.0);
                            }
                            ui.add_space(12.0);
                            ui.label(RichText::new("スマホと同じネットワークからアクセス").size(13.0).strong());
                            ui.add_space(6.0);
                            ui.add(
                                egui::Label::new(RichText::new(url).monospace().size(14.0).color(p.accent))
                                    .selectable(true),
                            );
                            ui.add_space(4.0);
                            if ui.button("URLをコピー").clicked() {
                                ui.ctx().copy_text(url.clone());
                            }
                            ui.add_space(10.0);
                            ui.label(theme::muted(ui, "パスワードはライブラリのパスワードです。").size(12.0));
                            ui.label(theme::muted(ui, "初回は証明書の警告を承認してください（ローカルネットワークのみ）。").size(12.0));
                        } else if let Some(err) = &error {
                            ui.label(RichText::new("スマホ公開を開始できませんでした").strong());
                            ui.add_space(4.0);
                            ui.label(theme::muted(ui, err.clone()).size(12.0));
                        }
                    });
                });
            });
        self.open = open && (url.is_some() || error.is_some());
    }
}

fn draw_qr(ui: &mut Ui, qr: &QrMatrix, size: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, 8.0, Color32::WHITE);
    let quiet = 4usize;
    let total = (qr.width + quiet * 2) as f32;
    let cell = size / total;
    let dark = Color32::from_rgb(10, 10, 15);
    for y in 0..qr.width {
        for x in 0..qr.width {
            if qr.modules[y * qr.width + x] {
                let min = rect.min + Vec2::new((x + quiet) as f32 * cell, (y + quiet) as f32 * cell);
                let r = egui::Rect::from_min_size(min, Vec2::splat(cell + 0.25));
                painter.rect_filled(r, 0.0, dark);
            }
        }
    }
}
