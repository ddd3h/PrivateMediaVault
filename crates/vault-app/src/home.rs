use crate::app::{App, ImportJob};
use crate::dialogs::{BulkDialog, EditDialog, ImportDialog};
use crate::theme;
use crate::util::{fmt_bytes, fmt_duration, fmt_eta, resolution_badge};
use egui::{
    Align2, Color32, Context, CursorIcon, FontId, Id, Key, Modifiers, Pos2, Rect, RichText, Sense,
    Stroke, Vec2,
};
use vault_core::{media, ImportPhase, MediaItem, MediaType, MediaUpdate};

enum Act {
    Open(String),
    Toggle(String),
    Edit(String),
    Favorite(String, bool),
    MoveTo(Vec<String>, Option<String>),
    Delete(Vec<String>),
}

const CARD_W: f32 = 220.0;
const GAP: f32 = 16.0;
const TITLE_H: f32 = 44.0;

pub fn show(app: &mut App, ctx: &Context) {
    keyboard(app, ctx);
    let mut acts: Vec<Act> = vec![];

    // Drag & drop of files from Finder opens the import dialog.
    let dropped: Vec<_> = ctx.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).collect());
    if !dropped.is_empty() {
        let dlg = app.import_dialog.get_or_insert_with(ImportDialog::default);
        for p in dropped {
            dlg.add_path(p);
        }
    }

    top_bar(app, ctx);
    sidebar(app, ctx, &mut acts);
    bottom_bar(app, ctx);

    egui::CentralPanel::default().frame(theme::central_frame(ctx)).show(ctx, |ui| {
        if app.items.is_empty() {
            empty_state(ui, !app.applied_query.is_empty());
            return;
        }
        let avail = ui.available_width();
        let cols = (((avail + GAP) / (CARD_W + GAP)).floor() as usize).max(1);
        let card_w = (avail - GAP * (cols as f32 + 1.0)) / cols as f32;
        let card_h = card_w * 0.68 + TITLE_H;
        let rows = app.items.len().div_ceil(cols);
        let out = egui::ScrollArea::vertical().auto_shrink([false, false]).show_rows(
            ui,
            card_h + GAP,
            rows,
            |ui, range| {
                for r in range {
                    ui.horizontal(|ui| {
                        ui.add_space(GAP);
                        ui.spacing_mut().item_spacing.x = GAP;
                        for c in 0..cols {
                            let Some(item) = app.items.get(r * cols + c).cloned() else { break };
                            card(app, ui, &item, Vec2::new(card_w, card_h), &mut acts);
                        }
                    });
                    ui.add_space(GAP - ui.spacing().item_spacing.y.min(GAP));
                }
            },
        );
        // Infinite scroll: fetch the next page when near the bottom.
        let near_end = out.state.offset.y + out.inner_rect.height() > out.content_size.y - card_h * 2.0;
        if near_end && (app.items.len() as i64) < app.total {
            app.load_more();
        }
    });

    apply(app, ctx, acts);
}

fn keyboard(app: &mut App, ctx: &Context) {
    let typing = ctx.wants_keyboard_input();
    if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::F)) {
        app.focus_search = true;
    }
    if !typing && ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::A)) {
        app.selected = app.items.iter().map(|m| m.id.clone()).collect();
    }
    if ctx.input(|i| i.key_pressed(Key::Escape)) {
        if !app.selected.is_empty() {
            app.selected.clear();
        } else if !typing && !app.query.is_empty() {
            app.query.clear();
            app.applied_query.clear();
            app.reload();
        }
    }
}

fn top_bar(app: &mut App, ctx: &Context) {
    let p = theme::palette(ctx);
    egui::TopBottomPanel::top("top").frame(theme::panel_frame(ctx)).show(ctx, |ui| {
        let width = ui.available_width();
        // Buttons first, from the right: in a small window the search field gives way, not they.
        ui.allocate_ui_with_layout(Vec2::new(width, 34.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            if theme::icon_button(ui, theme::Icon::Lock, "ロック (⌘L)").clicked() {
                app.lock(ui.ctx());
            }
            if app.lan.available()
                && theme::icon_button(ui, theme::Icon::Phone, "スマホから見る").clicked()
            {
                app.lan.open = true;
            }
            if ui.button("⚙").on_hover_text("設定 (⌘,)").clicked() {
                app.settings_ui.open = true;
            }
            if ui.button("◐").on_hover_text("テーマ切替").clicked() {
                app.toggle_theme(ui.ctx());
            }
            let import = if width < 620.0 { "＋" } else { "＋  インポート" };
            if theme::primary_button(ui, import).on_hover_text("インポート").clicked() {
                app.import_dialog = Some(ImportDialog::default());
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                // logo (same artwork as the app / Dock icon)
                app.branding.show(ui, 32.0);
                if width >= 860.0 {
                    ui.label(RichText::new("Private Media Vault").size(16.0).strong());
                    ui.add_space(18.0);
                }

                let id = Id::new("search");
                let clear = if app.query.is_empty() { 0.0 } else { 44.0 };
                let search_w = (ui.available_width() - clear).clamp(80.0, 520.0);
                let resp = ui.add_sized(
                    [search_w, 34.0],
                    egui::TextEdit::singleline(&mut app.query)
                        .id(id)
                        .margin(Vec2::new(12.0, 8.0))
                        .hint_text(theme::muted(ui, "🔍  検索   tag:旅行  type:video  width:>=1920"))
                        .background_color(p.bg),
                );
                if app.focus_search {
                    resp.request_focus();
                    app.focus_search = false;
                }
                if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    app.applied_query = app.query.clone();
                    app.reload();
                }
                if !app.query.is_empty() && theme::ghost_button(ui, "✕").clicked() {
                    app.query.clear();
                    app.applied_query.clear();
                    app.reload();
                }
            });
        });
    });
}

fn sidebar(app: &mut App, ctx: &Context, acts: &mut Vec<Act>) {
    let p = theme::palette(ctx);
    egui::SidePanel::left("sidebar")
        .default_width(224.0)
        .resizable(false)
        .frame(theme::panel_frame(ctx).inner_margin(egui::Margin::symmetric(10, 14)))
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            let all = theme::sidebar_item(
                ui,
                "すべてのメディア",
                app.selected_category.is_none().then_some(app.total),
                app.selected_category.is_none(),
            );
            if all.clicked() {
                app.selected_category = None;
                app.applied_query.clear();
                app.query.clear();
                app.reload();
            }
            if all.dnd_hover_payload::<Vec<String>>().is_some() {
                ui.painter().rect_stroke(all.rect, 8.0, Stroke::new(1.5, p.accent), egui::StrokeKind::Inside);
            }
            if let Some(pl) = all.dnd_release_payload::<Vec<String>>() {
                acts.push(Act::MoveTo((*pl).clone(), None));
            }

            ui.add_space(14.0);
            ui.horizontal(|ui| {
                ui.add_space(6.0);
                ui.label(RichText::new("カテゴリー").size(11.5).color(p.muted).strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(egui::Button::new("＋").small().fill(Color32::TRANSPARENT).stroke(Stroke::NONE)).on_hover_text("カテゴリーを追加").clicked() {
                        app.new_category = Some(String::new());
                    }
                });
            });
            ui.add_space(2.0);

            let mut delete_cat = None;
            let mut start_rename = None;
            for c in app.categories.clone() {
                let renaming = app.rename_category.as_ref().is_some_and(|(id, _)| id == &c.id);
                if renaming {
                    let mut commit = false;
                    let mut cancel = false;
                    if let Some((_, name)) = &mut app.rename_category {
                        let resp = ui.add(
                            egui::TextEdit::singleline(name)
                                .desired_width(ui.available_width())
                                .margin(Vec2::new(10.0, 6.0)),
                        );
                        if !resp.has_focus() && !resp.lost_focus() {
                            resp.request_focus();
                        }
                        if ui.input(|i| i.key_pressed(Key::Escape)) {
                            cancel = true;
                        } else if resp.lost_focus() {
                            // Enter or click-away both save.
                            commit = true;
                        }
                    }
                    if cancel {
                        app.rename_category = None;
                    } else if commit {
                        if let Some((id, name)) = app.rename_category.take() {
                            let n = name.trim();
                            if !n.is_empty() && n != c.name {
                                if let Some(conn) = &app.conn {
                                    let _ = media::rename_category(conn, &id, n);
                                }
                                app.reload();
                            }
                        }
                    }
                    continue;
                }
                let active = app.selected_category.as_deref() == Some(&c.id);
                let resp = theme::sidebar_item(ui, &c.name, None, active);
                if resp.clicked() {
                    app.selected_category = Some(c.id.clone());
                    app.applied_query.clear();
                    app.query.clear();
                    app.reload();
                }
                if resp.dnd_hover_payload::<Vec<String>>().is_some() {
                    ui.painter().rect_filled(resp.rect, 8.0, p.accent.gamma_multiply(0.25));
                    ui.painter().rect_stroke(resp.rect, 8.0, Stroke::new(1.5, p.accent), egui::StrokeKind::Inside);
                }
                if let Some(pl) = resp.dnd_release_payload::<Vec<String>>() {
                    acts.push(Act::MoveTo((*pl).clone(), Some(c.id.clone())));
                }
                if resp.double_clicked() {
                    start_rename = Some((c.id.clone(), c.name.clone()));
                }
                resp.context_menu(|ui| {
                    if ui.button("名前を変更").clicked() {
                        start_rename = Some((c.id.clone(), c.name.clone()));
                        ui.close_menu();
                    }
                    if ui.button(RichText::new("カテゴリーを削除").color(Color32::from_rgb(248, 113, 113))).clicked() {
                        delete_cat = Some(c.id.clone());
                        ui.close_menu();
                    }
                });
            }
            if app.categories.is_empty() && app.new_category.is_none() {
                ui.add_space(4.0);
                ui.label(RichText::new("  ＋ から追加できます").size(12.0).color(p.muted));
            }
            if start_rename.is_some() {
                app.rename_category = start_rename;
            }
            if let Some(id) = delete_cat {
                if let Some(conn) = &app.conn {
                    let _ = media::delete_category(conn, &id);
                }
                if app.selected_category.as_deref() == Some(&id) {
                    app.selected_category = None;
                }
                app.reload();
            }
            if let Some(name) = &mut app.new_category {
                ui.add_space(4.0);
                let resp = ui.add(egui::TextEdit::singleline(name).hint_text("カテゴリー名").margin(Vec2::new(10.0, 6.0)));
                resp.request_focus();
                if ui.input(|i| i.key_pressed(Key::Enter)) {
                    let n = name.trim().to_string();
                    if !n.is_empty() {
                        if let Some(conn) = &app.conn {
                            let _ = media::create_category(conn, &n, None);
                        }
                    }
                    app.new_category = None;
                    app.reload();
                } else if ui.input(|i| i.key_pressed(Key::Escape)) {
                    app.new_category = None;
                }
            }
        });
}

fn bottom_bar(app: &mut App, ctx: &Context) {
    let p = theme::palette(ctx);
    egui::TopBottomPanel::bottom("bottom")
        .frame(theme::panel_frame(ctx).inner_margin(egui::Margin::symmetric(14, 7)))
        .show(ctx, |ui| {
            if app.import_job.is_some() {
                import_status(app, ui, false);
                return;
            }
            ui.horizontal_wrapped(|ui| {
                if !app.selected.is_empty() {
                    let pill = egui::Frame::NONE
                        .fill(p.accent.gamma_multiply(0.25))
                        .corner_radius(12)
                        .inner_margin(egui::Margin::symmetric(10, 3));
                    pill.show(ui, |ui| ui.label(RichText::new(format!("{}件選択中", app.selected.len())).strong()));
                    if ui.button("編集").clicked() {
                        app.bulk_dialog = Some(BulkDialog::default());
                    }
                    if ui.button("★ お気に入り").clicked() {
                        let ids: Vec<_> = app.selected.iter().cloned().collect();
                        for id in &ids {
                            app.update_item(id, &MediaUpdate { favorite: Some(true), ..Default::default() });
                        }
                        app.reload();
                    }
                    if ui.button(RichText::new("削除").color(Color32::from_rgb(248, 113, 113))).clicked() {
                        app.delete_confirm = Some(app.selected.iter().cloned().collect());
                    }
                    if theme::ghost_button(ui, "選択解除").clicked() {
                        app.selected.clear();
                    }
                } else {
                    if app.failed_imports > 0 {
                        if ui.button(format!("失敗したインポートを再試行 ({})", app.failed_imports)).clicked() {
                            app.retry_failed_imports();
                        }
                        ui.label(theme::muted(ui, "·"));
                    }
                    ui.label(theme::muted(ui, format!("{} / {} 件", app.items.len(), app.total)));
                    if !app.status.is_empty() {
                        ui.label(theme::muted(ui, "·"));
                        ui.label(&app.status);
                    }
                }
            });
        });
}

/// Import status: whole-batch byte progress, the current file's stage, speed and ETA.
/// When `mask_filename` is set (locked screen), the current file name is shown as `***`.
pub fn import_status(app: &App, ui: &mut egui::Ui, mask_filename: bool) {
    let Some(job) = &app.import_job else { return };
    let p = theme::palette(ui.ctx());
    let pr = &job.progress;
    let frac = if pr.batch_total > 0 {
        (pr.batch_done as f32 / pr.batch_total as f32).clamp(0.0, 1.0)
    } else if pr.total > 0 {
        (pr.done as f32 / pr.total as f32).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let verb = if job.cancelling() {
        "中止しています…"
    } else if job.resuming {
        "中断したインポートを再開中"
    } else {
        "インポート中"
    };
    let bar = |ui: &mut egui::Ui, width: f32| {
        ui.add(
            egui::ProgressBar::new(frac)
                .desired_width(width)
                .fill(p.accent)
                .text(format!("{:.0}%", frac * 100.0)),
        );
    };
    let labels = |ui: &mut egui::Ui| {
        let position = if pr.total > 0 { pr.current.clamp(1, pr.total) } else { 0 };
        ui.label(RichText::new(format!("{verb} {position} / {}件目", pr.total)).strong());
        if pr.failed > 0 {
            ui.label(RichText::new(format!("・失敗 {}件", pr.failed)).color(Color32::from_rgb(248, 113, 113)));
        }
        if let Some((speed, eta)) = import_rate(job) {
            ui.label(theme::muted(ui, format!("・残り約 {}", fmt_eta(eta))));
            ui.label(theme::muted(ui, format!("・{}/s", fmt_bytes(speed as u64))));
        }
    };
    let stop = |ui: &mut egui::Ui| {
        let stop = ui
            .add_enabled(!job.cancelling(), egui::Button::new("中止"))
            .on_hover_text("取り込み済みのファイルは残ります。残りは取り込みません");
        if stop.clicked() {
            job.request_cancel();
        }
    };
    let from_right = egui::Layout::right_to_left(egui::Align::Center);
    if ui.available_width() < 700.0 {
        ui.horizontal(|ui| {
            ui.with_layout(from_right, |ui| {
                stop(ui);
                let w = ui.available_width();
                bar(ui, w);
            });
        });
        ui.horizontal_wrapped(labels);
    } else {
        ui.horizontal(|ui| {
            bar(ui, 300.0);
            ui.add_space(4.0);
            labels(ui);
            ui.with_layout(from_right, stop);
        });
    }
    let filename = if mask_filename { "***" } else { pr.filename.as_str() };
    let detail = if job.cancelling() {
        format!("{filename} — 中止処理中…")
    } else if pr.filename.is_empty() {
        "ファイルを準備しています…".to_string()
    } else {
        match pr.phase {
            ImportPhase::Storing if pr.file_size > 0 => {
                let pct = (pr.file_done as f64 / pr.file_size as f64 * 100.0).clamp(0.0, 100.0);
                format!(
                    "{filename} — 保存中 {pct:.0}%（{} / {}）",
                    fmt_bytes(pr.file_done),
                    fmt_bytes(pr.file_size)
                )
            }
            ImportPhase::Storing => format!("{filename} — 保存中…（{}）", fmt_bytes(pr.file_done)),
            ImportPhase::Finishing => format!("{filename} — サムネイル作成・登録中…"),
        }
    };
    ui.horizontal(|ui| {
        let width = ui.available_width();
        let text = elide(&detail, width, ui.fonts(|f| f.clone()), 12.0);
        ui.label(RichText::new(text).color(p.muted).size(12.0));
    });
}

/// Average throughput so far and the remaining time from it. Hidden while the estimate is
/// too young to be meaningful, or when the batch contains no known sizes.
fn import_rate(job: &ImportJob) -> Option<(f64, f64)> {
    let pr = &job.progress;
    if job.cancelling() || pr.batch_total == 0 || pr.batch_done == 0 {
        return None;
    }
    let elapsed = job.started.elapsed().as_secs_f64();
    if elapsed < 3.0 {
        return None;
    }
    let speed = pr.batch_done as f64 / elapsed;
    if speed <= 0.0 {
        return None;
    }
    let remaining = pr.batch_total.saturating_sub(pr.batch_done) as f64;
    (remaining > 0.0).then_some((speed, remaining / speed))
}

fn empty_state(ui: &mut egui::Ui, searching: bool) {
    let p = theme::palette(ui.ctx());
    ui.vertical_centered(|ui| {
        ui.add_space((ui.available_height() * 0.30).max(40.0));
        let (r, _) = ui.allocate_exact_size(Vec2::splat(72.0), Sense::hover());
        ui.painter().rect_filled(r, 20.0, p.surface);
        ui.painter().rect_stroke(r, 20.0, Stroke::new(1.0, p.border), egui::StrokeKind::Inside);
        theme::draw_lock(ui.painter(), r.center(), 40.0, p.muted);
        ui.add_space(10.0);
        if searching {
            ui.label(RichText::new("該当するメディアがありません").size(16.0).strong());
            ui.label(theme::muted(ui, "検索条件を変えてみてください"));
        } else {
            ui.label(RichText::new("メディアがありません").size(16.0).strong());
            ui.label(theme::muted(ui, "ファイルやフォルダをここにドロップ、または"));
            ui.add_space(6.0);
            // the click is handled by the caller via the top-bar import button
            ui.label(theme::muted(ui, "右上の「インポート」から追加できます"));
        }
    });
}

fn card(app: &mut App, ui: &mut egui::Ui, item: &MediaItem, size: Vec2, acts: &mut Vec<Act>) {
    let p = theme::palette(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let resp = ui.interact(rect, Id::new(("card", &item.id)), Sense::click_and_drag());
    let selected = app.selected.contains(&item.id);
    let hovered = resp.hovered();
    let painter = ui.painter_at(rect.expand(3.0));

    // card body
    painter.rect_filled(rect, 10.0, p.surface);
    let thumb_rect = Rect::from_min_size(rect.min, Vec2::new(size.x, size.y - TITLE_H));
    let round_top = egui::CornerRadius { nw: 10, ne: 10, sw: 0, se: 0 };
    painter.rect_filled(thumb_rect, round_top, p.raised);

    if let Some(tex) = app.thumbs.get(&item.id, item.thumbnail_path.as_deref()) {
        // object-fit: cover, with rounded top corners
        let ts = tex.size_vec2();
        let scale = (thumb_rect.width() / ts.x).max(thumb_rect.height() / ts.y);
        let shown = thumb_rect.size() / (ts * scale);
        let uv = Rect::from_center_size(Pos2::new(0.5, 0.5), shown);
        painter.add(egui::epaint::RectShape::filled(thumb_rect, round_top, Color32::WHITE).with_texture(tex.id(), uv));
    } else {
        painter.text(
            thumb_rect.center(),
            Align2::CENTER_CENTER,
            if item.media_type == MediaType::Video { "▶" } else { "◧" },
            FontId::proportional(28.0),
            p.muted.gamma_multiply(0.6),
        );
    }
    // bottom gradient for badge legibility
    let grad_h = 44.0;
    let g = Rect::from_min_max(Pos2::new(thumb_rect.left(), thumb_rect.bottom() - grad_h), thumb_rect.right_bottom());
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(g.left_top(), Color32::TRANSPARENT);
    mesh.colored_vertex(g.right_top(), Color32::TRANSPARENT);
    mesh.colored_vertex(g.right_bottom(), Color32::from_black_alpha(150));
    mesh.colored_vertex(g.left_bottom(), Color32::from_black_alpha(150));
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(mesh);

    if item.media_type == MediaType::Video {
        theme::draw_play(&painter, thumb_rect.center(), if hovered { 24.0 } else { 18.0 }, if hovered { 190 } else { 120 });
    }

    let badge = |pos: Pos2, a: Align2, text: String, bg: Color32| {
        let galley = painter.layout_no_wrap(text, FontId::proportional(11.0), Color32::WHITE);
        let r = a.anchor_size(pos, galley.size() + Vec2::new(10.0, 4.0));
        painter.rect_filled(r, 5.0, bg);
        painter.galley(r.min + Vec2::new(5.0, 2.0), galley, Color32::WHITE);
    };
    if let Some(d) = item.duration {
        badge(thumb_rect.right_bottom() - Vec2::splat(8.0), Align2::RIGHT_BOTTOM, fmt_duration(d), Color32::from_black_alpha(170));
    }
    if let Some(b) = resolution_badge(item.height) {
        badge(thumb_rect.right_top() + Vec2::new(-8.0, 8.0), Align2::RIGHT_TOP, b.into(), p.accent.gamma_multiply(0.9));
    }
    if item.favorite {
        painter.text(thumb_rect.left_bottom() + Vec2::new(10.0, -8.0), Align2::LEFT_BOTTOM, "★", FontId::proportional(16.0), Color32::from_rgb(250, 204, 21));
    }

    // title + rating
    painter.text(
        Pos2::new(rect.left() + 10.0, thumb_rect.bottom() + 7.0),
        Align2::LEFT_TOP,
        elide(&item.title, size.x - 20.0, painter.fonts(|f| f.clone()), 13.0),
        FontId::proportional(13.0),
        p.text,
    );
    if item.rating > 0 {
        painter.text(
            Pos2::new(rect.left() + 10.0, thumb_rect.bottom() + 23.0),
            Align2::LEFT_TOP,
            "★".repeat(item.rating as usize),
            FontId::proportional(10.0),
            Color32::from_rgb(250, 204, 21),
        );
    }

    // selection checkbox (top-left)
    let cb = Rect::from_min_size(thumb_rect.min + Vec2::splat(8.0), Vec2::splat(22.0));
    let over_cb = resp.hover_pos().map(|pp| cb.contains(pp)).unwrap_or(false);
    if hovered || selected || !app.selected.is_empty() {
        painter.rect_filled(cb, 7.0, if selected { p.accent } else { Color32::from_black_alpha(150) });
        if !selected {
            painter.rect_stroke(cb, 7.0, Stroke::new(1.2, Color32::from_white_alpha(160)), egui::StrokeKind::Inside);
        } else {
            painter.text(cb.center(), Align2::CENTER_CENTER, "✓", FontId::proportional(14.0), Color32::WHITE);
        }
    }
    // border: accent when selected, lighter on hover
    let (bw, bc) = if selected { (2.0, p.accent) } else if hovered { (1.0, p.muted) } else { (1.0, p.border) };
    painter.rect_stroke(rect, 10.0, Stroke::new(bw, bc), egui::StrokeKind::Inside);
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    if resp.clicked() {
        let cmd = ui.input(|i| i.modifiers.command);
        if over_cb || cmd || !app.selected.is_empty() {
            acts.push(Act::Toggle(item.id.clone()));
        } else {
            acts.push(Act::Open(item.id.clone()));
        }
    }
    if resp.drag_started() || resp.dragged() {
        let ids: Vec<String> = if selected { app.selected.iter().cloned().collect() } else { vec![item.id.clone()] };
        resp.dnd_set_drag_payload(ids);
    }
    resp.context_menu(|ui| {
        if ui.button(if item.media_type == MediaType::Video { "▶ 再生" } else { "表示" }).clicked() {
            acts.push(Act::Open(item.id.clone()));
            ui.close_menu();
        }
        if ui.button("編集").clicked() {
            acts.push(Act::Edit(item.id.clone()));
            ui.close_menu();
        }
        if ui.button(if item.favorite { "お気に入り解除" } else { "★ お気に入り" }).clicked() {
            acts.push(Act::Favorite(item.id.clone(), !item.favorite));
            ui.close_menu();
        }
        ui.menu_button("カテゴリーへ移動", |ui| {
            if ui.button("（なし）").clicked() {
                acts.push(Act::MoveTo(vec![item.id.clone()], None));
                ui.close_menu();
            }
            for c in &app.categories {
                if ui.button(&c.name).clicked() {
                    acts.push(Act::MoveTo(vec![item.id.clone()], Some(c.id.clone())));
                    ui.close_menu();
                }
            }
        });
        ui.separator();
        if ui.button(RichText::new("削除").color(Color32::from_rgb(248, 113, 113))).clicked() {
            acts.push(Act::Delete(vec![item.id.clone()]));
            ui.close_menu();
        }
    });
}

/// Truncate `s` with an ellipsis so it fits in `width` at `size` px.
fn elide(s: &str, width: f32, fonts: egui::epaint::Fonts, size: f32) -> String {
    let fid = FontId::proportional(size);
    let w = |t: &str| fonts.layout_no_wrap(t.to_string(), fid.clone(), Color32::WHITE).size().x;
    if w(s) <= width {
        return s.to_string();
    }
    let chars: Vec<char> = s.chars().collect();
    let (mut lo, mut hi) = (0usize, chars.len());
    while lo < hi {
        let mid = (lo + hi + 1) / 2;
        let t: String = chars[..mid].iter().collect::<String>() + "…";
        if w(&t) <= width { lo = mid } else { hi = mid - 1 }
    }
    chars[..lo].iter().collect::<String>() + "…"
}

fn apply(app: &mut App, _ctx: &Context, acts: Vec<Act>) {
    for a in acts {
        match a {
            Act::Open(id) => app.open_item(&id),
            Act::Toggle(id) => {
                if !app.selected.remove(&id) {
                    app.selected.insert(id);
                }
            }
            Act::Edit(id) => {
                if let Some(m) = app.items.iter().find(|m| m.id == id) {
                    app.edit_dialog = Some(EditDialog::from_item(m));
                }
            }
            Act::Favorite(id, v) => {
                app.update_item(&id, &MediaUpdate { favorite: Some(v), ..Default::default() });
                app.reload();
            }
            Act::MoveTo(ids, cat) => {
                for id in &ids {
                    app.update_item(id, &MediaUpdate { category_id: Some(cat.clone()), ..Default::default() });
                }
                app.reload();
            }
            Act::Delete(ids) => app.delete_confirm = Some(ids),
        }
    }
}
