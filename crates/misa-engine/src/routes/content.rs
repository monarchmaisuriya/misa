use oasgen::OaSchema;

use chrono::{DateTime, Utc};
use misa_audio::core::device::DeviceType;
use misa_db::Speaker;

use serde::{Deserialize, Serialize};

#[derive(OaSchema, Serialize, Deserialize, Debug, Clone)]
#[serde(tag = "type", content = "content")]
pub enum ContentItem {
    OCR(OCRContent),
    Audio(AudioContent),
    /// @deprecated Use Vision for text, Input for events
    UI(UiContent),
    /// User input actions (clicks, keystrokes, clipboard)
    Input(InputContent),
    /// Persistent memory: fact, preference, decision, insight
    Memory(MemoryContent),
}

#[derive(OaSchema, Serialize, Deserialize, Debug, Clone)]
pub struct MemoryContent {
    pub id: i64,
    pub content: String,
    pub source: String,
    pub source_context: Option<serde_json::Value>,
    pub tags: Vec<String>,
    pub importance: f64,
    pub created_at: String,
    pub updated_at: String,
}

/// Why a moment is in the answer.
#[derive(OaSchema, Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum MatchedBy {
    Words,
    Meaning,
    Both,
}

#[derive(OaSchema, Serialize, Deserialize, Debug, Clone)]
pub struct OCRContent {
    pub frame_id: i64,
    pub text: String,
    pub timestamp: DateTime<Utc>,
    pub file_path: String,
    pub offset_index: i64,
    pub app_name: String,
    pub window_name: String,
    pub tags: Vec<String>,
    pub frame: Option<String>,
    pub frame_name: Option<String>,
    pub browser_url: Option<String>,
    pub focused: Option<bool>,
    pub device_name: String,
    /// Origin of `text`. `"accessibility"` (OS-native tree, primary path) or
    /// `"ocr"` (fallback for terminals, canvas apps, weak a11y). `None` for
    /// legacy rows captured before the field was tracked. The variant is
    /// historically called OCR but most captures are accessibility-derived
    /// — read this field to know which path produced the text.
    pub text_source: Option<String>,
    /// Present when search by meaning took part.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched_by: Option<MatchedBy>,
    /// The part of the text whose meaning is near the question.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched_text: Option<String>,
}

#[derive(OaSchema, Serialize, Deserialize, Debug, Clone)]
pub struct AudioContent {
    pub chunk_id: i64,
    pub transcription: String,
    /// Convenience alias for generic clients and agents that read `text` on
    /// every content row. Same value as `transcription`.
    pub text: String,
    pub timestamp: DateTime<Utc>,
    pub file_path: String,
    pub offset_index: i64,
    pub tags: Vec<String>,
    pub device_name: String,
    pub device_type: DeviceType,
    pub speaker: Option<Speaker>,
    pub speaker_label: Option<String>,
    pub speaker_source: Option<String>,
    pub speaker_confidence: Option<f64>,
    pub speaker_provisional: bool,
    pub start_time: Option<f64>,
    pub end_time: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub meeting_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Present when search by meaning took part.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched_by: Option<MatchedBy>,
    /// The part of the text whose meaning is near the question.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched_text: Option<String>,
}

#[derive(OaSchema, Serialize, Deserialize, Debug, Clone)]
pub struct UiContent {
    pub id: i64,
    pub text: String,
    pub timestamp: DateTime<Utc>,
    pub app_name: String,
    pub window_name: String,
    pub initial_traversal_at: Option<DateTime<Utc>>,
    pub file_path: String,
    pub offset_index: i64,
    pub frame_name: Option<String>,
    pub browser_url: Option<String>,
}

/// User input event content (clicks, keystrokes, clipboard, etc.)
#[derive(OaSchema, Serialize, Deserialize, Debug, Clone)]
pub struct InputContent {
    pub id: i64,
    pub timestamp: DateTime<Utc>,
    pub event_type: String,
    pub app_name: Option<String>,
    pub window_title: Option<String>,
    pub browser_url: Option<String>,
    /// Text content for text/clipboard events
    pub text_content: Option<String>,
    /// Position for mouse events
    pub x: Option<i32>,
    pub y: Option<i32>,
    /// Key code for keyboard events
    pub key_code: Option<u16>,
    /// Modifier keys (shift, ctrl, alt, etc.)
    pub modifiers: Option<u8>,
    /// Element context from accessibility APIs
    pub element_role: Option<String>,
    pub element_name: Option<String>,
    /// Frame the event triggered (linked by frame_linker)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frame_id: Option<i64>,
}

// Response structs
#[derive(Serialize, Deserialize)]
pub struct PaginatedResponse<T> {
    pub data: Vec<T>,
    pub pagination: PaginationInfo,
}

#[derive(Serialize, OaSchema, Deserialize, Clone)]
pub struct PaginationInfo {
    pub limit: u32,
    pub offset: u32,
    pub total: i64,
}
