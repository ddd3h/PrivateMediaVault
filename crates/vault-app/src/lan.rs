use crate::theme;
use egui::{Color32, Context, RichText, Sense, Stroke, Ui, Vec2};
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
    }

    pub fn url(&self) -> Option<&str> {
        self.server.as_ref().map(|s| s.url())
    }

    /// Compact Home banner with the URL, a copy button and a scannable QR code.
    pub fn show_banner(&self, ui: &mut Ui, ctx: &Context) {
        let p = theme::palette(ctx);
        if let Some(server) = &self.server {
            let url = server.url().to_string();
            egui::Frame::NONE
                .fill(p.surface)
                .stroke(Stroke::new(1.0, p.border))
                .corner_radius(12)
                .inner_margin(egui::Margin::symmetric(14, 10))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        if let Some(qr) = &self.qr {
                            draw_qr(ui, qr);
                        }
                        ui.add_space(8.0);
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("スマホからアクセス").strong().size(13.0));
                                if ui.button("URLをコピー").clicked() {
                                    ctx.copy_text(url.clone());
                                }
                            });
                            ui.add_space(2.0);
                            ui.add(
                                egui::Label::new(RichText::new(&url).monospace().size(15.0).color(p.accent))
                                    .selectable(true),
                            );
                            ui.add_space(2.0);
                            ui.label(theme::muted(ui, "パスワードはライブラリのパスワードです。").size(12.0));
                            ui.label(theme::muted(ui, "初回は証明書の警告を承認してください（ローカルネットワークのみ）。").size(12.0));
                        });
                    });
                });
        } else if let Some(err) = &self.error {
            ui.label(RichText::new(format!("スマホ公開を開始できませんでした: {err}")).color(Color32::from_rgb(250, 204, 21)).size(12.0));
        }
    }
}

fn draw_qr(ui: &mut Ui, qr: &QrMatrix) {
    let size = 132.0;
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
