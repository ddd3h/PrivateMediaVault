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

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ImportPhase {
    /// Reading the source and writing/encrypting it into the library.
    #[default]
    Storing,
    /// The data is stored; thumbnail and database rows are being finished.
    Finishing,
}

#[derive(Debug, Clone, Default)]
pub struct ImportProgress {
    /// 1-based position of the file being processed within the batch.
    pub current: usize,
    /// Number of files in this batch.
    pub total: usize,
    /// Files finished so far (imported or failed).
    pub done: usize,
    /// Files that failed so far.
    pub failed: usize,
    pub filename: String,
    /// Bytes of the current file written so far.
    pub file_done: u64,
    /// Size of the current file (0 when unknown).
    pub file_size: u64,
    /// Bytes finished across the batch (processed files + current file).
    pub batch_done: u64,
    /// Total size of the batch (0 when unknown).
    pub batch_total: u64,
    pub phase: ImportPhase,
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
