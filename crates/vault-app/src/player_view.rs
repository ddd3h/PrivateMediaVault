use crate::app::App;
use crate::video_gl::VideoRenderer;
use eframe::egui_glow;
use egui::{Context, Key, TextureHandle, TextureOptions};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use vault_core::{media, MediaItem};
use vault_player::{snapshot_jpeg, PixelFormat, Player, Recycler, VideoOutput};

/// Fallback when OpenGL YUV rendering is unavailable: RGBA frames drawn by egui.
const FALLBACK_MAX_WIDTH: u32 = 1920;

/// Playback numbers for the `I` overlay.
#[derive(Default)]
struct Stats {
    window_start: Option<Instant>,
    frames: u32,
    fps: f32,
    last_seq: u64,
    skipped: u64,
}

impl Stats {
    fn on_frame(&mut self, seq: u64) {
        if self.last_seq != 0 && seq > self.last_seq + 1 {
            self.skipped += seq - self.last_seq - 1;
        }
        self.last_seq = seq;
        let now = Instant::now();
        let start = *self.window_start.get_or_insert(now);
        self.frames += 1;
        let elapsed = now - start;
        if elapsed >= Duration::from_secs(1) {
            self.fps = self.frames as f32 / elapsed.as_secs_f32();
            self.frames = 0;
            self.window_start = Some(now);
        }
    }
}

pub struct PlayerView {
    pub item: MediaItem,
    pub player: Player,
    pub texture: Option<TextureHandle>,
    pub last_seq: u64,
    pub seek_pos: Option<f32>,
    pub notice: String,
    gpu: Option<Arc<Mutex<VideoRenderer>>>,
    recycler: Recycler,
    video_size: Option<[u32; 2]>,
    format: Option<PixelFormat>,
    stats: Stats,
    show_info: bool,
}

impl PlayerView {
    pub fn open(app: &App, item: &MediaItem) -> Option<Self> {
        let vlc = app.vlc.as_ref().ok()?;
        // Click -> open a decrypting stream and start playing; nothing is written to disk.
        let reader = app.library.as_ref()?.open_reader(&item.file_path).ok()?;
        let gpu = app.video_gl.clone();
        let output = match &gpu {
            Some(r) => VideoOutput::I420 { max_side: r.lock().unwrap().max_side() },
            None => VideoOutput::Rgba { max_width: FALLBACK_MAX_WIDTH },
        };
        let player = Player::open_stream(vlc, reader, true, output).ok()?;
        let recycler = player.recycler();
        let ctx = app.ctx.clone();
        player.set_wake(move || ctx.request_repaint());
        player.play();
        Some(Self {
            item: item.clone(),
            player,
            texture: None,
            last_seq: 0,
            seek_pos: None,
            notice: String::new(),
            gpu,
            recycler,
            video_size: None,
            format: None,
            stats: Stats::default(),
            show_info: false,
        })
    }
}

pub fn show(app: &mut App, ctx: &Context) {
    let mut back = ctx.input(|i| i.key_pressed(Key::Escape)) && !app.fullscreen;
    let mut toggle_fs = ctx.input(|i| i.key_pressed(Key::F));
    if ctx.input(|i| i.key_pressed(Key::Escape)) && app.fullscreen {
        toggle_fs = true;
    }
    let mut set_thumb = false;

    let Some(pv) = app.player.as_mut() else {
        app.screen = crate::app::Screen::Home;
        return;
    };

    if let Some(f) = pv.player.take_frame() {
        pv.last_seq = f.seq;
        pv.stats.on_frame(f.seq);
        pv.video_size = Some([f.visible.0, f.visible.1]);
        pv.format = Some(f.layout.format);
        match (&pv.gpu, f.layout.format) {
            (Some(r), PixelFormat::I420) => r.lock().unwrap().submit(f, pv.recycler.clone()),
            _ => {
                let size = [f.width as usize, f.height as usize];
                // Opaque video: RGBA bytes are already valid premultiplied Color32 pixels.
                let img = match bytemuck::allocation::try_cast_vec::<u8, egui::Color32>(f.data) {
                    Ok(pixels) => egui::ColorImage { size, pixels },
                    Err((_, rgba)) => egui::ColorImage::from_rgba_premultiplied(size, &rgba),
                };
                match &mut pv.texture {
                    Some(t) => t.set(img, TextureOptions::LINEAR),
                    None => pv.texture = Some(ctx.load_texture("video", img, TextureOptions::LINEAR)),
                }
            }
        }
    }
    // Frames wake the UI themselves; this keeps the time slider moving.
    ctx.request_repaint_after(std::time::Duration::from_millis(100));

    if ctx.input(|i| i.key_pressed(Key::Space)) {
        let playing = pv.player.is_playing();
        pv.player.set_paused(playing);
    }
    if ctx.input(|i| i.key_pressed(Key::ArrowRight)) {
        pv.player.seek_ms(pv.player.time_ms() + 5000);
    }
    if ctx.input(|i| i.key_pressed(Key::ArrowLeft)) {
        pv.player.seek_ms(pv.player.time_ms() - 5000);
    }
    if ctx.input(|i| i.key_pressed(Key::I)) {
        pv.show_info = !pv.show_info;
    }

    let fullscreen = app.fullscreen;
    if !fullscreen {
        egui::TopBottomPanel::top("ptop").frame(crate::theme::panel_frame(ctx)).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if crate::theme::icon_button(ui, crate::theme::Icon::Fullscreen, "全画面 (F)").clicked() {
                        toggle_fs = true;
                    }
                    if crate::theme::icon_button(ui, crate::theme::Icon::Thumbnail, "この場面をサムネイルに設定").clicked() {
                        set_thumb = true;
                    }
                    if !pv.notice.is_empty() {
                        ui.label(crate::theme::muted(ui, &pv.notice).size(12.0));
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        if ui.button("← 戻る").clicked() {
                            back = true;
                        }
                        ui.add(egui::Label::new(egui::RichText::new(&pv.item.title).strong()).truncate());
                    });
                });
            });
        });
    }
    egui::TopBottomPanel::bottom("pctl")
        .frame(crate::theme::panel_frame(ctx).inner_margin(egui::Margin::symmetric(18, 12)))
        .show(ctx, |ui| {
            let len = pv.player.length_ms().max(1);
            let cur = pv.player.time_ms().max(0);
            ui.horizontal(|ui| {
                let playing = pv.player.is_playing();
                if ui.add_sized([36.0, 30.0], egui::Button::new(if playing { "⏸" } else { "▶" })).clicked() {
                    pv.player.set_paused(playing);
                }
                // Seek bar takes all remaining width.
                let mut pos = pv.seek_pos.unwrap_or(cur as f32 / len as f32);
                ui.spacing_mut().slider_width = ui.available_width() - 8.0;
                ui.spacing_mut().slider_rail_height = 6.0;
                let resp = ui.add(egui::Slider::new(&mut pos, 0.0..=1.0).show_value(false));
                if resp.dragged() {
                    pv.seek_pos = Some(pos);
                }
                if resp.drag_stopped() || (resp.changed() && !resp.dragged()) {
                    pv.player.seek_ms((pos * len as f32) as i64);
                    pv.seek_pos = None;
                }
            });
        });
    egui::CentralPanel::default().frame(egui::Frame::NONE.fill(egui::Color32::BLACK)).show(ctx, |ui| {
        let area = ui.max_rect();
        let Some([w, h]) = pv.video_size else {
            ui.centered_and_justified(|ui| ui.spinner());
            return;
        };
        let ts = egui::vec2(w as f32, h as f32);
        let scale = (area.width() / ts.x).min(area.height() / ts.y);
        let rect = egui::Rect::from_center_size(area.center(), ts * scale);
        match &pv.gpu {
            Some(r) => {
                let r = r.clone();
                ui.painter().add(egui::PaintCallback {
                    rect,
                    callback: Arc::new(egui_glow::CallbackFn::new(move |_info, painter| {
                        r.lock().unwrap().paint(painter.gl());
                    })),
                });
            }
            None => {
                if let Some(t) = &pv.texture {
                    let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
                    ui.painter().image(t.id(), rect, uv, egui::Color32::WHITE);
                }
            }
        }
        if pv.show_info {
            let format = match pv.format {
                Some(PixelFormat::I420) => "I420 (GPU)",
                Some(PixelFormat::Rgba) => "RGBA",
                None => "-",
            };
            let text = format!("{w}×{h}  {format}  {:.1} fps  取りこぼし {}", pv.stats.fps, pv.stats.skipped);
            let painter = ui.painter();
            let galley = painter.layout_no_wrap(text, egui::FontId::proportional(13.0), egui::Color32::WHITE);
            let pos = area.left_top() + egui::vec2(14.0, 14.0);
            painter.rect_filled(
                egui::Rect::from_min_size(pos, galley.size()).expand(6.0),
                4.0,
                egui::Color32::from_black_alpha(180),
            );
            painter.galley(pos, galley, egui::Color32::WHITE);
        }
    });

    if set_thumb {
        let id = pv.item.id.clone();
        if let Some(jpeg) = snapshot_jpeg(&pv.player) {
            if let (Some(conn), Some(lib)) = (&app.conn, &app.library) {
                if media::set_thumbnail(conn, lib, &id, &jpeg).is_ok() {
                    app.thumbs.invalidate(&id);
                    pv.notice = "サムネイルを更新しました".into();
                }
            }
        }
    }
    if toggle_fs {
        let on = !app.fullscreen;
        app.set_fullscreen(ctx, on);
    }
    if back {
        app.leave_media(ctx);
    }
}
