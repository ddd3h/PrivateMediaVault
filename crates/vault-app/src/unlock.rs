use crate::app::App;
use crate::settings_ui::{pick_legacy_folder, pick_new_library_path};
use crate::{busy, theme};
use egui::{Align, CentralPanel, Color32, Context, Key, Layout, RichText, Stroke, Vec2};
use std::path::PathBuf;
use vault_core::library::EXTENSION;
use vault_core::{vault, Library};

/// How a library is stored.
#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// v0.1.0 layout: a plain folder (media files + vault.db). Not encrypted.
    Plain,
    /// One encrypted `.pmvault` file.
    #[default]
    File,
    /// Encrypted folder: one encrypted file per media (big libraries, incremental backups).
    Folder,
}

impl Format {
    pub const ALL: [Format; 3] = [Format::Plain, Format::File, Format::Folder];

    pub fn label(self) -> &'static str {
        match self {
            Format::Plain => "初期形式(暗号化なしのフォルダ)",
            Format::File => "1つにまとめる(暗号化・1ファイル)",
            Format::Folder => "分散させる(暗号化・ファイルごと)",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Format::Plain => "v0.1.0 と同じ形式。中身は暗号化されないので、暗号化ボリューム上で使ってください",
            Format::File => "持ち運びやすく、ファイル名も大きさも隠れます。数百GBの規模には不向きです",
            Format::Folder => "数百GB向き。差分バックアップが効きます。ファイル数と大きさは外から見えます",
        }
    }

    pub fn encrypted(self) -> bool {
        self != Format::Plain
    }

    pub fn of(lib: &Library) -> Format {
        if lib.is_vault() {
            Format::Folder
        } else if lib.is_container() {
            Format::File
        } else {
            Format::Plain
        }
    }

    pub fn create(self, path: &std::path::Path, password: &str) -> Result<Library, String> {
        match self {
            Format::Plain => Library::create_plain(path),
            Format::File => Library::create_container(path, password),
            Format::Folder => Library::create_vault(path, password),
        }
        .map_err(|e| e.to_string())
    }
}

#[derive(Default, Clone)]
pub enum Mode {
    #[default]
    Choose,
    /// Pick the type of a new library (optionally filled from a v0.1.0 folder).
    NewType { migrate_from: Option<PathBuf> },
    /// Ask for the password of an existing library file.
    Password { path: PathBuf },
    /// Set a password for a new library; optionally fill it from a v0.1.0 folder.
    Create { path: PathBuf, migrate_from: Option<PathBuf>, format: Format },
}

#[derive(Default)]
pub struct UnlockState {
    pub mode: Mode,
    pub password: String,
    pub confirm: String,
    pub error: Option<String>,
    /// Format chosen for the next new library.
    pub format: Format,
    /// Library remembered from last time (only when the user opted in).
    pub remembered: Option<PathBuf>,
}

const WIDTH: f32 = 340.0;
const MIN_PASSWORD: usize = 8;

fn danger() -> Color32 {
    Color32::from_rgb(248, 113, 113)
}

fn big_button(ui: &mut egui::Ui, text: &str, primary: bool) -> egui::Response {
    let p = theme::palette(ui.ctx());
    let label = RichText::new(text).size(15.0).strong();
    let b = if primary {
        egui::Button::new(label.color(Color32::WHITE)).fill(p.accent).stroke(Stroke::NONE)
    } else {
        egui::Button::new(label)
    };
    ui.add_sized([WIDTH, 42.0], b)
}

pub fn show(app: &mut App, ctx: &Context) {
    // Keep the mount state of a v0.1.0 volume fresh while this screen is up.
    ctx.request_repaint_after(std::time::Duration::from_secs(1));
    let p = theme::palette(ctx);

    // An import started before locking keeps running; show its progress at the bottom
    // without revealing the current file name on the lock screen.
    if app.import_job.is_some() {
        egui::TopBottomPanel::bottom("locked_import_bar")
            .frame(theme::panel_frame(ctx).inner_margin(egui::Margin::symmetric(14, 7)))
            .show(ctx, |ui| {
                crate::home::import_status(app, ui, true);
            });
    }

    CentralPanel::default().frame(theme::central_frame(ctx)).show(ctx, |ui| {
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space((ui.available_height() * 0.5 - 260.0).max(24.0));
                egui::Frame::NONE
                    .fill(p.surface)
                    .stroke(Stroke::new(1.0, p.border))
                    .corner_radius(20)
                    .inner_margin(egui::Margin::symmetric(40, 34))
                    .shadow(egui::epaint::Shadow { offset: [0, 16], blur: 48, spread: 0, color: Color32::from_black_alpha(120) })
                    .show(ui, |ui| {
                        ui.set_width(WIDTH);
                        ui.with_layout(Layout::top_down(Align::Center), |ui| {
                            app.branding.show(ui, 72.0);
                            ui.add_space(14.0);
                            ui.label(RichText::new("Private Media Vault").size(22.0).strong());
                            ui.add_space(18.0);
                            match app.unlock.mode.clone() {
                                Mode::Choose => choose(app, ui),
                                Mode::NewType { migrate_from } => new_type(app, ui, migrate_from),
                                Mode::Password { path } => password(app, ui, &path),
                                Mode::Create { path, migrate_from, format } => create(app, ui, &path, migrate_from, format),
                            }
                            if let Some(e) = &app.unlock.error {
                                ui.add_space(10.0);
                                ui.colored_label(danger(), e);
                            }
                        });
                    });
                if let Err(e) = &app.vlc {
                    ui.add_space(14.0);
                    let msg = if vault_player::install::RELEASE.is_published() {
                        format!("動画再生は無効: {e}。動画を開くと libVLC をダウンロードできます。")
                    } else {
                        format!("動画再生は無効: {e}")
                    };
                    ui.label(RichText::new(msg).color(Color32::from_rgb(250, 204, 21)).size(12.0));
                }
            });
        });
    });
}

fn file_name(p: &std::path::Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn choose(app: &mut App, ui: &mut egui::Ui) {
    let p = theme::palette(ui.ctx());
    ui.label(theme::muted(ui, "ライブラリを開いてください"));
    ui.add_space(14.0);

    if let Some(path) = app.unlock.remembered.clone() {
        if big_button(ui, &format!("前回のライブラリを開く  ({})", file_name(&path)), true).clicked() {
            app.unlock.mode = Mode::Password { path };
        }
        ui.add_space(8.0);
    }
    let first_is_primary = app.unlock.remembered.is_none();
    if big_button(ui, "ライブラリファイルを開く…", first_is_primary).clicked() {
        if let Err(e) = open_auto(app, false) {
            app.unlock.error = Some(e);
        }
    }
    ui.add_space(8.0);
    if big_button(ui, "ライブラリフォルダを開く…", false).clicked() {
        if let Err(e) = open_auto(app, true) {
            app.unlock.error = Some(e);
        }
    }
    ui.add_space(8.0);
    if big_button(ui, "新規作成…", false).clicked() {
        app.unlock.mode = Mode::NewType { migrate_from: None };
        app.unlock.error = None;
    }

    // ---- v0.1.0 users -------------------------------------------------------------------
    ui.add_space(22.0);
    ui.separator();
    ui.add_space(12.0);
    ui.label(RichText::new("v0.1.0 をお使いだった方へ").size(13.0).strong());
    ui.add_space(6.0);
    if app.legacy_available() {
        egui::Frame::NONE
            .fill(p.accent.gamma_multiply(0.14))
            .stroke(Stroke::new(1.0, p.accent.gamma_multiply(0.6)))
            .corner_radius(10)
            .inner_margin(egui::Margin::same(12))
            .show(ui, |ui| {
                ui.set_width(WIDTH - 24.0);
                ui.label(RichText::new("旧ライブラリ(SecretLibrary)を検出しました").strong());
                ui.label(theme::muted(ui, "移行先の種類は、次の画面で選べます。旧データは消しません。").size(12.0));
                ui.add_space(8.0);
                if big_button(ui, "新形式へ移行…(おすすめ)", true).clicked() {
                    app.unlock.mode = Mode::NewType { migrate_from: Some(app.legacy.mount.clone()) };
                    app.unlock.error = None;
                }
                ui.add_space(6.0);
                if big_button(ui, "従来形式のまま開く", false).clicked() {
                    if let Err(e) = app.open_legacy() {
                        app.unlock.error = Some(e);
                    }
                }
            });
    } else {
        ui.label(theme::muted(ui, "旧ライブラリのボリュームをマウントすると、ここから移行できます。").size(12.0));
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if ui.button("ボリュームイメージを選択…").clicked() {
                if let Some(f) = rfd::FileDialog::new()
                    .add_filter("Disk image", &["dmg", "sparseimage", "sparsebundle", "img"])
                    .pick_file()
                {
                    if let Err(e) = vault::mount_image(&f) {
                        app.unlock.error = Some(e.to_string());
                    }
                }
            }
            if ui.button("フォルダを選ぶ…").on_hover_text("vault.db のあるフォルダ").clicked() {
                match pick_legacy_folder() {
                    Some(root) => {
                        app.unlock.mode = Mode::NewType { migrate_from: Some(root) };
                        app.unlock.error = None;
                    }
                    None => app.unlock.error = Some("vault.db が見つかりませんでした".into()),
                }
            }
        });
    }
}

/// Three-way choice of library type.
pub fn format_picker(ui: &mut egui::Ui, f: &mut Format, title: &str) {
    if !title.is_empty() {
        ui.label(theme::muted(ui, title).size(12.0));
    }
    for opt in Format::ALL {
        ui.radio_value(f, opt, opt.label());
    }
    ui.label(theme::muted(ui, f.hint()).size(11.0));
}

/// Open an existing library; its type is detected from what is chosen. `folder` picks a folder
/// (encrypted folder or plain), otherwise a `.pmvault` file. Encrypted ones go to the password
/// screen; plain ones open at once.
pub fn open_auto(app: &mut App, folder: bool) -> Result<(), String> {
    match detect(folder)? {
        Some(Found::Password(path)) => {
            let remembered = app.unlock.remembered.clone();
            app.unlock = UnlockState { mode: Mode::Password { path }, remembered, ..Default::default() };
            Ok(())
        }
        Some(Found::Plain(dir)) => app.open_folder(dir),
        None => Ok(()),
    }
}

pub enum Found {
    Password(PathBuf),
    Plain(PathBuf),
}

/// Show the picker and tell what the choice is. `Ok(None)` = cancelled.
pub fn detect(folder: bool) -> Result<Option<Found>, String> {
    if !folder {
        return Ok(rfd::FileDialog::new().add_filter("ライブラリ", &[EXTENSION]).pick_file().map(Found::Password));
    }
    let Some(dir) = rfd::FileDialog::new().set_title("ライブラリのフォルダを選択").pick_folder() else {
        return Ok(None);
    };
    if dir.join(vault_core::vaultdir::KEY_FILE).is_file() {
        Ok(Some(Found::Password(dir)))
    } else if dir.join("vault.db").is_file() {
        Ok(Some(Found::Plain(dir)))
    } else {
        Err("ライブラリが見つかりませんでした(vault.pmv か vault.db のあるフォルダを選んでください)".into())
    }
}

fn new_type(app: &mut App, ui: &mut egui::Ui, migrate_from: Option<PathBuf>) {
    ui.label(RichText::new(if migrate_from.is_some() { "移行先の種類" } else { "新規ライブラリの種類" }).strong());
    ui.add_space(10.0);
    format_picker(ui, &mut app.unlock.format, "");
    ui.add_space(12.0);
    if big_button(ui, "保存先を選ぶ…", true).clicked() {
        let format = app.unlock.format;
        if let Some(path) = pick_new_library(format) {
            begin_create(app, path, migrate_from, format);
        }
    }
    back_button(app, ui);
}

pub fn pick_new_library(format: Format) -> Option<PathBuf> {
    match format {
        Format::File => pick_new_library_path(),
        Format::Folder => rfd::FileDialog::new().set_title("新しい暗号化フォルダ(空のフォルダ)を選択").pick_folder(),
        Format::Plain => rfd::FileDialog::new().set_title("ライブラリを置くフォルダを選択").pick_folder(),
    }
}

/// Start creating a library at `path`: encrypted ones first ask for a password; plain ones need none.
pub fn begin_create(app: &mut App, path: PathBuf, migrate_from: Option<PathBuf>, format: Format) {
    app.unlock.error = None;
    if format.encrypted() {
        app.unlock.mode = Mode::Create { path, migrate_from, format };
        return;
    }
    match migrate_from {
        Some(old) => busy::start_migrate_to_new(app, old, path, String::new(), format),
        None => {
            if let Err(e) = format.create(&path, "").and_then(|l| app.open_library(l)) {
                app.unlock.error = Some(e);
            }
        }
    }
}

/// Password input. The bool is true on the frame the user pressed Enter in it.
fn password_field(ui: &mut egui::Ui, text: &mut String, hint: &str, focus: bool) -> (egui::Response, bool) {
    let r = ui.add_sized(
        [WIDTH, 38.0],
        egui::TextEdit::singleline(text).password(true).hint_text(hint).margin(Vec2::new(12.0, 9.0)),
    );
    // Enter makes the field give up focus. Read that before taking focus back below,
    // otherwise `lost_focus()` is already false again and Enter is never seen.
    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    if focus && !enter && ui.memory(|m| m.focused().is_none()) {
        r.request_focus();
    }
    crate::input_source::track_password_field(&r);
    (r, enter)
}

fn back_button(app: &mut App, ui: &mut egui::Ui) {
    ui.add_space(8.0);
    if theme::ghost_button(ui, "← 戻る").clicked() {
        app.unlock = UnlockState { remembered: app.unlock.remembered.clone(), ..Default::default() };
    }
}

/// Open either kind of encrypted library: a folder is an encrypted-folder library.
fn open_any(path: &std::path::Path, pw: &str) -> Result<Library, String> {
    if path.is_dir() { Library::open_vault(path, pw) } else { Library::open_container(path, pw) }.map_err(|e| e.to_string())
}

fn password(app: &mut App, ui: &mut egui::Ui, path: &std::path::Path) {
    ui.label(RichText::new(file_name(path)).strong());
    ui.label(theme::muted(ui, "パスワードを入力してください").size(12.0));
    ui.add_space(12.0);
    let (_, enter) = password_field(ui, &mut app.unlock.password, "パスワード", true);
    ui.add_space(10.0);
    if big_button(ui, "アンロック", true).clicked() || enter {
        let pw = std::mem::take(&mut app.unlock.password);
        match open_any(path, &pw).and_then(|lib| app.open_library(lib)) {
            Ok(()) => {}
            Err(e) => app.unlock.error = Some(e),
        }
    }
    back_button(app, ui);
}

fn create(app: &mut App, ui: &mut egui::Ui, path: &std::path::Path, migrate_from: Option<PathBuf>, format: Format) {
    ui.label(RichText::new(file_name(path)).strong());
    ui.label(theme::muted(ui, if migrate_from.is_some() { "移行先の新しいライブラリのパスワードを決めます" } else { "新しいライブラリのパスワードを決めます" }).size(12.0));
    ui.add_space(12.0);
    let _ = password_field(ui, &mut app.unlock.password, &format!("パスワード({MIN_PASSWORD}文字以上)"), true);
    ui.add_space(6.0);
    let (_, enter) = password_field(ui, &mut app.unlock.confirm, "もう一度入力", false);
    ui.add_space(6.0);
    ui.label(RichText::new("パスワードを忘れると、データは復元できません。").color(Color32::from_rgb(250, 204, 21)).size(12.0));
    ui.add_space(10.0);
    let label = if migrate_from.is_some() { "作成して移行を開始" } else { "ライブラリを作成" };
    if big_button(ui, label, true).clicked() || enter {
        let u = &mut app.unlock;
        if u.password.chars().count() < MIN_PASSWORD {
            u.error = Some(format!("パスワードは{MIN_PASSWORD}文字以上にしてください"));
        } else if u.password != u.confirm {
            u.error = Some("確認用パスワードが一致しません".into());
        } else {
            let pw = std::mem::take(&mut u.password);
            u.confirm.clear();
            u.error = None;
            match migrate_from {
                Some(old) => busy::start_migrate_to_new(app, old, path.to_path_buf(), pw, format),
                None => match format.create(path, &pw).and_then(|l| app.open_library(l)) {
                    Ok(()) => {}
                    Err(e) => app.unlock.error = Some(e),
                },
            }
        }
    }
    back_button(app, ui);
}
