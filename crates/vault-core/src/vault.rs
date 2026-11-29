//! Mount detection and the 6-step lock sequence (order is a hard requirement).

use crate::paths::DEFAULT_MOUNT;
use crate::{Error, Result};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::{Command, Stdio};

/// Mounted = exists and lives on a different device than `/Volumes`.
pub fn is_mounted(mount: &Path) -> bool {
    let (Ok(m), Ok(parent)) = (std::fs::metadata(mount), std::fs::metadata("/Volumes")) else {
        return false;
    };
    m.dev() != parent.dev()
}

/// Ask macOS to mount an encrypted image; the OS shows its own password dialog.
pub fn mount_image(image: &Path) -> Result<()> {
    let st = Command::new("open")
        .arg(image)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if st.success() {
        Ok(())
    } else {
        Err(Error::Other("open failed".into()))
    }
}

pub fn unmount(mount: &Path) -> bool {
    let run = |args: &[&str]| {
        Command::new("diskutil")
            .args(args)
            .arg(mount)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    };
    run(&["unmount"]) || run(&["unmountDisk", "force"]) && !is_mounted(mount)
}

pub struct LockSteps<'a> {
    pub stop_playback: &'a mut dyn FnMut(),
    pub close_db: &'a mut dyn FnMut(),
    pub clear_cache: &'a mut dyn FnMut(),
    pub clear_recent_documents: &'a mut dyn FnMut(),
}

/// 1 stop playback, 2 close DB, 3 clear cache, 4 clear Recent Docs, 5 unmount.
/// Step 6 (show Unlock screen) is the caller's job. Returns true if unmounted.
pub fn lock(mount: &Path, steps: LockSteps<'_>) -> bool {
    (steps.stop_playback)();
    (steps.close_db)();
    (steps.clear_cache)();
    (steps.clear_recent_documents)();
    let _ = DEFAULT_MOUNT;
    unmount(mount)
}

/// Best-effort removal of macOS "recent documents" shared-file-list entries for our bundle id.
pub fn clear_recent_documents(bundle_id: &str) {
    let Some(home) = std::env::var_os("HOME") else { return };
    let dir = std::path::PathBuf::from(home)
        .join("Library/Application Support/com.apple.sharedfilelist/com.apple.LSSharedFileList.ApplicationRecentDocuments");
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        if e.file_name().to_string_lossy().to_ascii_lowercase().starts_with(&bundle_id.to_ascii_lowercase()) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}
