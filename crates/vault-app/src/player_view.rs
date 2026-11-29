use crate::app::App;
use egui::{Context, Key, TextureHandle, TextureOptions};
use vault_core::{media, MediaItem};
use vault_player::{snapshot_jpeg, Player};

pub struct PlayerView {
    pub item: MediaItem,
    pub player: Player,
    pub texture: Option<TextureHandle>,
    pub last_seq: u64,
    pub seek_pos: Option<f32>,
    pub notice: String,
}

impl PlayerView {
    pub fn open(app: &App, item: &MediaItem) -> Option<Self> {
        let vlc = app.vlc.as_ref().ok()?;
        // Click -> open a decrypting stream and start playing; nothing is written to disk.
        let reader = app.library.as_ref()?.open_reader(&item.file_path).ok()?;
        let player = Player::open_stream(vlc, reader, true).ok()?;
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
        let size = [f.width as usize, f.height as usize];
        // Opaque video: RGBA bytes are already valid premultiplied Color32 pixels.
        let img = match bytemuck::allocation::try_cast_vec::<u8, egui::Color32>(f.rgba) {
            Ok(pixels) => egui::ColorImage { size, pixels },
            Err((_, rgba)) => egui::ColorImage::from_rgba_premultiplied(size, &rgba),
        };
        match &mut pv.texture {
            Some(t) => t.set(img, TextureOptions::LINEAR),
            None => pv.texture = Some(ctx.load_texture("video", img, TextureOptions::LINEAR)),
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

    let fullscreen = app.fullscreen;
    if !fullscreen {
        egui::TopBottomPanel::top("ptop").frame(crate::theme::panel_frame(ctx)).show(ctx, |ui| {
            ui.horizontal(|ui| {
                if ui.button("← 戻る").clicked() {
                    back = true;
                }
                ui.strong(&pv.item.title);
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
        if let Some(t) = &pv.texture {
            let avail = ui.available_size();
            let ts = t.size_vec2();
            let scale = (avail.x / ts.x).min(avail.y / ts.y);
            ui.centered_and_justified(|ui| {
                ui.add(egui::Image::new(t).fit_to_exact_size(ts * scale));
            });
        } else {
            ui.centered_and_justified(|ui| ui.spinner());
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
