use crate::app::App;
use crate::unlock::{self, Format};
use crate::{busy, theme};
use egui::{Color32, Context, RichText, Stroke};
use std::path::PathBuf;
use vault_core::library::EXTENSION;
use vault_core::paths::DEFAULT_MOUNT;

#[derive(Default)]
pub struct SettingsState {
    pub open: bool,
    /// Type used by "open" / "create".
    open_format: Format,
    /// Target of "migrate to another type".
    convert_to: Format,
    pw_new: String,
    pw_confirm: String,
    pw_error: Option<String>,
    cv_pw: String,
    cv_confirm: String,
    cv_error: Option<String>,
}

enum Act {
    InstallVlc,
    OpenOther(bool),
    CreateNew,
    ChangePassword,
    Convert,
    Optimize,
    ImportLegacy,
    Remember(bool),
    Theme,
}

fn password_edit(ui: &mut egui::Ui, text: &mut String) {
    let r = ui.add(egui::TextEdit::singleline(text).password(true).desired_width(220.0));
    crate::input_source::track_password_field(&r);
}

fn section(ui: &mut egui::Ui, title: &str, body: impl FnOnce(&mut egui::Ui)) {
    let p = theme::palette(ui.ctx());
    ui.add_space(6.0);
    ui.label(RichText::new(title).size(12.0).strong().color(p.muted));
    ui.add_space(2.0);
    egui::Frame::NONE
        .fill(p.bg)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(10)
        .inner_margin(egui::Margin::same(14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            body(ui);
        });
}

pub fn show(app: &mut App, ctx: &Context) {
    if !app.settings_ui.open || app.library.is_none() || app.busy.is_some() {
        return;
    }
    let mut acts: Vec<Act> = vec![];
    let mut open = true;
    let lib = app.library.clone().unwrap();
    let current = Format::of(&lib);
    let remember = app.remember_enabled();
    let light = app.settings.get("theme").and_then(|v| v.as_str()) == Some("light");
    let max_h = (ctx.screen_rect().height() - 90.0).max(240.0);

    egui::Window::new("設定")
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .default_width(520.0)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            ui.set_width((ctx.screen_rect().width() - 60.0).min(520.0));
            egui::ScrollArea::vertical().max_height(max_h).auto_shrink([false, true]).show(ui, |ui| {
                section(ui, "いまのライブラリ", |ui| {
                    ui.label(RichText::new(current.label()).strong());
                    if let Some(p) = lib.location().or_else(|| lib.folder_paths().map(|p| p.mount.as_path())) {
                        ui.label(theme::muted(ui, p.to_string_lossy()).size(12.0));
                    }
                    if lib.is_container()
                        && ui.button("空き領域を回収").on_hover_text("削除したメディアの分だけファイルを小さくします").clicked()
                    {
                        acts.push(Act::Optimize);
                    }
                });

                section(ui, "別のライブラリを開く・作る", |ui| {
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("ファイルを開く…").clicked() {
                            acts.push(Act::OpenOther(false));
                        }
                        if ui.button("フォルダを開く…").clicked() {
                            acts.push(Act::OpenOther(true));
                        }
                    });
                    ui.add_space(8.0);
                    unlock::format_picker(ui, &mut app.settings_ui.open_format, "新規作成する種類");
                    ui.add_space(4.0);
                    if ui.button("新規作成…").clicked() {
                        acts.push(Act::CreateNew);
                    }
                });

                section(ui, "別の種類へ移行", |ui| {
                    let s = &mut app.settings_ui;
                    ui.label("いまのライブラリの中身を、選んだ種類の新しいライブラリへコピーします。元のライブラリは変更・削除しません。");
                    ui.add_space(4.0);
                    unlock::format_picker(ui, &mut s.convert_to, "移行先の種類");
                    let same = s.convert_to == current;
                    if s.convert_to.encrypted() {
                        ui.add_space(4.0);
                        egui::Grid::new("cv").num_columns(2).show(ui, |ui| {
                            ui.label("新しいパスワード");
                            password_edit(ui, &mut s.cv_pw);
                            ui.end_row();
                            ui.label("確認");
                            password_edit(ui, &mut s.cv_confirm);
                            ui.end_row();
                        });
                    }
                    if let Some(e) = &s.cv_error {
                        ui.colored_label(Color32::from_rgb(248, 113, 113), e);
                    }
                    ui.add_space(4.0);
                    ui.add_enabled_ui(!same, |ui| {
                        if ui.button("保存先を選んで移行…").clicked() {
                            acts.push(Act::Convert);
                        }
                    });
                    if same {
                        ui.label(theme::muted(ui, "いまと同じ種類です。別の種類を選んでください").size(12.0));
                    }
                });

                if lib.has_password() {
                    section(ui, "パスワード", |ui| {
                        let s = &mut app.settings_ui;
                        egui::Grid::new("pw").num_columns(2).show(ui, |ui| {
                            ui.label("新しいパスワード");
                            password_edit(ui, &mut s.pw_new);
                            ui.end_row();
                            ui.label("確認");
                            password_edit(ui, &mut s.pw_confirm);
                            ui.end_row();
                        });
                        if let Some(e) = &s.pw_error {
                            ui.colored_label(Color32::from_rgb(248, 113, 113), e);
                        }
                        ui.add_space(4.0);
                        if ui.button("パスワードを変更").clicked() {
                            acts.push(Act::ChangePassword);
                        }
                        ui.label(
                            theme::muted(
                                ui,
                                if lib.is_vault() {
                                    "鍵を包み直すだけなので、すぐ終わります"
                                } else {
                                    "ライブラリ全体を再暗号化するため、大きいと時間がかかります"
                                },
                            )
                            .size(12.0),
                        );
                    });
                }

                section(ui, "v0.1.0 からの取り込み", |ui| {
                    ui.label("旧バージョンの SecretLibrary(フォルダ形式)を、いまのライブラリへ取り込みます。");
                    ui.label(theme::muted(ui, "旧ライブラリは変更・削除しません。何度でもやり直せます。").size(12.0));
                    ui.add_space(6.0);
                    if ui.button("旧ライブラリを取り込む…").clicked() {
                        acts.push(Act::ImportLegacy);
                    }
                });

                section(ui, "一般", |ui| {
                    let mut r = remember;
                    if ui.checkbox(&mut r, "前回のライブラリの場所を記憶する").changed() {
                        acts.push(Act::Remember(r));
                    }
                    ui.label(theme::muted(ui, "オフのままだと、場所は一切保存されません(履歴を残さない設計)").size(12.0));
                    ui.add_space(6.0);
                    if ui.button(if light { "ダークテーマにする" } else { "ライトテーマにする" }).clicked() {
                        acts.push(Act::Theme);
                    }
                });
                ui.add_space(8.0);
                section(ui, "動画再生 (libVLC)", |ui| {
                    match &app.vlc {
                        Ok(vlc) => {
                            ui.label(format!("使用中: {}", vlc.source_label()));
                        }
                        Err(_) => {
                            ui.label("libVLC が見つかりません。動画は再生できません。");
                            ui.add_space(6.0);
                            if vault_player::install::RELEASE.is_published() {
                                let busy = app.vlc_setup.running();
                                if ui.add_enabled(!busy, egui::Button::new("libVLC をダウンロードしてインストール…")).clicked() {
                                    acts.push(Act::InstallVlc);
                                }
                            } else {
                                ui.label(theme::muted(ui, "/Applications に VLC.app をインストールしてから、アプリを再起動してください。").size(12.0));
                            }
                        }
                    }
                });
                ui.add_space(8.0);
                if let Some(updater) = &app.updater {
                    section(ui, "アップデート", |ui| {
                        let mut automatic = updater.automatic();
                        if ui.checkbox(&mut automatic, "新しいバージョンを自動でダウンロード・更新する").changed() {
                            updater.set_automatic(automatic);
                        }
                        ui.label(theme::muted(ui, "起動時と1時間ごとに確認し、アプリ終了時に更新します。").size(12.0));
                        if ui.add_enabled(updater.can_check(), egui::Button::new("アップデートを確認…")).clicked() {
                            updater.check();
                        }
                    });
                }
                ui.label(theme::muted(ui, format!("Private Media Vault {}", env!("CARGO_PKG_VERSION"))).size(11.0));
            });
        });

    app.settings_ui.open = open;

    for a in acts {
        match a {
            Act::Theme => app.toggle_theme(ctx),
            Act::InstallVlc => app.vlc_setup.ask(None),
            Act::Remember(on) => app.set_remember(on),
            Act::Optimize => {
                if app.import_job.is_some() {
                    app.status = "インポート中は最適化できません".into();
                } else if let Some(conn) = &app.conn {
                    app.status = match lib.optimize(conn) {
                        Ok(_) => "空き領域を回収しました".into(),
                        Err(e) => format!("失敗しました: {e}"),
                    };
                }
            }
            Act::OpenOther(folder) => match unlock::detect(folder) {
                Ok(None) => {}
                Ok(Some(found)) => {
                    if !app.lock(ctx) {
                        continue;
                    }
                    match found {
                        unlock::Found::Password(path) => app.unlock.mode = unlock::Mode::Password { path },
                        unlock::Found::Plain(dir) => {
                            if let Err(e) = app.open_folder(dir) {
                                app.unlock.error = Some(e);
                            }
                        }
                    }
                }
                Err(e) => app.status = e,
            },
            Act::CreateNew => {
                let format = app.settings_ui.open_format;
                if let Some(path) = unlock::pick_new_library(format) {
                    if !app.lock(ctx) {
                        continue;
                    }
                    unlock::begin_create(app, path, None, format);
                }
            }
            Act::Convert => {
                let s = &mut app.settings_ui;
                let format = s.convert_to;
                if format.encrypted() && s.cv_pw.chars().count() < 8 {
                    s.cv_error = Some("パスワードは8文字以上にしてください".into());
                } else if format.encrypted() && s.cv_pw != s.cv_confirm {
                    s.cv_error = Some("確認用パスワードが一致しません".into());
                } else if let Some(path) = unlock::pick_new_library(format) {
                    let s = &mut app.settings_ui;
                    let pw = std::mem::take(&mut s.cv_pw);
                    s.cv_confirm.clear();
                    s.cv_error = None;
                    s.open = false;
                    busy::start_convert(app, path, pw, format);
                }
            }
            Act::ImportLegacy => {
                if let Some(root) = pick_legacy_folder() {
                    app.settings_ui.open = false;
                    busy::start_import_legacy(app, root);
                }
            }
            Act::ChangePassword => {
                let s = &mut app.settings_ui;
                if s.pw_new.chars().count() < 8 {
                    s.pw_error = Some("パスワードは8文字以上にしてください".into());
                } else if s.pw_new != s.pw_confirm {
                    s.pw_error = Some("確認用パスワードが一致しません".into());
                } else {
                    let pw = std::mem::take(&mut s.pw_new);
                    s.pw_confirm.clear();
                    s.pw_error = None;
                    s.open = false;
                    busy::start_change_password(app, pw);
                }
            }
        }
    }
}

pub fn pick_new_library_path() -> Option<PathBuf> {
    rfd::FileDialog::new()
        .add_filter("ライブラリ", &[EXTENSION])
        .set_file_name(format!("MediaVault.{EXTENSION}"))
        .save_file()
        .map(|p| if p.extension().is_none() { p.with_extension(EXTENSION) } else { p })
}

/// Folder holding a v0.1.0 library (the one that contains vault.db).
pub fn pick_legacy_folder() -> Option<PathBuf> {
    let mut dlg = rfd::FileDialog::new().set_title("v0.1.0 のライブラリ(vault.db のあるフォルダ)を選択");
    if std::path::Path::new(DEFAULT_MOUNT).exists() {
        dlg = dlg.set_directory(DEFAULT_MOUNT);
    }
    let root = dlg.pick_folder()?;
    root.join("vault.db").exists().then_some(root)
}
