use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MediaType {
    Video,
    Image,
}

impl MediaType {
    pub fn as_str(self) -> &'static str {
        match self {
            MediaType::Video => "video",
            MediaType::Image => "image",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "video" => Some(Self::Video),
            "image" => Some(Self::Image),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaItem {
    pub id: String,
    pub title: String,
    pub original_filename: String,
    pub file_path: String,
    pub media_type: MediaType,
    pub mime_type: String,
    pub file_size: i64,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub duration: Option<f64>,
    pub thumbnail_path: Option<String>,
    pub category_id: Option<String>,
    pub memo: Option<String>,
    pub favorite: bool,
    pub rating: i64,
    pub captured_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Category {
    pub id: String,
    pub name: String,
    pub parent_id: Option<String>,
    pub sort_order: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Tag {
    pub id: String,
    pub name: String,
    pub usage_count: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ImportOptions {
    pub title: Option<String>,
    pub category_id: Option<String>,
    pub tags: Vec<String>,
    pub memo: Option<String>,
    pub favorite: bool,
    pub rating: i64,
    pub captured_at: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct ImportProgress {
    pub current: usize,
    pub total: usize,
    pub filename: String,
}

#[derive(Debug, Clone)]
pub struct ImportFailure {
    pub filename: String,
    pub reason: String,
}

#[derive(Debug, Clone, Default)]
pub struct ImportResult {
    pub imported: Vec<String>,
    pub failed: Vec<String>,
    /// Same entries as `failed`, plus the reason shown in the status bar.
    pub failures: Vec<ImportFailure>,
    /// Entries dropped from the queue because the user stopped the import.
    pub cancelled: usize,
}

/// Items accepted into the durable import queue, plus files rejected before queueing.
#[derive(Debug, Clone, Default)]
pub struct QueuedImports {
    pub ids: Vec<String>,
    pub failures: Vec<ImportFailure>,
}

#[derive(Debug, Clone, Default)]
pub struct MediaUpdate {
    pub title: Option<String>,
    /// `Some(None)` clears the category.
    pub category_id: Option<Option<String>>,
    pub memo: Option<Option<String>>,
    pub favorite: Option<bool>,
    pub rating: Option<i64>,
    pub captured_at: Option<Option<String>>,
}
