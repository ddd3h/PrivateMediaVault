//! Optional libVLC download for people without VLC.app. The archive comes from this
//! project's GitHub release (built by `.github/workflows/libvlc.yml`), is checked against
//! the SHA-256 pinned below before anything is extracted, and is installed under
//! Application Support. Only the download request goes out; nothing is sent.

use sha2::{Digest, Sha256};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

/// One published libVLC archive. Update all fields together from the release notes that
/// the libVLC workflow writes.
pub struct Release {
    pub version: &'static str,
    pub url: &'static str,
    /// Lowercase hex SHA-256 of the archive.
    pub sha256: &'static str,
    /// Archive size in bytes.
    pub size: u64,
}

/// The libVLC this app version installs. `sha256` stays empty until the archive is
/// published; the app then offers no download.
pub const RELEASE: Release = Release {
    version: "3.0.24",
    url: "https://github.com/ddd3h/PrivateMediaVault/releases/download/libvlc-3.0.24/libvlc-3.0.24-arm64.tar.gz",
    sha256: "",
    size: 0,
};

impl Release {
    pub fn is_published(&self) -> bool {
        self.sha256.len() == 64 && self.sha256.bytes().all(|b| b.is_ascii_hexdigit()) && self.size > 0
    }
}

/// `~/Library/Application Support/private-media-vault/libvlc`
pub fn base_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").filter(|h| !h.is_empty())?;
    Some(PathBuf::from(home).join("Library/Application Support/private-media-vault/libvlc"))
}

/// `lib/libvlc.dylib` of the pinned version, if it is installed.
pub fn installed_lib() -> Option<PathBuf> {
    let lib = base_dir()?.join(RELEASE.version).join("lib/libvlc.dylib");
    lib.is_file().then_some(lib)
}

/// Download progress shared with the UI thread.
#[derive(Default)]
pub struct Progress {
    pub downloaded: AtomicU64,
    pub total: AtomicU64,
}

/// Download, verify and install `release`. Returns the installed `lib/libvlc.dylib`.
pub fn install(release: &Release, progress: &Progress, cancel: &AtomicBool) -> Result<PathBuf, String> {
    if !release.is_published() {
        return Err("この版の libVLC はまだ公開されていません".into());
    }
    let base = base_dir().ok_or("ホームフォルダが見つかりません")?;
    install_into(release, &base, progress, cancel)
}

fn install_into(release: &Release, base: &Path, progress: &Progress, cancel: &AtomicBool) -> Result<PathBuf, String> {
    fs::create_dir_all(base).map_err(|e| format!("保存先を作れません: {e}"))?;
    let staging = base.join(format!(".staging-{}", std::process::id()));
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging).map_err(|e| format!("作業フォルダを作れません: {e}"))?;
    let result = (|| {
        let archive = staging.join("libvlc.tar.gz");
        download(release.url, &archive, release.size, progress, cancel)?;
        install_archive(&archive, release.sha256, &staging, base, release.version)
    })();
    let _ = fs::remove_dir_all(&staging);
    result
}

/// Fetch `url` into `dest` with the system curl, HTTPS only (redirects included).
/// Progress comes from the growing file; `cancel` stops curl.
pub fn download(url: &str, dest: &Path, expected_size: u64, progress: &Progress, cancel: &AtomicBool) -> Result<(), String> {
    progress.total.store(expected_size, Ordering::Relaxed);
    progress.downloaded.store(0, Ordering::Relaxed);
    let mut child = Command::new("/usr/bin/curl")
        .args(["--fail", "--location", "--silent", "--show-error"])
        .args(["--proto", "=https", "--proto-redir", "=https", "--tlsv1.2"])
        .args(["--max-filesize", &(expected_size.max(1) + 1).to_string()])
        .arg("--output")
        .arg(dest)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("curl を起動できません: {e}"))?;
    loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("中止しました".into());
        }
        let size = fs::metadata(dest).map(|m| m.len()).unwrap_or(0);
        progress.downloaded.store(size, Ordering::Relaxed);
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(_)) => {
                let mut err = String::new();
                if let Some(mut s) = child.stderr.take() {
                    let _ = s.read_to_string(&mut err);
                }
                return Err(format!("ダウンロードに失敗しました: {}", err.trim()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(e) => return Err(format!("ダウンロードに失敗しました: {e}")),
        }
    }
}

/// Lowercase hex SHA-256 of a file.
pub fn sha256_file(path: &Path) -> Result<String, String> {
    let mut f = fs::File::open(path).map_err(|e| e.to_string())?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Verify `archive`, unpack it inside `staging`, check the layout, then move it to
/// `base/<version>` and remove other installed versions. Nothing is extracted from an
/// archive whose hash does not match.
pub fn install_archive(archive: &Path, sha256: &str, staging: &Path, base: &Path, version: &str) -> Result<PathBuf, String> {
    if sha256_file(archive)? != sha256.to_ascii_lowercase() {
        return Err("ダウンロードしたファイルの検証に失敗しました (SHA-256 不一致)".into());
    }
    let unpacked = staging.join("unpacked");
    let _ = fs::remove_dir_all(&unpacked);
    fs::create_dir_all(&unpacked).map_err(|e| e.to_string())?;
    let status = Command::new("/usr/bin/tar")
        .arg("-xzf")
        .arg(archive)
        .arg("-C")
        .arg(&unpacked)
        .status()
        .map_err(|e| format!("tar を起動できません: {e}"))?;
    if !status.success() {
        return Err("アーカイブを展開できません".into());
    }
    let root = unpacked.join("libvlc");
    let ok = root.join("lib/libvlc.dylib").is_file()
        && root.join("lib/libvlccore.dylib").is_file()
        && root.join("plugins").is_dir();
    if !ok {
        return Err("libVLC のファイル構成が想定と異なります".into());
    }
    let target = base.join(version);
    if target.exists() {
        fs::remove_dir_all(&target).map_err(|e| e.to_string())?;
    }
    fs::rename(&root, &target).map_err(|e| format!("インストールに失敗しました: {e}"))?;
    // Older versions are no longer used by this app.
    if let Ok(entries) = fs::read_dir(base) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name != version && !name.starts_with('.') && entry.path().is_dir() {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }
    Ok(target.join("lib/libvlc.dylib"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_archive(dir: &Path, with_core: bool) -> (PathBuf, String) {
        let root = dir.join("src/libvlc");
        fs::create_dir_all(root.join("lib")).unwrap();
        fs::create_dir_all(root.join("plugins")).unwrap();
        fs::write(root.join("lib/libvlc.dylib"), b"vlc").unwrap();
        if with_core {
            fs::write(root.join("lib/libvlccore.dylib"), b"core").unwrap();
        }
        fs::write(root.join("plugins/libavcodec_plugin.dylib"), b"plugin").unwrap();
        let archive = dir.join("libvlc.tar.gz");
        let ok = Command::new("/usr/bin/tar").arg("-czf").arg(&archive).arg("-C").arg(dir.join("src")).arg("libvlc").status().unwrap();
        assert!(ok.success());
        let sha = sha256_file(&archive).unwrap();
        (archive, sha)
    }

    #[test]
    fn installs_verified_archive() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let (archive, sha) = make_archive(dir, true);
        let base = dir.join("base");
        let staging = dir.join("staging");
        fs::create_dir_all(&staging).unwrap();
        fs::create_dir_all(&base).unwrap();
        let lib = install_archive(&archive, &sha, &staging, &base, "3.0.24").unwrap();
        assert_eq!(lib, base.join("3.0.24/lib/libvlc.dylib"));
        assert_eq!(fs::read(&lib).unwrap(), b"vlc");
        assert!(base.join("3.0.24/plugins/libavcodec_plugin.dylib").exists());
    }

    #[test]
    fn rejects_wrong_hash_without_extracting() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let (archive, _sha) = make_archive(dir, true);
        let base = dir.join("base");
        let staging = dir.join("staging");
        fs::create_dir_all(&staging).unwrap();
        let err = install_archive(&archive, &"0".repeat(64), &staging, &base, "3.0.24").unwrap_err();
        assert!(err.contains("SHA-256"), "{err}");
        assert!(!base.join("3.0.24").exists());
        assert!(!staging.join("unpacked").exists());
    }

    #[test]
    fn rejects_unexpected_layout() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let (archive, sha) = make_archive(dir, false);
        let base = dir.join("base");
        let staging = dir.join("staging");
        fs::create_dir_all(&staging).unwrap();
        let err = install_archive(&archive, &sha, &staging, &base, "3.0.24").unwrap_err();
        assert!(err.contains("ファイル構成"), "{err}");
        assert!(!base.join("3.0.24").exists());
    }

    #[test]
    fn replaces_install_and_removes_old_versions() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let (archive, sha) = make_archive(dir, true);
        let base = dir.join("base");
        let staging = dir.join("staging");
        fs::create_dir_all(&staging).unwrap();
        fs::create_dir_all(base.join("3.0.21/lib")).unwrap();
        fs::write(base.join("3.0.21/lib/old.dylib"), b"old").unwrap();
        fs::create_dir_all(base.join("3.0.24")).unwrap();
        fs::write(base.join("3.0.24/stale.txt"), b"stale").unwrap();
        fs::write(base.join(".keep"), b"").unwrap();
        install_archive(&archive, &sha, &staging, &base, "3.0.24").unwrap();
        assert!(!base.join("3.0.21").exists());
        assert!(!base.join("3.0.24/stale.txt").exists());
        assert!(base.join("3.0.24/lib/libvlc.dylib").exists());
        assert!(base.join(".keep").exists());
    }

    #[test]
    fn unpublished_release_is_refused() {
        let published = Release { version: "x", url: "https://example.invalid/x", sha256: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", size: 1 };
        assert!(published.is_published());
        let release = Release { version: "x", url: "https://example.invalid/x", sha256: "", size: 0 };
        let err = install(&release, &Progress::default(), &AtomicBool::new(false)).unwrap_err();
        assert!(err.contains("公開されていません"), "{err}");
    }

    #[test]
    fn download_refuses_plain_http() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let r = download("http://127.0.0.1:9/x", &dir.join("x"), 10, &Progress::default(), &AtomicBool::new(false));
        assert!(r.is_err());
    }

    #[test]
    fn download_can_be_cancelled() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let r = download("https://127.0.0.1:9/x", &dir.join("x"), 10, &Progress::default(), &AtomicBool::new(true));
        assert_eq!(r.unwrap_err(), "中止しました");
    }
}
