//! v0.1.0 look: near-black background, violet accent, bordered rounded cards.

use egui::{
    epaint::Shadow, Color32, Context, CornerRadius, FontFamily, FontId, Margin, Response, RichText,
    Sense, Stroke, TextStyle, Ui, Vec2, Visuals,
};

pub struct Palette {
    pub bg: Color32,
    pub surface: Color32,
    pub raised: Color32,
    pub border: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub accent: Color32,
    pub accent_hover: Color32,
    /// emphasized text
    pub strong: Color32,
    /// warning text
    pub warn: Color32,
}

pub const DARK: Palette = Palette {
    bg: Color32::from_rgb(0x0a, 0x0a, 0x0f),
    surface: Color32::from_rgb(0x12, 0x12, 0x1a),
    raised: Color32::from_rgb(0x1a, 0x1a, 0x26),
    border: Color32::from_rgb(0x1e, 0x1e, 0x2e),
    text: Color32::from_rgb(0xe2, 0xe8, 0xf0),
    muted: Color32::from_rgb(0x64, 0x74, 0x8b),
    accent: Color32::from_rgb(0x7c, 0x3a, 0xed),
    accent_hover: Color32::from_rgb(0x6d, 0x28, 0xd9),
    strong: Color32::WHITE,
    warn: Color32::from_rgb(250, 204, 21),
};

pub const LIGHT: Palette = Palette {
    bg: Color32::from_rgb(0xf6, 0xf6, 0xfa),
    surface: Color32::from_rgb(0xff, 0xff, 0xff),
    raised: Color32::from_rgb(0xee, 0xee, 0xf5),
    border: Color32::from_rgb(0xdd, 0xdd, 0xe8),
    text: Color32::from_rgb(0x1e, 0x29, 0x3b),
    muted: Color32::from_rgb(0x64, 0x74, 0x8b),
    accent: Color32::from_rgb(0x7c, 0x3a, 0xed),
    accent_hover: Color32::from_rgb(0x6d, 0x28, 0xd9),
    strong: Color32::from_rgb(0x0f, 0x17, 0x2a),
    warn: Color32::from_rgb(0xb4, 0x53, 0x09),
};

pub fn palette(ctx: &Context) -> &'static Palette {
    if ctx.style().visuals.dark_mode { &DARK } else { &LIGHT }
}

pub fn apply(ctx: &Context, light: bool) {
    let p = if light { &LIGHT } else { &DARK };
    let mut v = if light { Visuals::light() } else { Visuals::dark() };
    let r = CornerRadius::same(8);

    v.panel_fill = p.bg;
    v.window_fill = p.surface;
    v.window_stroke = Stroke::new(1.0, p.border);
    v.window_corner_radius = CornerRadius::same(14);
    v.window_shadow = Shadow { offset: [0, 8], blur: 28, spread: 0, color: Color32::from_black_alpha(110) };
    v.popup_shadow = v.window_shadow;
    v.menu_corner_radius = CornerRadius::same(10);
    v.extreme_bg_color = p.bg; // text edits
    v.faint_bg_color = p.surface;
    v.override_text_color = Some(p.text);
    v.hyperlink_color = p.accent;
    v.selection.bg_fill = p.accent.gamma_multiply(0.45);
    v.selection.stroke = Stroke::new(1.0, p.accent);

    let w = &mut v.widgets;
    w.noninteractive.bg_fill = p.surface;
    w.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
    w.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
    w.noninteractive.corner_radius = r;
    w.inactive.bg_fill = p.raised;
    w.inactive.weak_bg_fill = p.raised;
    w.inactive.bg_stroke = Stroke::new(1.0, p.border);
    w.inactive.fg_stroke = Stroke::new(1.0, p.text);
    w.inactive.corner_radius = r;
    w.hovered.bg_fill = p.raised;
    w.hovered.weak_bg_fill = p.raised.gamma_multiply(1.4);
    w.hovered.bg_stroke = Stroke::new(1.0, p.accent.gamma_multiply(0.8));
    w.hovered.fg_stroke = Stroke::new(1.5, p.text);
    w.hovered.corner_radius = r;
    w.active.bg_fill = p.accent;
    w.active.weak_bg_fill = p.accent;
    w.active.bg_stroke = Stroke::new(1.0, p.accent_hover);
    // egui takes the color of `strong()` text from here.
    w.active.fg_stroke = Stroke::new(1.5, p.strong);
    w.active.corner_radius = r;
    w.open.bg_fill = p.raised;
    w.open.weak_bg_fill = p.raised;
    w.open.corner_radius = r;

    ctx.set_visuals(v);
    ctx.style_mut(|s| {
        s.spacing.item_spacing = Vec2::new(8.0, 8.0);
        s.spacing.button_padding = Vec2::new(12.0, 6.0);
        s.spacing.interact_size.y = 30.0;
        s.spacing.window_margin = Margin::same(16);
        s.spacing.menu_margin = Margin::same(8);
        s.text_styles = [
            (TextStyle::Heading, FontId::new(20.0, FontFamily::Proportional)),
            (TextStyle::Body, FontId::new(14.0, FontFamily::Proportional)),
            (TextStyle::Button, FontId::new(14.0, FontFamily::Proportional)),
            (TextStyle::Small, FontId::new(12.0, FontFamily::Proportional)),
            (TextStyle::Monospace, FontId::new(13.0, FontFamily::Monospace)),
        ]
        .into();
    });
}

/// Panel frame: `surface` fill, thin border (only the edge facing content is visible).
pub fn panel_frame(ctx: &Context) -> egui::Frame {
    let p = palette(ctx);
    egui::Frame::NONE
        .fill(p.surface)
        .stroke(Stroke::new(1.0, p.border))
        .inner_margin(Margin::symmetric(14, 10))
}

pub fn central_frame(ctx: &Context) -> egui::Frame {
    egui::Frame::NONE.fill(palette(ctx).bg).inner_margin(Margin::same(0))
}

/// Filled violet call-to-action button.
pub fn primary_button(ui: &mut Ui, text: &str) -> Response {
    let p = palette(ui.ctx());
    ui.add(
        egui::Button::new(RichText::new(text).color(Color32::WHITE).strong())
            .fill(p.accent)
            .stroke(Stroke::NONE)
            .corner_radius(8),
    )
}

pub fn ghost_button(ui: &mut Ui, text: &str) -> Response {
    ui.add(egui::Button::new(text).fill(Color32::TRANSPARENT).stroke(Stroke::NONE))
}

pub fn muted(ui: &Ui, text: impl Into<String>) -> RichText {
    RichText::new(text.into()).color(palette(ui.ctx()).muted)
}

/// Sidebar row: rounded, accent-tinted when active, count on the right.
pub fn sidebar_item(ui: &mut Ui, label: &str, count: Option<i64>, active: bool) -> Response {
    let p = palette(ui.ctx());
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.0), Sense::click());
    let bg = if active {
        p.accent.gamma_multiply(0.22)
    } else if resp.hovered() {
        p.raised
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, 8.0, bg);
    if active {
        let bar = egui::Rect::from_min_size(rect.left_center() - Vec2::new(0.0, 9.0), Vec2::new(3.0, 18.0));
        ui.painter().rect_filled(bar, 2.0, p.accent);
    }
    let color = if active { p.strong.gamma_multiply(0.95) } else { p.text };
    ui.painter().text(
        rect.left_center() + Vec2::new(14.0, 0.0),
        egui::Align2::LEFT_CENTER,
        label,
        FontId::proportional(14.0),
        color,
    );
    if let Some(n) = count {
        ui.painter().text(
            rect.right_center() - Vec2::new(12.0, 0.0),
            egui::Align2::RIGHT_CENTER,
            n.to_string(),
            FontId::proportional(12.0),
            p.muted,
        );
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// The same artwork as the macOS bundle icon (`resources/icon.icns`), so the mark shown
/// inside the app can never drift from the one shown in the Dock / app switcher.
const APP_ICON_PNG: &[u8] = include_bytes!("../../../resources/icon.iconset/icon_256x256.png");

const LOGO_TEXTURE: egui::TextureOptions = egui::TextureOptions {
    magnification: egui::TextureFilter::Linear,
    minification: egui::TextureFilter::Linear,
    wrap_mode: egui::TextureWrapMode::ClampToEdge,
    mipmap_mode: Some(egui::TextureFilter::Linear),
};

fn load_app_icon() -> Option<image::RgbaImage> {
    let img = image::load_from_memory(APP_ICON_PNG).ok()?.into_rgba8();
    let (w, h) = img.dimensions();
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
    for (x, y, p) in img.enumerate_pixels() {
        if p[3] > 8 {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x + 1);
            y1 = y1.max(y + 1);
        }
    }
    // Trim the transparent macOS icon margin so the rounded square fills the UI slot.
    if x0 < x1 && y0 < y1 && (x0 > 0 || y0 > 0 || x1 < w || y1 < h) {
        Some(image::imageops::crop_imm(&img, x0, y0, x1 - x0, y1 - y0).to_image())
    } else {
        Some(img)
    }
}

/// Window icon for platforms where the app is not launched from a `.app` bundle.
/// Keeps the standard macOS icon margin, so it matches other apps in the Dock.
pub fn window_icon() -> Option<egui::IconData> {
    let img = image::load_from_memory(APP_ICON_PNG).ok()?.into_rgba8();
    Some(egui::IconData { width: img.width(), height: img.height(), rgba: img.into_raw() })
}

/// In-app brand mark, loaded once from the bundled app icon.
pub struct Branding {
    logo: Option<egui::TextureHandle>,
}

impl Branding {
    pub fn new(ctx: &Context) -> Self {
        let logo = load_app_icon().map(|img| {
            let size = [img.width() as usize, img.height() as usize];
            let image = egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw());
            ctx.load_texture("app-logo", image, LOGO_TEXTURE)
        });
        Self { logo }
    }

    /// Draw the app icon; falls back to the old vector lock if decoding ever fails.
    pub fn show(&self, ui: &mut Ui, size: f32) {
        if let Some(tex) = &self.logo {
            ui.add(egui::Image::new((tex.id(), Vec2::splat(size))));
        } else {
            let p = palette(ui.ctx());
            let (r, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
            ui.painter().rect_filled(r, size * 0.28, p.accent);
            draw_lock(ui.painter(), r.center(), size * 0.56, Color32::WHITE);
        }
    }
}

/// Padlock drawn with shapes (no dependency on emoji fonts).
pub fn draw_lock(painter: &egui::Painter, center: egui::Pos2, size: f32, color: Color32) {
    let body = egui::Rect::from_center_size(center + Vec2::new(0.0, size * 0.12), Vec2::new(size * 0.7, size * 0.52));
    painter.rect_filled(body, size * 0.1, color);
    let r = size * 0.24;
    let top = body.center_top();
    let mut pts = vec![];
    for i in 0..=24 {
        let a = std::f32::consts::PI * (i as f32 / 24.0);
        pts.push(top + Vec2::new(-r * a.cos(), -r * a.sin() - size * 0.02));
    }
    painter.add(egui::Shape::line(pts, Stroke::new(size * 0.09, color)));
    painter.circle_filled(body.center(), size * 0.06, Color32::from_black_alpha(160));
}

/// Round play badge drawn over video thumbnails.
pub fn draw_play(painter: &egui::Painter, center: egui::Pos2, radius: f32, alpha: u8) {
    painter.circle_filled(center, radius, Color32::from_black_alpha(alpha));
    let t = radius * 0.42;
    painter.add(egui::Shape::convex_polygon(
        vec![
            center + Vec2::new(-t * 0.6, -t),
            center + Vec2::new(-t * 0.6, t),
            center + Vec2::new(t, 0.0),
        ],
        Color32::WHITE,
        Stroke::NONE,
    ));
}

#[derive(Clone, Copy)]
pub enum Icon {
    /// "use this frame as thumbnail"
    Thumbnail,
    Fullscreen,
    /// lock the library
    Lock,
    /// phone access popup
    Phone,
}

/// 30x30 icon-only button; glyphs are drawn with shapes so they never depend on font coverage.
pub fn icon_button(ui: &mut Ui, icon: Icon, tooltip: &str) -> Response {
    let p = palette(ui.ctx());
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, 8.0, p.raised);
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let col = if resp.hovered() { p.text } else { p.muted };
    let st = Stroke::new(1.6, col);
    let c = rect.center();
    let pt = ui.painter();
    match icon {
        Icon::Thumbnail => {
            let r = egui::Rect::from_center_size(c, Vec2::new(16.0, 13.0));
            pt.rect_stroke(r, 3.0, st, egui::StrokeKind::Middle);
            pt.circle_filled(r.left_top() + Vec2::new(4.5, 4.0), 1.6, col);
            pt.add(egui::Shape::line(
                vec![
                    r.left_bottom() + Vec2::new(1.5, -1.5),
                    r.left_bottom() + Vec2::new(5.5, -6.0),
                    r.left_bottom() + Vec2::new(8.5, -3.5),
                    r.left_bottom() + Vec2::new(11.0, -7.0),
                    r.right_bottom() + Vec2::new(-1.5, -1.5),
                ],
                st,
            ));
        }
        Icon::Fullscreen => {
            let h = 7.0;
            let q = 8.0;
            for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                let corner = c + Vec2::new(sx * q, sy * q);
                pt.line_segment([corner, corner + Vec2::new(-sx * h, 0.0)], st);
                pt.line_segment([corner, corner + Vec2::new(0.0, -sy * h)], st);
            }
        }
        Icon::Lock => draw_lock(pt, c, 18.0, col),
        Icon::Phone => {
            let r = egui::Rect::from_center_size(c, Vec2::new(11.0, 18.0));
            pt.rect_stroke(r, 2.5, st, egui::StrokeKind::Middle);
            pt.line_segment(
                [c + Vec2::new(-2.0, 5.8), c + Vec2::new(2.0, 5.8)],
                Stroke::new(1.4, col),
            );
        }
    }
    resp.on_hover_text(tooltip)
}
