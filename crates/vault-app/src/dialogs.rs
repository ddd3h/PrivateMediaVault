use crate::app::App;
use crate::util::split_tags;
use egui::Context;
use std::path::PathBuf;
use vault_core::{media, thumbnail, ImportOptions, MediaItem, MediaUpdate};

#[derive(Default)]
pub struct ImportDialog {
    pub files: Vec<PathBuf>,
    pub tags: String,
    pub memo: String,
    pub category: Option<String>,
    pub favorite: bool,
    pub rating: i64,
}

impl ImportDialog {
    /// Adds a file, or every supported media file under a folder.
    pub fn add_path(&mut self, p: PathBuf) {
        let found = if p.is_dir() {
            media::collect_media_files(&p)
        } else if thumbnail::classify(&p).is_some() {
            vec![p]
        } else {
            vec![]
        };
        for f in found {
            if !self.files.contains(&f) {
                self.files.push(f);
            }
        }
    }
}

pub struct EditDialog {
    pub id: String,
    pub title: String,
    pub memo: String,
    pub tags: String,
    pub category: Option<String>,
    pub favorite: bool,
    pub rating: i64,
    pub captured_at: String,
}

impl EditDialog {
    pub fn from_item(m: &MediaItem) -> Self {
        Self {
            id: m.id.clone(),
            title: m.title.clone(),
            memo: m.memo.clone().unwrap_or_default(),
            tags: m.tags.join(", "),
            category: m.category_id.clone(),
            favorite: m.favorite,
            rating: m.rating,
            captured_at: m.captured_at.clone().unwrap_or_default(),
        }
    }
}

#[derive(Default)]
pub struct BulkDialog {
    pub add_tags: String,
    pub set_category: bool,
    pub category: Option<String>,
    pub set_rating: bool,
    pub rating: i64,
}

fn rating_ui(ui: &mut egui::Ui, rating: &mut i64) {
    ui.horizontal(|ui| {
        for n in 1..=5 {
            if ui.selectable_label(*rating >= n, if *rating >= n { "★" } else { "☆" }).clicked() {
                *rating = if *rating == n { 0 } else { n };
            }
        }
    });
}

fn category_combo(ui: &mut egui::Ui, id: &str, sel: &mut Option<String>, cats: &[vault_core::Category]) {
    let label = sel
        .as_ref()
        .and_then(|s| cats.iter().find(|c| &c.id == s))
        .map(|c| c.name.clone())
        .unwrap_or_else(|| "（なし）".into());
    egui::ComboBox::from_id_salt(id).selected_text(label).show_ui(ui, |ui| {
        ui.selectable_value(sel, None, "（なし）");
        for c in cats {
            ui.selectable_value(sel, Some(c.id.clone()), &c.name);
        }
    });
}

pub fn show_all(app: &mut App, ctx: &Context) {
    import_dialog(app, ctx);
    edit_dialog(app, ctx);
    bulk_dialog(app, ctx);
    delete_confirm(app, ctx);
}

fn import_dialog(app: &mut App, ctx: &Context) {
    let Some(mut dlg) = app.import_dialog.take() else { return };
    let cats = app.categories.clone();
    let mut open = true;
    let mut start = false;
    egui::Window::new("インポート").open(&mut open).collapsible(false).default_width(520.0).show(ctx, |ui| {
        ui.horizontal_wrapped(|ui| {
            if ui.button("ファイルを追加…").clicked() {
                if let Some(fs) = rfd::FileDialog::new()
                    .add_filter("メディア", &["mp4", "mov", "mkv", "avi", "webm", "m4v", "flv", "wmv", "jpg", "jpeg", "png", "gif", "webp", "heic", "bmp", "tiff", "tif"])
                    .pick_files()
                {
                    for f in fs {
                        dlg.add_path(f);
                    }
                }
            }
            if ui.button("フォルダを追加…").clicked() {
                if let Some(d) = rfd::FileDialog::new().pick_folder() {
                    dlg.add_path(d);
                }
            }
            ui.weak("（Finder からドロップも可）");
        });
        ui.separator();
        egui::ScrollArea::vertical().max_height((ctx.screen_rect().height() - 430.0).clamp(40.0, 160.0)).show(ui, |ui| {
            if dlg.files.is_empty() {
                ui.weak("ファイルが選択されていません");
            }
            for f in &dlg.files {
                ui.label(f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
            }
        });
        ui.label(format!("{} 件", dlg.files.len()));
        ui.separator();
        egui::Grid::new("imp-opts").num_columns(2).show(ui, |ui| {
            ui.label("タグ");
            ui.text_edit_singleline(&mut dlg.tags);
            ui.end_row();
            ui.label("カテゴリ");
            category_combo(ui, "imp-cat", &mut dlg.category, &cats);
            ui.end_row();
            ui.label("評価");
            rating_ui(ui, &mut dlg.rating);
            ui.end_row();
            ui.label("お気に入り");
            ui.checkbox(&mut dlg.favorite, "");
            ui.end_row();
            ui.label("メモ");
            ui.text_edit_singleline(&mut dlg.memo);
            ui.end_row();
        });
        ui.add_space(8.0);
        ui.add_enabled_ui(!dlg.files.is_empty() && app.import_job.is_none(), |ui| {
            if ui.button("インポート開始").clicked() {
                start = true;
            }
        });
    });
    if start {
        let opts = ImportOptions {
            tags: split_tags(&dlg.tags),
            category_id: dlg.category.clone(),
            memo: (!dlg.memo.trim().is_empty()).then(|| dlg.memo.clone()),
            favorite: dlg.favorite,
            rating: dlg.rating,
            ..Default::default()
        };
        app.start_import(std::mem::take(&mut dlg.files), opts);
    } else if open {
        app.import_dialog = Some(dlg);
    }
}

fn edit_dialog(app: &mut App, ctx: &Context) {
    let Some(mut dlg) = app.edit_dialog.take() else { return };
    let cats = app.categories.clone();
    let mut open = true;
    let mut save = false;
    egui::Window::new("メディアを編集").open(&mut open).collapsible(false).default_width(420.0).show(ctx, |ui| {
        egui::Grid::new("edit").num_columns(2).show(ui, |ui| {
            ui.label("タイトル");
            ui.text_edit_singleline(&mut dlg.title);
            ui.end_row();
            ui.label("カテゴリ");
            category_combo(ui, "edit-cat", &mut dlg.category, &cats);
            ui.end_row();
            ui.label("タグ");
            ui.text_edit_singleline(&mut dlg.tags);
            ui.end_row();
            ui.label("評価");
            rating_ui(ui, &mut dlg.rating);
            ui.end_row();
            ui.label("お気に入り");
            ui.checkbox(&mut dlg.favorite, "");
            ui.end_row();
            ui.label("撮影日");
            ui.text_edit_singleline(&mut dlg.captured_at);
            ui.end_row();
            ui.label("メモ");
            ui.text_edit_multiline(&mut dlg.memo);
            ui.end_row();
        });
        if ui.button("保存").clicked() {
            save = true;
        }
    });
    if save {
        let non_empty = |s: &str| (!s.trim().is_empty()).then(|| s.trim().to_string());
        app.update_item(
            &dlg.id,
            &MediaUpdate {
                title: Some(dlg.title.clone()).filter(|t| !t.trim().is_empty()),
                category_id: Some(dlg.category.clone()),
                memo: Some(non_empty(&dlg.memo)),
                favorite: Some(dlg.favorite),
                rating: Some(dlg.rating),
                captured_at: Some(non_empty(&dlg.captured_at)),
            },
        );
        if let Some(conn) = &app.conn {
            let _ = media::update_tags(conn, &dlg.id, &split_tags(&dlg.tags));
        }
        app.reload();
    } else if open {
        app.edit_dialog = Some(dlg);
    }
}

fn bulk_dialog(app: &mut App, ctx: &Context) {
    let Some(mut dlg) = app.bulk_dialog.take() else { return };
    let cats = app.categories.clone();
    let mut open = true;
    let mut apply = false;
    egui::Window::new(format!("{}件を一括編集", app.selected.len()))
        .open(&mut open)
        .collapsible(false)
        .show(ctx, |ui| {
            egui::Grid::new("bulk").num_columns(2).show(ui, |ui| {
                ui.label("タグを追加");
                ui.text_edit_singleline(&mut dlg.add_tags);
                ui.end_row();
                ui.checkbox(&mut dlg.set_category, "カテゴリを変更");
                ui.add_enabled_ui(dlg.set_category, |ui| category_combo(ui, "bulk-cat", &mut dlg.category, &cats));
                ui.end_row();
                ui.checkbox(&mut dlg.set_rating, "評価を変更");
                ui.add_enabled_ui(dlg.set_rating, |ui| rating_ui(ui, &mut dlg.rating));
                ui.end_row();
            });
            if ui.button("適用").clicked() {
                apply = true;
            }
        });
    if apply {
        let ids: Vec<String> = app.selected.iter().cloned().collect();
        let add = split_tags(&dlg.add_tags);
        if let Some(conn) = &app.conn {
            for id in &ids {
                if !add.is_empty() {
                    let _ = media::append_tags(conn, id, &add);
                }
                let u = MediaUpdate {
                    category_id: dlg.set_category.then(|| dlg.category.clone()),
                    rating: dlg.set_rating.then_some(dlg.rating),
                    ..Default::default()
                };
                let _ = media::update(conn, id, &u);
            }
        }
        app.reload();
    } else if open {
        app.bulk_dialog = Some(dlg);
    }
}

fn delete_confirm(app: &mut App, ctx: &Context) {
    let Some(ids) = app.delete_confirm.clone() else { return };
    let mut keep = true;
    egui::Window::new("削除の確認").collapsible(false).resizable(false).show(ctx, |ui| {
        ui.label(format!("{}件を完全に削除します。元に戻せません。", ids.len()));
        ui.horizontal(|ui| {
            if ui.button("削除").clicked() {
                app.delete_items(&ids);
                keep = false;
            }
            if ui.button("キャンセル").clicked() {
                keep = false;
            }
        });
    });
    if !keep {
        app.delete_confirm = None;
    }
}
