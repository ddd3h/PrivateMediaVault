//! Reads/writes v0.1.0's settings.json (internal SSD). Unknown keys are preserved.

use crate::Result;
use serde_json::{json, Map, Value};
use std::path::PathBuf;

pub fn default_settings_path() -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    home.join("Library/Application Support/private-media-vault/settings.json")
}

pub struct Settings {
    path: PathBuf,
    map: Map<String, Value>,
}

impl Settings {
    pub fn load(path: PathBuf) -> Self {
        let mut map = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();
        for (k, v) in [
            ("theme", json!("dark")),
            ("windowBounds", Value::Null),
            ("gridColumns", json!(4)),
            ("thumbnailSize", json!("medium")),
        ] {
            map.entry(k).or_insert(v);
        }
        Self { path, map }
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.map.get(key)
    }

    pub fn set(&mut self, key: &str, value: Value) {
        self.map.insert(key.to_string(), value);
    }

    pub fn save(&self) -> Result<()> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&self.path, serde_json::to_string_pretty(&self.map)?)?;
        Ok(())
    }
}
