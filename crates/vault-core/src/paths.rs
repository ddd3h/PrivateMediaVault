use std::path::{Path, PathBuf};

pub const VOLUME_NAME: &str = "SecretLibrary";
pub const DEFAULT_MOUNT: &str = "/Volumes/SecretLibrary";

/// Layout of the encrypted volume. Identical to v0.1.0.
#[derive(Debug, Clone)]
pub struct VaultPaths {
    pub mount: PathBuf,
}

impl Default for VaultPaths {
    fn default() -> Self {
        Self::new(DEFAULT_MOUNT)
    }
}

impl VaultPaths {
    pub fn new(mount: impl Into<PathBuf>) -> Self {
        Self { mount: mount.into() }
    }
    pub fn db(&self) -> PathBuf {
        self.mount.join("vault.db")
    }
    pub fn db_backup(&self) -> PathBuf {
        self.mount.join("vault.db.v0.1.0.bak")
    }
    pub fn media_dir(&self) -> PathBuf {
        self.mount.join("media")
    }
    pub fn thumbnails_dir(&self) -> PathBuf {
        self.mount.join("thumbnails")
    }
    pub fn thumbnail_for(&self, id: &str) -> PathBuf {
        self.thumbnails_dir().join(format!("{id}.jpg"))
    }
    pub fn contains(&self, p: &Path) -> bool {
        p.starts_with(&self.mount)
    }
}
