//! Private Media Vault core: DB, migration, search, import, vault lock.
//! GUI-independent. No logging, no network, no history by design.

pub mod db;
pub mod error;
pub mod legacy;
pub mod library;
pub mod media;
pub mod migrate;
pub mod paths;
pub mod search;
pub mod settings;
pub mod thumbnail;
pub mod types;
pub mod vault;
pub mod vaultdir;

pub use error::{Error, Result};
pub use library::Library;
pub use paths::VaultPaths;
pub use types::*;
