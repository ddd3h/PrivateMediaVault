use crate::app::{App, Screen};
use crate::thumbs::decode_bytes;
use egui::{Context, Key, TextureHandle, TextureOptions, Vec2};
use std::sync::mpsc::{channel, Receiver};
use vault_core::{Library, MediaType};

type Loaded = (String, Option<egui::ColorImage>);

/// Loads one full-size image off the UI thread and keeps it as a texture.
#[derive(Default)]
pub struct ImageLoader {
    id: Option<String>,
    texture: Option<TextureHandle>,
    rx: Option<Receiver<Loaded>>,
}

impl ImageLoader {
    pub fn ensure(&mut self, ctx: &Context, lib: &Library, id: &str, file_ref: &str) {
        if self.id.as_deref() != Some(id) {
            self.id = Some(id.to_string());
            self.texture = None;
            let (tx, rx) = channel();
            self.rx = Some(rx);
            let (id, file_ref, ctx, lib) = (id.to_string(), file_ref.to_string(), ctx.clone(), lib.clone());
            std::thread::spawn(move || {
                let img = lib.read_all(&file_ref).ok().and_then(|b| decode_bytes(&b, 4096));
                let _ = tx.send((id, img));
                ctx.request_repaint();
            });
        }
        if let Some(rx) = &self.rx {
            if let Ok((rid, img)) = rx.try_recv() {
                if Some(&rid) == self.id.as_ref() {
                    self.texture = img.map(|i| ctx.load_texture("full", i, TextureOptions::LINEAR));
                }
            }
        }
    }
    pub fn texture(&self) -> Option<&TextureHandle> {
        self.texture.as_ref()
    }
}

pub struct ViewerState {
    pub loader: ImageLoader,
    pub zoom: f32,
    pub rotation: u8, // quarter turns
    pub pan: Vec2,
}

impl Default for ViewerState {
    fn default() -> Self {
        Self { loader: ImageLoader::default(), zoom: 1.0, rotation: 0, pan: Vec2::ZERO }
    }
}

fn image_ids(app: &App) -> Vec<usize> {
    app.items
        .iter()
        .enumerate()
        .filter(|(_, m)| m.media_type == MediaType::Image)
        .map(|(i, _)| i)
        .collect()
}

fn draw_image(ui: &mut egui::Ui, tex: &TextureHandle, zoom: f32, rotation: u8, pan: Vec2) {
    let mut ts = tex.size_vec2();
    if rotation % 2 == 1 {
        ts = Vec2::new(ts.y, ts.x);
    }
    let avail = ui.available_size();
    let fit = (avail.x / ts.x).min(avail.y / ts.y).min(1.0).max(0.01);
    let size = ts * fit * zoom;
    let rect = egui::Rect::from_center_size(ui.max_rect().center() + pan, size);
    let mut img = egui::Image::new(tex).fit_to_exact_size(if rotation % 2 == 1 { Vec2::new(size.y, size.x) } else { size });
    img = img.rotate(rotation as f32 * std::f32::consts::FRAC_PI_2, Vec2::splat(0.5));
    // Rotation is about the image centre, so place the unrotated box at the same centre.
    let unrotated = egui::Rect::from_center_size(rect.center(), if rotation % 2 == 1 { Vec2::new(size.y, size.x) } else { size });
    img.paint_at(ui, unrotated);
}

pub fn show(app: &mut App, ctx: &Context, id: &str) {
    let ids = image_ids(app);
    let Some(pos) = ids.iter().position(|&i| app.items[i].id == id) else {
        app.leave_media(ctx);
        return;
    };
    let item = app.items[ids[pos]].clone();
    let mut go: Option<usize> = None;
    let mut back = false;
    let mut toggle_fs = ctx.input(|i| i.key_pressed(Key::F));

    if ctx.input(|i| i.key_pressed(Key::Escape)) {
        if app.fullscreen {
            toggle_fs = true;
        } else {
            back = true;
        }
    }
    if ctx.input(|i| i.key_pressed(Key::ArrowRight)) && pos + 1 < ids.len() {
        go = Some(pos + 1);
    }
    if ctx.input(|i| i.key_pressed(Key::ArrowLeft)) && pos > 0 {
        go = Some(pos - 1);
    }

    let v = &mut app.viewer;
    if let Some(lib) = app.library.clone() {
        v.loader.ensure(ctx, &lib, &item.id, &item.file_path);
    }
    let scroll = ctx.input(|i| i.smooth_scroll_delta.y);
    if scroll != 0.0 {
        v.zoom = (v.zoom * (1.0 + scroll * 0.004)).clamp(0.2, 8.0);
    }

    if !app.fullscreen {
        egui::TopBottomPanel::top("vtop").frame(crate::theme::panel_frame(ctx)).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("⛶").clicked() {
                        toggle_fs = true;
                    }
                    if ui.button("⟳").on_hover_text("回転").clicked() {
                        v.rotation = (v.rotation + 1) % 4;
                    }
                    if ui.button("1:1").clicked() {
                        v.zoom = 1.0;
                        v.pan = Vec2::ZERO;
                    }
                    if ui.button("＋").clicked() {
                        v.zoom = (v.zoom * 1.25).min(8.0);
                    }
                    if ui.button("－").clicked() {
                        v.zoom = (v.zoom / 1.25).max(0.2);
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        if ui.button("← 戻る").clicked() {
                            back = true;
                        }
                        let count = format!("{}/{}", pos + 1, ids.len());
                        // Keep room for the counter; only the title is cut.
                        let font = egui::TextStyle::Body.resolve(ui.style());
                        let count_w = ui.painter().layout_no_wrap(count.clone(), font, egui::Color32::WHITE).size().x;
                        ui.scope(|ui| {
                            ui.set_max_width((ui.available_width() - count_w - ui.spacing().item_spacing.x).max(0.0));
                            ui.add(egui::Label::new(egui::RichText::new(&item.title).strong()).truncate());
                        });
                        ui.weak(count);
                    });
                });
            });
        });
    }
    egui::CentralPanel::default().frame(egui::Frame::NONE.fill(egui::Color32::BLACK)).show(ctx, |ui| {
        let resp = ui.interact(ui.max_rect(), egui::Id::new("vpan"), egui::Sense::drag());
        if resp.dragged() {
            v.pan += resp.drag_delta();
        }
        if let Some(t) = v.loader.texture() {
            draw_image(ui, t, v.zoom, v.rotation, v.pan);
        } else {
            ui.centered_and_justified(|ui| ui.spinner());
        }
    });

    if let Some(p) = go {
        let next = app.items[ids[p]].id.clone();
        app.viewer.zoom = 1.0;
        app.viewer.rotation = 0;
        app.viewer.pan = Vec2::ZERO;
        app.screen = Screen::Viewer(next);
    }
    if toggle_fs {
        let on = !app.fullscreen;
        app.set_fullscreen(ctx, on);
    }
    if back {
        app.leave_media(ctx);
    }
}
