use crate::thumbs::Thumbs;
use crate::{busy, dialogs, home, player_view, settings_ui, theme, unlock, viewer};
use egui::Context;
use rusqlite::Connection;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use vault_core::thumbnail::{NoVideo, VideoBackend};
use vault_core::{
    db, media, migrate, search, settings::Settings, vault, Category, ImportFailure, ImportOptions,
    ImportProgress, ImportResult, Library, MediaItem, MediaUpdate, Tag, VaultPaths,
};
use vault_player::{Vlc, VlcVideoBackend};

pub const BUNDLE_ID: &str = "com.private.mediavault";
pub const PAGE: i64 = 200;

#[derive(Clone, PartialEq)]
pub enum Screen {
    Locked,
    Home,
    Player(String),
    Viewer(String),
}

pub enum ImportMsg {
    Progress(ImportProgress),
    Done(ImportResult),
    Error(String),
}

pub struct ImportJob {
    pub rx: Receiver<ImportMsg>,
    pub progress: ImportProgress,
    /// When this batch started (used for speed / remaining-time estimates).
    pub started: Instant,
    /// True when this batch was recovered after a crash / quit.
    pub resuming: bool,
    /// Files rejected before queueing (unsupported formats).
    pub initial_failures: Vec<ImportFailure>,
    /// Set by the stop button; the worker finishes cleaning up and then sends `Done`.
    pub cancel: Arc<AtomicBool>,
}

impl ImportJob {
    pub fn request_cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn cancelling(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

fn failure_summary(failures: &[ImportFailure]) -> String {
    match failures.first() {
        Some(f) => format!("{}件失敗しました（{}: {}）", failures.len(), f.filename, f.reason),
        None => "インポートするファイルがありません".into(),
    }
}

pub struct App {
    pub ctx: Context,
    /// App icon shared by the window chrome and the in-app logo.
    pub branding: theme::Branding,
    pub vlc: Result<Arc<Vlc>, String>,
    /// The open library (encrypted container or v0.1.0 folder). `None` while locked.
    pub library: Option<Library>,
    /// Where a v0.1.0 library lives (for detection / migration).
    pub legacy: VaultPaths,
    /// Legacy plain volume to unmount once a background import finishes after locking.
    pending_unmount: Option<PathBuf>,
    pub settings: Settings,
    pub screen: Screen,
    pub conn: Option<Connection>,
    pub items: Vec<MediaItem>,
    pub total: i64,
    pub categories: Vec<Category>,
    pub tags: Vec<Tag>,
    pub selected_category: Option<String>,
    pub query: String,
    pub applied_query: String,
    pub focus_search: bool,
    pub selected: HashSet<String>,
    pub thumbs: Thumbs,
    pub status: String,
    pub unlock: unlock::UnlockState,
    pub settings_ui: settings_ui::SettingsState,
    pub busy: Option<busy::BusyJob>,
    pub import_dialog: Option<dialogs::ImportDialog>,
    pub import_job: Option<ImportJob>,
    /// Failed queue entries kept for an explicit retry (e.g. external drive removed).
    pub failed_imports: usize,
    pub edit_dialog: Option<dialogs::EditDialog>,
    pub bulk_dialog: Option<dialogs::BulkDialog>,
    pub new_category: Option<String>,
    /// (category id, edited name) while renaming inline in the sidebar.
    pub rename_category: Option<(String, String)>,
    pub delete_confirm: Option<Vec<String>>,
    pub player: Option<player_view::PlayerView>,
    /// GPU YUV renderer for video; `None` when unavailable (RGBA frames drawn by egui instead).
    pub video_gl: Option<Arc<Mutex<crate::video_gl::VideoRenderer>>>,
    /// libVLC download dialog and job.
    pub vlc_setup: crate::vlc_setup::VlcSetup,
    pub viewer: viewer::ViewerState,
    pub fullscreen: bool,
    pub updater: Option<crate::updater::Updater>,
    /// Local-network HTTPS site for watching videos on a phone.
    pub lan: crate::lan::LanShare,
    menu: crate::menu::AppMenu,
    /// Switches to Latin input while a password field has focus.
    input_source: crate::input_source::InputSource,
}

/// Japanese UI font. Hiragino's file name is stored in decomposed Unicode (NFD), so a hard-coded
/// path fails to open; scan the directory instead. Never fall back to a Chinese-only face.
fn find_japanese_font() -> Option<Vec<u8>> {
    let mut candidates: Vec<std::path::PathBuf> = Vec::new();
    if let Ok(rd) = std::fs::read_dir("/System/Library/Fonts") {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            // ヒラギノ角ゴシック W3.ttc / W4.ttc (Hiragino Kaku Gothic)
            if name.starts_with('ヒ') && name.ends_with("W3.ttc") {
                candidates.insert(0, e.path());
            } else if name.starts_with('ヒ') && name.ends_with(".ttc") {
                candidates.push(e.path());
            }
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        candidates.push(format!("{home}/Library/Fonts/NotoSansJP-Regular.ttf").into());
    }
    candidates.push("/System/Library/PrivateFrameworks/FontServices.framework/Versions/A/Resources/Fonts/Subsets/Osaka.ttf".into());
    candidates.into_iter().find_map(|p| std::fs::read(p).ok())
}

fn setup_fonts(ctx: &Context) {
    let mut fonts = egui::FontDefinitions::default();
    if let Some(bytes) = find_japanese_font() {
        let mut data = egui::FontData::from_owned(bytes);
        // Same vertical placement for kana, kanji and Latin so mixed text does not jitter.
        data.tweak.y_offset_factor = 0.0;
        fonts.font_data.insert("jp".into(), Arc::new(data));
        // Japanese first: its Latin glyphs then share metrics with the kana (no mixed-font baseline drift).
        fonts.families.entry(egui::FontFamily::Proportional).or_default().insert(0, "jp".into());
        fonts.families.entry(egui::FontFamily::Monospace).or_default().push("jp".into());
    }
    ctx.set_fonts(fonts);
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, settings: Settings) -> Self {
        setup_fonts(&cc.egui_ctx);
        let (updater, update_error) = match crate::updater::Updater::new() {
            Ok(updater) => (updater, String::new()),
            Err(error) => (None, format!("自動更新を開始できませんでした: {error}")),
        };
        // Check once at launch in addition to Sparkle's hourly schedule. The bridge
        // skips this when the user has turned automatic updates off.
        if let Some(updater) = &updater {
            updater.check_at_launch();
        }
        let video_gl = cc.gl.as_ref().and_then(|gl| match crate::video_gl::VideoRenderer::new(gl) {
            Ok(r) => Some(Arc::new(Mutex::new(r))),
            Err(e) => {
                eprintln!("GPU video rendering unavailable, falling back to RGBA: {e}");
                None
            }
        });
        let mut app = Self {
            ctx: cc.egui_ctx.clone(),
            branding: theme::Branding::new(&cc.egui_ctx),
            vlc: Vlc::load(),
            library: None,
            legacy: VaultPaths::default(),
            pending_unmount: None,
            settings,
            screen: Screen::Locked,
            conn: None,
            items: vec![],
            total: 0,
            categories: vec![],
            tags: vec![],
            selected_category: None,
            query: String::new(),
            applied_query: String::new(),
            focus_search: false,
            selected: HashSet::new(),
            thumbs: Thumbs::new(&cc.egui_ctx),
            status: update_error,
            unlock: Default::default(),
            settings_ui: Default::default(),
            busy: None,
            import_dialog: None,
            import_job: None,
            failed_imports: 0,
            edit_dialog: None,
            bulk_dialog: None,
            new_category: None,
            rename_category: None,
            delete_confirm: None,
            player: None,
            video_gl,
            vlc_setup: Default::default(),
            viewer: Default::default(),
            fullscreen: false,
            updater,
            lan: Default::default(),
            menu: crate::menu::AppMenu::install(&cc.egui_ctx),
            input_source: Default::default(),
        };
        app.unlock.remembered = app.remembered_library();
        app.apply_theme(&cc.egui_ctx);
        app
    }

    pub fn apply_theme(&self, ctx: &Context) {
        let light = self.settings.get("theme").and_then(|v| v.as_str()) == Some("light");
        crate::theme::apply(ctx, light);
    }

    pub fn toggle_theme(&mut self, ctx: &Context) {
        let light = self.settings.get("theme").and_then(|v| v.as_str()) == Some("light");
        self.settings.set("theme", serde_json::json!(if light { "dark" } else { "light" }));
        let _ = self.settings.save();
        self.apply_theme(ctx);
    }

    // ---- remembered library (opt-in, off by default: the spec forbids "recent items") -------

    pub fn remember_enabled(&self) -> bool {
        self.settings.get("rememberLibrary").and_then(|v| v.as_bool()).unwrap_or(false)
    }

    pub fn set_remember(&mut self, on: bool) {
        self.settings.set("rememberLibrary", serde_json::json!(on));
        if !on {
            self.settings.set("libraryPath", serde_json::Value::Null);
            self.unlock.remembered = None;
        } else if let Some(p) = self.library.as_ref().and_then(|l| l.location()) {
            self.settings.set("libraryPath", serde_json::json!(p.to_string_lossy()));
        }
        let _ = self.settings.save();
    }

    fn remembered_library(&self) -> Option<PathBuf> {
        if !self.remember_enabled() {
            return None;
        }
        self.settings
            .get("libraryPath")
            .and_then(|v| v.as_str())
            .map(PathBuf::from)
            .filter(|p| p.exists())
    }

    // ---- unlock / lock -----------------------------------------------------

    /// True when a v0.1.0 library is mounted and ready to be used or migrated.
    pub fn legacy_available(&self) -> bool {
        vault::is_mounted(&self.legacy.mount) && self.legacy.db().exists()
    }

    /// Open a library that is already unlocked (password accepted / folder mounted).
    pub fn open_library(&mut self, lib: Library) -> Result<(), String> {
        self.lan.stop();
        let conn = lib.open_connection().map_err(|e| e.to_string())?;
        // Recovery must never run against a library that still has a live import worker:
        // it would remove the in-progress blob/temp files. A resumed import checks for
        // interrupted work only once no job is active.
        if self.import_job.is_none() {
            lib.recover(&conn).map_err(|e| e.to_string())?;
        }
        self.thumbs.set_library(Some(lib.clone()));
        self.library = Some(lib.clone());
        self.conn = Some(conn);
        self.query.clear();
        self.applied_query.clear();
        self.selected_category = None;
        self.reload();
        self.screen = Screen::Home;
        self.unlock = Default::default();
        if self.remember_enabled() {
            if let Some(p) = lib.location() {
                self.settings.set("libraryPath", serde_json::json!(p.to_string_lossy()));
                let _ = self.settings.save();
            }
        }
        self.unlock.remembered = self.remembered_library();
        if self.import_job.is_none() {
            let result = match (&self.conn, &self.library) {
                (Some(conn), Some(lib)) => Some(media::resume_imports(conn, lib)),
                _ => None,
            };
            let resumed = match result {
                Some(Ok(ids)) => ids,
                Some(Err(e)) => {
                    self.status = format!("中断したインポートを確認できません: {e}");
                    Vec::new()
                }
                None => Vec::new(),
            };
            if !resumed.is_empty() {
                let n = resumed.len();
                self.status = format!("中断したインポート {n}件を再開しています");
                self.spawn_import(resumed, true, Vec::new());
            }
        }
        self.failed_imports = self
            .conn
            .as_ref()
            .and_then(|conn| media::failed_import_count(conn).ok())
            .unwrap_or(0) as usize;
        self.lan.start(&lib);
        Ok(())
    }

    /// Open the v0.1.0 folder library as-is (after the additive in-place upgrade).
    pub fn open_legacy(&mut self) -> Result<(), String> {
        migrate::migrate(&self.legacy).map_err(|e| e.to_string())?;
        self.open_library(Library::folder(self.legacy.clone()))
    }

    /// Open any folder as a v0.1.0-style library (created if empty). Files stay unencrypted
    /// on disk, so this is meant for a folder on an encrypted volume.
    pub fn open_folder(&mut self, root: std::path::PathBuf) -> Result<(), String> {
        let paths = vault_core::paths::VaultPaths::new(root);
        migrate::migrate(&paths).map_err(|e| e.to_string())?;
        self.open_library(Library::folder(paths))
    }

    /// Exact order: stop playback, close DB, clear cache, clear Recent Docs, unmount, show Unlock.
    /// An active import keeps running in its worker thread; its progress stays at the bottom
    /// of the unlock screen with filenames masked. A legacy plain volume stays mounted until
    /// that job finishes so the import can complete.
    pub fn lock(&mut self, ctx: &Context) -> bool {
        self.player = None; // 1. stop playback
        self.viewer = Default::default();
        self.lan.stop(); // stop LAN sharing and its DB connections before closing the library
        if let Some(conn) = self.conn.take() {
            let _ = db::close_connection(conn); // 2. close DB (the import worker keeps its own)
        }
        let plain_mount = self.library.as_ref().and_then(|l| l.folder_paths()).map(|p| p.mount.clone());
        self.thumbs.set_library(None); // 3. clear cache (and let go of the UI key)
        self.library = None;
        self.items.clear();
        self.selected.clear();
        self.categories.clear();
        self.tags.clear();
        self.import_dialog = None;
        self.failed_imports = 0;
        self.edit_dialog = None;
        self.bulk_dialog = None;
        self.settings_ui = Default::default();
        self.query.clear();
        self.applied_query.clear();
        self.selected_category = None;
        vault::clear_recent_documents(BUNDLE_ID); // 4. Recent Documents
        if let Some(mount) = plain_mount.filter(|m| vault::is_mounted(m)) {
            if self.import_job.is_some() {
                self.pending_unmount = Some(mount);
            } else {
                vault::unmount(&mount); // 5. unmount (plain folder libraries only)
            }
        }
        if self.import_job.is_none() {
            self.flush_pending_unmount();
        }
        if self.fullscreen {
            self.fullscreen = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
        }
        self.unlock = unlock::UnlockState { remembered: self.remembered_library(), ..Default::default() };
        self.screen = Screen::Locked; // 6. Unlock screen
        true
    }

    fn flush_pending_unmount(&mut self) {
        let Some(pending) = self.pending_unmount.take() else { return };
        let used = self
            .library
            .as_ref()
            .and_then(|l| l.folder_paths())
            .is_some_and(|p| p.mount == pending);
        if !used && vault::is_mounted(&pending) {
            vault::unmount(&pending);
        }
    }

    // ---- data --------------------------------------------------------------

    pub fn reload(&mut self) {
        let Some(conn) = &self.conn else { return };
        let (items, total) = if self.applied_query.trim().is_empty() {
            media::list(conn, self.selected_category.as_deref(), PAGE, 0)
        } else {
            search::search(conn, &self.applied_query, PAGE, 0)
        }
        .unwrap_or_default();
        self.items = items;
        self.total = total;
        self.categories = media::list_categories(conn).unwrap_or_default();
        self.tags = media::list_tags(conn).unwrap_or_default();
        self.selected.retain(|id| self.items.iter().any(|m| &m.id == id));
    }

    pub fn load_more(&mut self) {
        let Some(conn) = &self.conn else { return };
        let offset = self.items.len() as i64;
        if offset >= self.total {
            return;
        }
        let (more, _) = if self.applied_query.trim().is_empty() {
            media::list(conn, self.selected_category.as_deref(), PAGE, offset)
        } else {
            search::search(conn, &self.applied_query, PAGE, offset)
        }
        .unwrap_or_default();
        self.items.extend(more);
    }

    pub fn update_item(&mut self, id: &str, u: &MediaUpdate) {
        if let Some(conn) = &self.conn {
            let _ = media::update(conn, id, u);
        }
    }

    pub fn delete_items(&mut self, ids: &[String]) {
        if let (Some(conn), Some(lib)) = (&self.conn, &self.library) {
            for id in ids {
                let _ = media::delete(conn, lib, id);
                self.thumbs.invalidate(id);
            }
        }
        self.selected.clear();
        self.reload();
    }

    pub fn start_import(&mut self, files: Vec<PathBuf>, opts: ImportOptions) {
        if self.import_job.is_some() {
            self.status = "インポート中です。完了までお待ちください".into();
            return;
        }
        let Some(lib) = self.library.clone() else {
            self.status = "ライブラリが開かれていません".into();
            return;
        };
        let Some(conn) = &self.conn else {
            self.status = "ライブラリが開かれていません".into();
            return;
        };
        let queued = match media::enqueue_imports(conn, &lib, &files, &opts) {
            Ok(queued) => queued,
            Err(e) => {
                self.status = format!("インポートを開始できませんでした: {e}");
                return;
            }
        };
        if queued.ids.is_empty() {
            self.status = failure_summary(&queued.failures);
            return;
        }
        self.spawn_import(queued.ids, false, queued.failures);
    }

    /// Retry entries that failed in an earlier session (possible once the cause is fixed).
    pub fn retry_failed_imports(&mut self) {
        if self.import_job.is_some() {
            self.status = "インポート中です。完了までお待ちください".into();
            return;
        }
        let Some(lib) = self.library.clone() else { return };
        let Some(conn) = &self.conn else { return };
        match media::retry_failed_imports(conn, &lib) {
            Ok(ids) if !ids.is_empty() => {
                self.failed_imports = 0;
                self.status = format!("失敗したインポート {}件を再試行しています", ids.len());
                self.spawn_import(ids, true, Vec::new());
            }
            Ok(_) => {
                self.failed_imports = 0;
                self.status = "再試行するインポートはありません".into();
            }
            Err(e) => self.status = format!("再試行できませんでした: {e}"),
        }
    }

    /// Run a durable queue batch (new import or a resumed one) on a worker thread.
    fn spawn_import(&mut self, ids: Vec<String>, resuming: bool, initial_failures: Vec<ImportFailure>) {
        let Some(lib) = self.library.clone() else { return };
        let (tx, rx) = channel();
        let vlc = self.vlc.clone().ok();
        let total = ids.len();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        std::thread::spawn(move || {
            let conn = match lib.open_connection() {
                Ok(conn) => conn,
                Err(e) => {
                    let _ = tx.send(ImportMsg::Error(e.to_string()));
                    return;
                }
            };
            let backend: Box<dyn VideoBackend> = match vlc {
                Some(v) => Box::new(VlcVideoBackend { vlc: v }),
                None => Box::new(NoVideo),
            };
            let ptx = tx.clone();
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                media::run_import_queue_cancellable(&conn, &lib, backend.as_ref(), &ids, &worker_cancel, &mut |p| {
                    let _ = ptx.send(ImportMsg::Progress(p));
                })
            }));
            let _ = db::close_connection(conn);
            match result {
                Ok(result) => {
                    let _ = tx.send(ImportMsg::Done(result));
                }
                Err(_) => {
                    let _ = tx.send(ImportMsg::Error("予期しないエラーでインポートを中断しました".into()));
                }
            }
        });
        self.import_job = Some(ImportJob {
            rx,
            progress: ImportProgress { total, ..Default::default() },
            started: Instant::now(),
            resuming,
            initial_failures,
            cancel,
        });
    }

    fn poll_import(&mut self, ctx: &Context) {
        let mut done = None;
        if let Some(job) = &mut self.import_job {
            while let Ok(msg) = job.rx.try_recv() {
                match msg {
                    ImportMsg::Progress(p) => job.progress = p,
                    ImportMsg::Done(r) => done = Some(Ok(r)),
                    ImportMsg::Error(e) => done = Some(Err(e)),
                }
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        if let Some(outcome) = done {
            let job = self.import_job.take();
            match outcome {
                Ok(mut r) => {
                    if let Some(job) = job {
                        r.failures.extend(job.initial_failures);
                    }
                    r.failed = r.failures.iter().map(|f| f.filename.clone()).collect();
                    self.status = if r.cancelled > 0 {
                        let mut s = format!("インポートを中止しました（{}件完了 / {}件中止", r.imported.len(), r.cancelled);
                        if !r.failures.is_empty() {
                            s += &format!(" / {}件失敗", r.failures.len());
                        }
                        s + "）"
                    } else if r.imported.is_empty() && r.failures.is_empty() {
                        "インポートする項目がありません".into()
                    } else if r.failures.is_empty() {
                        format!("{}件インポートしました", r.imported.len())
                    } else {
                        format!(
                            "{}件成功 / {}件失敗{}",
                            r.imported.len(),
                            r.failures.len(),
                            r.failures
                                .first()
                                .map(|f| format!("（{}: {}）", f.filename, f.reason))
                                .unwrap_or_default()
                        )
                    };
                }
                Err(e) => {
                    if let Some(conn) = &self.conn {
                        let _ = media::fail_pending_imports(conn, &e);
                    }
                    self.status = format!("インポートを開始できませんでした: {e}");
                }
            }
            self.failed_imports = self
                .conn
                .as_ref()
                .and_then(|conn| media::failed_import_count(conn).ok())
                .unwrap_or(0) as usize;
            self.flush_pending_unmount();
            self.reload();
        }
    }

    pub fn set_fullscreen(&mut self, ctx: &Context, on: bool) {
        self.fullscreen = on;
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(on));
    }

    pub fn open_item(&mut self, id: &str) {
        let Some(item) = self.items.iter().find(|m| m.id == id).cloned() else { return };
        match item.media_type {
            vault_core::MediaType::Video => {
                if self.vlc.is_err() {
                    // No libVLC yet: offer to download it, then open this video.
                    self.vlc_setup.ask(Some(id.to_string()));
                    return;
                }
                self.player = player_view::PlayerView::open(self, &item);
                if self.player.is_some() {
                    self.screen = Screen::Player(id.to_string());
                } else {
                    self.status = "動画を開けませんでした".into();
                }
            }
            vault_core::MediaType::Image => {
                self.viewer = viewer::ViewerState::default();
                self.screen = Screen::Viewer(id.to_string());
            }
        }
    }

    pub fn leave_media(&mut self, ctx: &Context) {
        self.player = None;
        self.viewer = Default::default();
        if self.fullscreen {
            self.set_fullscreen(ctx, false);
        }
        self.screen = Screen::Home;
    }

    fn save_window_bounds(&mut self, ctx: &Context) {
        if let Some(r) = ctx.input(|i| i.viewport().outer_rect) {
            self.settings.set(
                "windowBounds",
                serde_json::json!({"x": r.min.x, "y": r.min.y, "width": r.width(), "height": r.height()}),
            );
            let _ = self.settings.save();
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &Context, frame: &mut eframe::Frame) {
        self.thumbs.poll(ctx);
        self.poll_import(ctx);
        busy::poll(self, ctx);
        self.menu.set_updates_enabled(self.updater.as_ref().is_some_and(|u| u.can_check()));

        if ctx.input(|i| i.viewport().close_requested()) {
            self.save_window_bounds(ctx);
        }

        let unlocked = self.screen != Screen::Locked;
        if unlocked && ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::L)) {
            self.lock(ctx);
        }
        // Settings: menu bar item / Cmd+, / gear button in the top bar.
        for action in self.menu.actions() {
            match action {
                crate::menu::Action::Settings if unlocked => self.settings_ui.open = true,
                crate::menu::Action::CheckUpdates => {
                    if let Some(updater) = &self.updater {
                        updater.check();
                    }
                }
                _ => {}
            }
        }

        match self.screen.clone() {
            Screen::Locked => unlock::show(self, ctx),
            Screen::Home => home::show(self, ctx),
            Screen::Player(_) => player_view::show(self, ctx),
            Screen::Viewer(id) => viewer::show(self, ctx, &id),
        }
        dialogs::show_all(self, ctx);
        crate::vlc_setup::show(self, ctx);
        settings_ui::show(self, ctx);
        if self.screen == Screen::Home {
            self.lan.show_window(ctx);
        } else {
            self.lan.open = false;
        }
        busy::show(self, ctx);
        self.input_source.sync(ctx);
        if let Some(updater) = &self.updater {
            updater.set_busy(self.busy.is_some() || self.import_job.is_some());
        }
        // Playback ended (back, lock, error): wipe the last video frame from GPU memory.
        if self.player.is_none() {
            if let (Some(r), Some(gl)) = (&self.video_gl, frame.gl()) {
                r.lock().unwrap().release(gl);
            }
        }
    }

    fn on_exit(&mut self, gl: Option<&eframe::glow::Context>) {
        self.lan.stop();
        self.player = None;
        if let (Some(r), Some(gl)) = (&self.video_gl, gl) {
            r.lock().unwrap().destroy(gl);
        }
    }
}
