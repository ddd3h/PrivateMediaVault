//! Long-running library operations (migration, password change). A modal blocks the UI while
//! a worker thread runs; nothing here touches the database from the UI thread.

use crate::app::App;
use crate::theme;
use crate::unlock::Format;
use egui::{Context, RichText};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};
use vault_core::legacy::{convert_library, migrate_folder_to_container, MigrationStats};
use vault_core::{Library, VaultPaths};

pub enum Outcome {
    /// New container created and filled from a v0.1.0 library.
    Migrated { lib: Library, stats: MigrationStats },
    /// v0.1.0 library copied into the already-open container.
    Imported { stats: MigrationStats },
    PasswordChanged(Library),
}

enum Msg {
    Progress(usize, usize),
    Done(Result<Outcome, String>),
}

pub struct BusyJob {
    label: String,
    rx: Receiver<Msg>,
    progress: Option<(usize, usize)>,
    /// Library to fall back to if the job fails (password change closes it first).
    fallback: Option<Library>,
}

fn spawn(
    app: &mut App,
    label: &str,
    fallback: Option<Library>,
    work: impl FnOnce(&mut dyn FnMut(usize, usize)) -> Result<Outcome, String> + Send + 'static,
) {
    let (tx, rx) = channel();
    let ctx = app.ctx.clone();
    std::thread::spawn(move || {
        let ptx = tx.clone();
        let pctx = ctx.clone();
        let result = work(&mut |d, t| {
            let _ = ptx.send(Msg::Progress(d, t));
            pctx.request_repaint();
        });
        let _ = tx.send(Msg::Done(result));
        ctx.request_repaint();
    });
    app.busy = Some(BusyJob { label: label.into(), rx, progress: None, fallback });
}

/// Create `new_path` (encrypted) and copy a v0.1.0 library into it.
pub fn start_migrate_to_new(app: &mut App, old_root: PathBuf, new_path: PathBuf, password: String, format: Format) {
    spawn(app, "新しいライブラリへ移行しています…", None, move |progress| {
        let lib = format.create(&new_path, &password)?;
        let stats = migrate_folder_to_container(&VaultPaths::new(old_root), &lib, progress)
            .map_err(|e| e.to_string())?;
        Ok(Outcome::Migrated { lib, stats })
    });
}

/// Convert the open library into a new one of `format` (the old one is left as it is).
pub fn start_convert(app: &mut App, new_path: PathBuf, password: String, format: Format) {
    if app.import_job.is_some() {
        app.status = "インポート中は変換できません".into();
        return;
    }
    let Some(src) = app.library.clone() else { return };
    spawn(app, "別の方式へ変換しています…", None, move |progress| {
        let lib = format.create(&new_path, &password)?;
        let stats = convert_library(&src, &lib, progress).map_err(|e| e.to_string())?;
        Ok(Outcome::Migrated { lib, stats })
    });
}

/// Copy a v0.1.0 library into the library that is currently open.
pub fn start_import_legacy(app: &mut App, old_root: PathBuf) {
    if app.import_job.is_some() {
        app.status = "インポート中は旧ライブラリを取り込めません".into();
        return;
    }
    let Some(lib) = app.library.clone() else { return };
    spawn(app, "旧ライブラリを取り込んでいます…", None, move |progress| {
        let stats = migrate_folder_to_container(&VaultPaths::new(old_root), &lib, progress)
            .map_err(|e| e.to_string())?;
        Ok(Outcome::Imported { stats })
    });
}

pub fn start_change_password(app: &mut App, new_password: String) {
    if app.import_job.is_some() {
        app.status = "インポート中はパスワードを変更できません".into();
        return;
    }
    let Some(lib) = app.library.clone() else { return };
    // Rekeying a single file needs it to itself: release every other handle first.
    app.lan.stop();
    app.player = None;
    if let Some(conn) = app.conn.take() {
        let _ = vault_core::db::close_connection(conn);
    }
    app.thumbs.set_library(None);
    let fallback = Some(lib.clone());
    spawn(app, if lib.is_vault() { "パスワードを変更しています…" } else { "パスワードを変更しています…(ライブラリ全体を再暗号化します)" }, fallback, move |_| {
        let conn = lib.open_connection().map_err(|e| e.to_string())?;
        let new_lib = lib.change_password(&conn, &new_password).map_err(|e| e.to_string())?;
        vault_core::db::close_connection(conn).map_err(|e| e.to_string())?;
        Ok(Outcome::PasswordChanged(new_lib))
    });
}

pub fn poll(app: &mut App, ctx: &Context) {
    let Some(job) = &mut app.busy else { return };
    let mut done = None;
    while let Ok(m) = job.rx.try_recv() {
        match m {
            Msg::Progress(d, t) => job.progress = Some((d, t)),
            Msg::Done(r) => done = Some(r),
        }
    }
    ctx.request_repaint_after(std::time::Duration::from_millis(200));
    let Some(result) = done else { return };
    let fallback = app.busy.take().and_then(|j| j.fallback);

    match result {
        Ok(Outcome::Migrated { lib, stats }) => {
            let msg = summary(&stats);
            if let Err(e) = app.open_library(lib) {
                app.unlock.error = Some(e);
            } else {
                app.status = msg;
            }
        }
        Ok(Outcome::Imported { stats }) => {
            app.status = summary(&stats);
            app.reload();
        }
        Ok(Outcome::PasswordChanged(lib)) => {
            let _ = app.open_library(lib);
            app.status = "パスワードを変更しました".into();
        }
        Err(e) => {
            app.status = format!("失敗しました: {e}");
            if let Some(lib) = fallback {
                let _ = app.open_library(lib);
                app.status = format!("失敗しました: {e}");
            } else if app.library.is_none() {
                app.unlock.error = Some(e);
            }
        }
    }
}

fn summary(s: &MigrationStats) -> String {
    let mut t = format!("{}件を移行しました", s.migrated);
    if s.skipped_existing > 0 {
        t += &format!("(登録済み {}件はスキップ)", s.skipped_existing);
    }
    if !s.missing_files.is_empty() {
        t += &format!(" / ファイルが見つからない {}件", s.missing_files.len());
    }
    t
}

pub fn show(app: &mut App, ctx: &Context) {
    let Some(job) = &app.busy else { return };
    let p = theme::palette(ctx);
    egui::Modal::new(egui::Id::new("busy")).show(ctx, |ui| {
        ui.set_width(380.0);
        ui.add_space(4.0);
        ui.label(RichText::new(&job.label).strong().size(15.0));
        ui.add_space(12.0);
        match job.progress {
            Some((d, t)) if t > 0 => {
                ui.add(egui::ProgressBar::new(d as f32 / t as f32).fill(p.accent).text(format!("{d} / {t}")));
            }
            _ => {
                ui.add(egui::ProgressBar::new(0.0).animate(true).fill(p.accent));
            }
        }
        ui.add_space(8.0);
        ui.label(theme::muted(ui, "終わるまでアプリを閉じないでください").size(12.0));
    });
}
