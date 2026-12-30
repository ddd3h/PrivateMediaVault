//! Asks before downloading libVLC, then runs the download/verify/install on a thread and
//! shows its progress. Used when a video is opened without VLC, and from Settings.

use crate::app::App;
use egui::Context;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::Duration;
use vault_player::install::{self, Progress, RELEASE};
use vault_player::Vlc;

struct Job {
    progress: Arc<Progress>,
    cancel: Arc<AtomicBool>,
    rx: Receiver<Result<std::path::PathBuf, String>>,
}

#[derive(Default)]
pub struct VlcSetup {
    /// The dialog is visible.
    open: bool,
    /// Video to open once libVLC works.
    pending_video: Option<String>,
    job: Option<Job>,
    error: Option<String>,
}

impl VlcSetup {
    /// Show the dialog; `video` is opened after a successful install.
    pub fn ask(&mut self, video: Option<String>) {
        self.open = true;
        self.error = None;
        if video.is_some() {
            self.pending_video = video;
        }
    }

    pub fn running(&self) -> bool {
        self.job.is_some()
    }

    fn start(&mut self, ctx: &Context) {
        let progress = Arc::new(Progress::default());
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = channel();
        let (p, c, ctx) = (progress.clone(), cancel.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(install::install(&RELEASE, &p, &c));
            ctx.request_repaint();
        });
        self.error = None;
        self.job = Some(Job { progress, cancel, rx });
    }
}

fn mb(bytes: u64) -> f64 {
    bytes as f64 / 1_000_000.0
}

pub fn show(app: &mut App, ctx: &Context) {
    // Finished job?
    let finished = app.vlc_setup.job.as_ref().and_then(|j| j.rx.try_recv().ok());
    if let Some(result) = finished {
        app.vlc_setup.job = None;
        match result.and_then(|_| Vlc::load()) {
            Ok(vlc) => {
                app.vlc = Ok(vlc);
                app.vlc_setup.open = false;
                app.status = "libVLC をインストールしました".into();
                if let Some(id) = app.vlc_setup.pending_video.take() {
                    app.open_item(&id);
                }
            }
            Err(e) => app.vlc_setup.error = Some(e),
        }
    }
    if !app.vlc_setup.open {
        return;
    }
    let mut open = true;
    let mut start = false;
    let mut close = false;
    egui::Window::new("libVLC のインストール")
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .default_width(460.0)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            ui.set_width((ctx.screen_rect().width() - 60.0).min(460.0));
            if let Some(job) = &app.vlc_setup.job {
                let done = job.progress.downloaded.load(Ordering::Relaxed);
                let total = job.progress.total.load(Ordering::Relaxed).max(1);
                ui.label(format!("ダウンロード中… {:.1} / {:.1} MB", mb(done), mb(total)));
                ui.add(egui::ProgressBar::new(done as f32 / total as f32).show_percentage());
                ui.label(crate::theme::muted(ui, "完了後、SHA-256 で検証してからインストールします。").size(12.0));
                if ui.button("中止").clicked() {
                    job.cancel.store(true, Ordering::Relaxed);
                }
                ctx.request_repaint_after(Duration::from_millis(200));
                return;
            }
            ui.label("動画の再生には libVLC (VLC の再生エンジン) が必要です。");
            if !RELEASE.is_published() {
                ui.label(crate::theme::muted(ui, "このバージョンでは libVLC のダウンロードを準備中です。/Applications に VLC.app をインストールしてから、アプリを再起動してください。").size(12.0));
                if ui.button("閉じる").clicked() {
                    close = true;
                }
                return;
            }
            ui.label(crate::theme::muted(
                ui,
                format!(
                    "GitHub (ddd3h/PrivateMediaVault のリリース) から libVLC {} (約 {:.0} MB) をダウンロードし、SHA-256 で検証してから次の場所にインストールします。\n~/Library/Application Support/private-media-vault/libvlc\nダウンロード以外の通信や情報の送信はしません。VLC.app をインストール済みなら不要です。",
                    RELEASE.version,
                    mb(RELEASE.size)
                ),
            ).size(12.0));
            if let Some(e) = &app.vlc_setup.error {
                ui.add_space(6.0);
                ui.colored_label(egui::Color32::from_rgb(239, 68, 68), e);
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let label = if app.vlc_setup.error.is_some() { "再試行" } else { "ダウンロードしてインストール" };
                if crate::theme::primary_button(ui, label).clicked() {
                    start = true;
                }
                if ui.button("キャンセル").clicked() {
                    close = true;
                }
            });
        });
    if start {
        app.vlc_setup.start(ctx);
    }
    if close || (!open && !app.vlc_setup.running()) {
        app.vlc_setup.open = false;
        app.vlc_setup.pending_video = None;
        app.vlc_setup.error = None;
    }
    if !open && app.vlc_setup.running() {
        // Closing the window while downloading cancels the download.
        if let Some(job) = &app.vlc_setup.job {
            job.cancel.store(true, Ordering::Relaxed);
        }
    }
}
