use axum::{
    extract::{Query, State},
    http::StatusCode,
    response::Json as JsonResponse,
};

use misa_time::{DateTime, Utc};
use misa_db::{ContentType, DatabaseManager, SearchResult};

use futures::future::try_join;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::json;
use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
    str::FromStr,
    sync::Arc,
    time::Duration,
};
use tokio::time::timeout;
use tracing::{debug, error, warn};

use crate::server::AppState;

use super::content::{
    AudioContent, ContentItem, InputContent, MatchedBy, MemoryContent, OCRContent, PaginationInfo,
    UiContent,
};

mod combined;

// Update the SearchQuery struct
#[derive(Deserialize)]
pub(crate) struct SearchQuery {
    q: Option<String>,
    #[serde(flatten)]
    pagination: PaginationQuery,
    #[serde(default)]
    content_type: ContentType,
    #[serde(
        default,
        deserialize_with = "super::time::deserialize_flexible_datetime_option"
    )]
    start_time: Option<DateTime<Utc>>,
    #[serde(
        default,
        deserialize_with = "super::time::deserialize_flexible_datetime_option"
    )]
    end_time: Option<DateTime<Utc>>,
    #[serde(default)]
    app_name: Option<String>,
    #[serde(default)]
    window_name: Option<String>,
    #[serde(default)]
    frame_name: Option<String>,
    #[serde(default, deserialize_with = "deserialize_flexible_bool")]
    include_frames: bool,
    #[serde(default)]
    min_length: Option<usize>,
    #[serde(default)]
    max_length: Option<usize>,
    #[serde(
        deserialize_with = "from_comma_separated_array",
        default = "default_speaker_ids"
    )]
    speaker_ids: Option<Vec<i64>>,
    #[serde(default, deserialize_with = "deserialize_flexible_bool_option")]
    focused: Option<bool>,
    /// Restrict accessibility hits to elements visually present on the
    /// captured frame. The AX tree captures off-screen text (terminal
    /// scroll buffers, scrolled-off IDE editor lines) — passing
    /// `on_screen=true` filters those out so search hits match what the
    /// user could actually see. Only meaningful for content_type=accessibility
    /// (or all). Default: omitted = match everything.
    #[serde(default, deserialize_with = "deserialize_flexible_bool_option")]
    on_screen: Option<bool>,
    #[serde(default)]
    browser_url: Option<String>,
    /// Filter audio transcriptions by speaker name (case-insensitive partial match)
    #[serde(default)]
    speaker_name: Option<String>,
    /// Truncate each result's text/transcription to this many characters using middle-truncation.
    /// When set, long content is replaced with first half + "...(truncated N chars)..." + last half.
    #[serde(default)]
    max_content_length: Option<usize>,
    /// Filter results by device name (e.g., "MacBook Pro")
    #[serde(default)]
    device_name: Option<String>,
    /// Filter results by machine identifier (UUID)
    #[serde(default)]
    machine_id: Option<String>,
    /// Restrict results to items carrying ALL of these tags. Comma-separated,
    /// e.g. `tags=person:ada,project:atlas`. Tags span one string namespace
    /// across three stores: screen + audio (junction tags written via
    /// `POST /tags/:type/:id`) and memories (their JSON `tags`, filtered when
    /// `content_type=memory`). Input and accessibility have no tags and return
    /// nothing when this is set. Omit for no tag filtering.
    #[serde(default, deserialize_with = "from_comma_separated_string_array")]
    tags: Option<Vec<String>>,
}

#[derive(Deserialize)]
pub(crate) struct PaginationQuery {
    #[serde(default = "default_limit")]
    #[serde(deserialize_with = "deserialize_number_from_string")]
    limit: u32,
    #[serde(default)]
    #[serde(deserialize_with = "deserialize_number_from_string")]
    offset: u32,
}

pub(crate) fn deserialize_number_from_string<'de, D>(deserializer: D) -> Result<u32, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let s: String = serde::Deserialize::deserialize(deserializer)?;
    s.parse().map_err(serde::de::Error::custom)
}

/// Accept `true|false|1|0|yes|no|on|off` (case-insensitive) and empty as false.
/// `serde_urlencoded`'s default bool parser only accepts literal `true`/`false`,
/// so clients sending `?flag=1` or `?flag=` get a cryptic 400. Be forgiving.
fn deserialize_flexible_bool<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let s: String = serde::Deserialize::deserialize(deserializer)?;
    parse_flexible_bool(&s).map_err(serde::de::Error::custom)
}

/// Same but for `Option<bool>` — empty string deserializes to `None` so a
/// dangling `?focused=` doesn't flip filtering on.
fn deserialize_flexible_bool_option<'de, D>(deserializer: D) -> Result<Option<bool>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let s: Option<String> = serde::Deserialize::deserialize(deserializer)?;
    match s {
        None => Ok(None),
        Some(s) if s.is_empty() => Ok(None),
        Some(s) => parse_flexible_bool(&s)
            .map(Some)
            .map_err(serde::de::Error::custom),
    }
}

fn parse_flexible_bool(s: &str) -> Result<bool, String> {
    match s.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Ok(true),
        "false" | "0" | "no" | "off" | "" => Ok(false),
        other => Err(format!(
            "expected one of true/false/1/0/yes/no/on/off, got `{}`",
            other
        )),
    }
}

#[derive(Serialize, Deserialize, Clone)]
pub struct SearchResponse {
    pub data: Vec<ContentItem>,
    pub pagination: PaginationInfo,
    /// Present when screen moments or call transcripts matched but are not in
    /// `data`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left_out: Option<LeftOut>,
    /// Present when search by meaning is on but could not cover everything.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meaning_note: Option<String>,
}

/// Matches that are not in an answer, so a reader never takes a page for the
/// whole record.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct LeftOut {
    pub screen: usize,
    pub audio: usize,
    pub message: String,
}

impl LeftOut {
    /// `None` when nothing is missing.
    fn new(screen: usize, audio: usize) -> Option<Self> {
        let part = |count: usize, one: &str| match count {
            0 => None,
            1 => Some(format!("1 more {one}")),
            n => Some(format!("{n} more {one}s")),
        };
        let parts: Vec<String> = [part(screen, "screen moment"), part(audio, "call transcript")]
            .into_iter()
            .flatten()
            .collect();
        (!parts.is_empty()).then(|| Self {
            screen,
            audio,
            message: format!(
                "Not shown: {}. To read them, ask for a shorter time range, a higher limit, or only screen or only audio.",
                parts.join(" and ")
            ),
        })
    }
}

/// Middle-truncate a string to at most `max_chars` characters.
/// Keeps the first half and last half, inserting a marker in between.
/// Safe on UTF-8 char boundaries.
pub fn truncate_middle(text: &str, max_chars: usize) -> String {
    let char_count = text.chars().count();
    if char_count <= max_chars {
        return text.to_string();
    }
    let removed = char_count - max_chars;
    let keep_start = max_chars / 2;
    let keep_end = max_chars - keep_start;
    let start: String = text.chars().take(keep_start).collect();
    let end: String = text.chars().skip(char_count - keep_end).collect();
    format!("{}...(truncated {} chars)...{}", start, removed, end)
}

/// Case-insensitive check for whether an app row should be filtered out
/// because it belongs to misa itself.
pub fn is_misa_app(app_name: &str) -> bool {
    app_name.to_lowercase().contains("misa")
}

/// Convert a `SearchResult` row into the public `ContentItem` shape used by
/// the HTTP `/search` response, applying optional middle-truncation to the
/// text-bearing fields.
pub fn search_result_to_content_item(
    result: &SearchResult,
    max_content_length: Option<usize>,
) -> ContentItem {
    let truncate = |text: String| -> String {
        match max_content_length {
            Some(max) => truncate_middle(&text, max),
            None => text,
        }
    };
    match result {
        SearchResult::OCR(ocr) => ContentItem::OCR(OCRContent {
            frame_id: ocr.frame_id,
            text: truncate(ocr.ocr_text.clone()),
            timestamp: ocr.timestamp,
            file_path: ocr.file_path.clone(),
            offset_index: ocr.offset_index,
            app_name: ocr.app_name.clone(),
            window_name: ocr.window_name.clone(),
            tags: ocr.tags.clone(),
            frame_name: Some(ocr.frame_name.clone()),
            browser_url: ocr.browser_url.clone(),
            focused: ocr.focused,
            device_name: ocr.device_name.clone(),
            text_source: ocr.text_source.clone(),
            matched_by: None,
            matched_text: None,
        }),
        SearchResult::Audio(audio) => {
            let transcription = truncate(audio.transcription.clone());
            ContentItem::Audio(AudioContent {
                chunk_id: audio.audio_chunk_id,
                transcription: transcription.clone(),
                text: transcription,
                timestamp: audio.timestamp,
                file_path: audio.file_path.clone(),
                offset_index: audio.offset_index,
                tags: audio.tags.clone(),
                device_name: audio.device_name.clone(),
                device_type: audio.device_type.clone().into(),
                speaker: audio.speaker.clone(),
                speaker_label: audio.speaker_label.clone(),
                speaker_source: audio.speaker_source.clone(),
                speaker_confidence: audio.speaker_confidence,
                speaker_provisional: audio.speaker_provisional,
                start_time: audio.start_time,
                end_time: audio.end_time,
                source: audio.source.clone(),
                meeting_id: audio.meeting_id,
                provider: audio.provider.clone(),
                model: audio.model.clone(),
                matched_by: None,
                matched_text: None,
            })
        }
        SearchResult::UI(ui) => ContentItem::UI(UiContent {
            id: ui.id,
            text: truncate(ui.text.clone()),
            timestamp: ui.timestamp,
            app_name: ui.app_name.clone(),
            window_name: ui.window_name.clone(),
            initial_traversal_at: ui.initial_traversal_at,
            file_path: ui.file_path.clone(),
            offset_index: ui.offset_index,
            frame_name: ui.frame_name.clone(),
            browser_url: ui.browser_url.clone(),
        }),
        SearchResult::Input(input) => ContentItem::Input(InputContent {
            id: input.id,
            timestamp: input.timestamp,
            event_type: input.event_type.to_string(),
            app_name: input.app_name.clone(),
            window_title: input.window_title.clone(),
            browser_url: input.browser_url.clone(),
            text_content: input.text_content.clone().map(truncate),
            x: input.x,
            y: input.y,
            key_code: input.key_code,
            modifiers: input.modifiers,
            element_role: input.element.as_ref().and_then(|e| e.role.clone()),
            element_name: input.element.as_ref().and_then(|e| e.name.clone()),
            frame_id: input.frame_id,
        }),
        SearchResult::Memory(m) => ContentItem::Memory(MemoryContent {
            id: m.id,
            content: truncate(m.content.clone()),
            source: m.source.clone(),
            source_context: m
                .source_context
                .as_ref()
                .and_then(|s| serde_json::from_str(s).ok()),
            tags: m
                .tags
                .as_ref()
                .and_then(|t| serde_json::from_str(t).ok())
                .unwrap_or_default(),
            importance: m.importance,
            created_at: m.created_at.clone(),
            updated_at: m.updated_at.clone(),
        }),
    }
}

/// Compute a cache key for a search query by hashing its parameters
pub(crate) fn compute_search_cache_key(query: &SearchQuery) -> u64 {
    let mut hasher = DefaultHasher::new();
    query.q.hash(&mut hasher);
    query.pagination.limit.hash(&mut hasher);
    query.pagination.offset.hash(&mut hasher);
    format!("{:?}", query.content_type).hash(&mut hasher);
    query.start_time.map(|t| t.timestamp()).hash(&mut hasher);
    query.end_time.map(|t| t.timestamp()).hash(&mut hasher);
    query.app_name.hash(&mut hasher);
    query.window_name.hash(&mut hasher);
    query.frame_name.hash(&mut hasher);
    query.min_length.hash(&mut hasher);
    query.max_length.hash(&mut hasher);
    query.speaker_ids.hash(&mut hasher);
    query.focused.hash(&mut hasher);
    // on_screen changes the result set materially — must be in the
    // cache key so a cached "no filter" response can't be returned for
    // an "on_screen=true" query (and vice-versa).
    query.on_screen.hash(&mut hasher);
    query.browser_url.hash(&mut hasher);
    query.speaker_name.hash(&mut hasher);
    query.max_content_length.hash(&mut hasher);
    query.device_name.hash(&mut hasher);
    query.machine_id.hash(&mut hasher);
    // Tags change the result set materially — must be in the cache key so a
    // cached untagged response can't be served for a tag-filtered query.
    query.tags.hash(&mut hasher);
    hasher.finish()
}

// Update the search function
pub(crate) async fn search(
    Query(query): Query<SearchQuery>,
    State(state): State<Arc<AppState>>,
) -> Result<JsonResponse<SearchResponse>, (StatusCode, JsonResponse<serde_json::Value>)> {
    debug!(
        "received search request: query='{}', content_type={:?}, limit={}, offset={}, start_time={:?}, end_time={:?}, app_name={:?}, window_name={:?}, min_length={:?}, max_length={:?}, speaker_ids={:?}, frame_name={:?}, browser_url={:?}, focused={:?}",
        query.q.as_deref().unwrap_or(""),
        query.content_type,
        query.pagination.limit,
        query.pagination.offset,
        query.start_time,
        query.end_time,
        query.app_name,
        query.window_name,
        query.min_length,
        query.max_length,
        query.speaker_ids,
        query.frame_name,
        query.browser_url,
        query.focused,
    );
    run_search(&state, query).await.map(JsonResponse)
}

/// The moments Ask hands to the notes runner: the same combined search as
/// `/search`, text only. Never logs the question.
pub(crate) async fn search_for_question(
    state: &AppState,
    question: &str,
    limit: u32,
) -> Result<SearchResponse, (StatusCode, JsonResponse<serde_json::Value>)> {
    let query = SearchQuery {
        q: Some(question.to_string()),
        pagination: PaginationQuery { limit, offset: 0 },
        content_type: ContentType::All,
        start_time: None,
        end_time: None,
        app_name: None,
        window_name: None,
        frame_name: None,
        include_frames: false,
        min_length: None,
        max_length: None,
        speaker_ids: None,
        focused: None,
        on_screen: None,
        browser_url: None,
        speaker_name: None,
        max_content_length: None,
        device_name: None,
        machine_id: None,
        tags: None,
    };
    run_search(state, query).await
}

const TIMELINE_MAX_LIMIT: u32 = 200;

#[derive(Deserialize, Debug, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum TimelineContentType {
    Screen,
    Audio,
}

#[derive(Deserialize)]
pub(crate) struct TimelineQuery {
    #[serde(deserialize_with = "super::time::deserialize_flexible_datetime")]
    start_time: DateTime<Utc>,
    #[serde(deserialize_with = "super::time::deserialize_flexible_datetime")]
    end_time: DateTime<Utc>,
    #[serde(default)]
    app_name: Option<String>,
    #[serde(default)]
    content_type: Option<TimelineContentType>,
    #[serde(default = "default_limit")]
    limit: u32,
    #[serde(default)]
    offset: u32,
}

impl TimelineQuery {
    fn into_search_query(self) -> SearchQuery {
        SearchQuery {
            q: None,
            pagination: PaginationQuery {
                limit: self.limit.min(TIMELINE_MAX_LIMIT),
                offset: self.offset,
            },
            content_type: match self.content_type {
                None => ContentType::All,
                Some(TimelineContentType::Screen) => ContentType::OCR,
                Some(TimelineContentType::Audio) => ContentType::Audio,
            },
            start_time: Some(self.start_time),
            end_time: Some(self.end_time),
            app_name: self.app_name,
            window_name: None,
            frame_name: None,
            include_frames: false,
            min_length: None,
            max_length: None,
            speaker_ids: None,
            focused: None,
            on_screen: None,
            browser_url: None,
            speaker_name: None,
            max_content_length: None,
            device_name: None,
            machine_id: None,
            tags: None,
        }
    }
}
pub(crate) async fn timeline(
    Query(query): Query<TimelineQuery>,
    State(state): State<Arc<AppState>>,
) -> Result<JsonResponse<SearchResponse>, (StatusCode, JsonResponse<serde_json::Value>)> {
    run_search(&state, query.into_search_query())
        .await
        .map(JsonResponse)
}

/// What a search found, before Misa's own windows are hidden.
struct Found {
    /// The rows of one page.
    rows: Vec<FoundRow>,
    /// Every match, on this page or not.
    total: usize,
    /// How many of `total` are calls.
    audio_total: usize,
    note: Option<String>,
}

struct FoundRow {
    result: SearchResult,
    /// `None` when only words were searched.
    matched: Option<Match>,
}

struct Match {
    by: MatchedBy,
    /// The text near the question, for a match by meaning.
    passage: Option<String>,
}

fn content_item(row: FoundRow, max_content_length: Option<usize>) -> ContentItem {
    let mut item = search_result_to_content_item(&row.result, max_content_length);
    if let Some(Match { by, passage }) = row.matched {
        let passage = passage.map(|text| match max_content_length {
            Some(max) => truncate_middle(&text, max),
            None => text,
        });
        match &mut item {
            ContentItem::OCR(screen) => {
                screen.matched_by = Some(by);
                screen.matched_text = passage;
            }
            ContentItem::Audio(call) => {
                call.matched_by = Some(by);
                call.matched_text = passage;
            }
            _ => {}
        }
    }
    item
}

async fn words_only(db: &DatabaseManager, query: &SearchQuery) -> Result<Found, sqlx::Error> {
    let (results, total) = try_join(
        find_by_words(db, query, query.pagination.limit, query.pagination.offset),
        count_by_words(db, query, query.content_type.clone()),
    )
    .await?;
    let audio_shown = results
        .iter()
        .filter(|r| matches!(r, SearchResult::Audio(_)))
        .count();

    // How many calls matched. A mixed search has one total for both kinds, so
    // its calls are counted on their own, and only when the page is not
    // everything.
    let audio_total = match query.content_type {
        ContentType::Audio => total,
        ContentType::All
            if total > results.len()
                && query.focused.is_none()
                && query.browser_url.is_none()
                && misa_db::mixed_search_includes_audio(
                    query.app_name.as_deref(),
                    query.window_name.as_deref(),
                    query.frame_name.as_deref(),
                ) =>
        {
            count_by_words(db, query, ContentType::Audio).await?
        }
        _ => audio_shown,
    };
    let rows = results
        .into_iter()
        .map(|result| FoundRow { result, matched: None })
        .collect();
    Ok(Found { rows, total, audio_total, note: None })
}

async fn find_by_words(
    db: &DatabaseManager,
    query: &SearchQuery,
    limit: u32,
    offset: u32,
) -> Result<Vec<SearchResult>, sqlx::Error> {
    db.search_with_tags(
        query.q.as_deref().unwrap_or(""),
        query.content_type.clone(),
        limit,
        offset,
        query.start_time,
        query.end_time,
        query.app_name.as_deref(),
        query.window_name.as_deref(),
        query.min_length,
        query.max_length,
        query.speaker_ids.clone(),
        query.frame_name.as_deref(),
        query.browser_url.as_deref(),
        query.focused,
        query.speaker_name.as_deref(),
        query.device_name.as_deref(),
        query.machine_id.as_deref(),
        query.on_screen,
        query.tags.as_deref().unwrap_or(&[]),
    )
    .await
}

/// How many moments of `kind` match the words and filters of `query`.
async fn count_by_words(
    db: &DatabaseManager,
    query: &SearchQuery,
    kind: ContentType,
) -> Result<usize, sqlx::Error> {
    db.count_search_results_with_tags(
        query.q.as_deref().unwrap_or(""),
        kind,
        query.start_time,
        query.end_time,
        query.app_name.as_deref(),
        query.window_name.as_deref(),
        query.min_length,
        query.max_length,
        query.speaker_ids.clone(),
        query.frame_name.as_deref(),
        query.browser_url.as_deref(),
        query.focused,
        query.speaker_name.as_deref(),
        query.on_screen,
        query.tags.as_deref().unwrap_or(&[]),
    )
    .await
}

/// Screenshots never leave Misa through the API; agents get text only.
const PICTURES_REFUSED: &str =
    "pictures are not available through the API; search returns text only";

async fn run_search(
    state: &AppState,
    query: SearchQuery,
) -> Result<SearchResponse, (StatusCode, JsonResponse<serde_json::Value>)> {

    if query.include_frames {
        return Err((
            StatusCode::BAD_REQUEST,
            JsonResponse(json!({ "error": PICTURES_REFUSED })),
        ));
    }

    let meaning = combined::meaning_search_for(state, &query);
    // The setting can change while the program runs, and changes the answer.
    let cache_key = compute_search_cache_key(&query) ^ u64::from(meaning.is_some());
    if let Some(cached) = state.search_cache.get(&cache_key).await {
        debug!("search cache hit for key {}", cache_key);
        return Ok((*cached).clone());
    }

    let found = timeout(Duration::from_secs(30), async {
        match meaning {
            Some(meaning) => combined::search(state, meaning, &query).await,
            None => words_only(&state.db, &query).await,
        }
    })
    .await
    .map_err(|_| {
        warn!("search query timed out after 30s");
        (
            StatusCode::REQUEST_TIMEOUT,
            JsonResponse(json!({"error": "search query timed out after 30s — try a narrower time range or add filters"})),
        )
    })?
    .map_err(|e| {
        error!("failed to perform search operations: {}", e);
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            JsonResponse(json!({"error": format!("failed to perform search operations: {}", e)})),
        )
    })?;
    let Found { rows, total, audio_total, note: meaning_note } = found;

    // Rows this page holds, counted before Misa's own windows are hidden, so
    // hidden rows are not reported as left out.
    let audio_shown = rows
        .iter()
        .filter(|row| matches!(row.result, SearchResult::Audio(_)))
        .count();
    let screen_shown = rows.len() - audio_shown;
    let left_out = match query.content_type {
        ContentType::Input | ContentType::Memory => None,
        _ => LeftOut::new(
            total
                .saturating_sub(audio_total)
                .saturating_sub(screen_shown),
            audio_total.saturating_sub(audio_shown),
        ),
    };

    let content_items: Vec<ContentItem> = rows
        .into_iter()
        // Filter out misa results at display time
        .filter(|row| match &row.result {
            SearchResult::OCR(ocr) => !is_misa_app(&ocr.app_name),
            SearchResult::Audio(_) => true, // Audio doesn't have app_name
            SearchResult::UI(ui) => !is_misa_app(&ui.app_name),
            SearchResult::Input(input) => input
                .app_name
                .as_ref()
                .is_none_or(|app| !is_misa_app(app)),
            SearchResult::Memory(_) => true,
        })
        .map(|row| content_item(row, query.max_content_length))
        .collect();

    debug!("search completed: found {} results", total);

    let response = SearchResponse {
        data: content_items,
        pagination: PaginationInfo {
            limit: query.pagination.limit,
            offset: query.pagination.offset,
            total: total as i64,
        },
        left_out,
        meaning_note,
    };

    // An answer with a note is a gap that can close at any moment.
    if response.meaning_note.is_none() {
        state
            .search_cache
            .insert(cache_key, Arc::new(response.clone()))
            .await;
    }

    Ok(response)
}

// Helper functions
pub(crate) fn default_limit() -> u32 {
    20
}

pub(crate) fn default_speaker_ids() -> Option<Vec<i64>> {
    None
}

pub(crate) fn from_comma_separated_array<'de, D>(
    deserializer: D,
) -> Result<Option<Vec<i64>>, D::Error>
where
    D: Deserializer<'de>,
{
    let s = Option::<String>::deserialize(deserializer).unwrap_or(None);
    let s = match s {
        None => return Ok(None),
        Some(s) => s,
    };
    s.split(',')
        .map(|i| i64::from_str(i).map_err(serde::de::Error::custom))
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
}

/// Split a comma-separated `tags` query param into a trimmed, non-empty list.
/// `?tags=person:ada,project:atlas` → `["person:ada", "project:atlas"]`.
/// Returns `None` when the param is absent or contains only blanks, so a
/// dangling `?tags=` doesn't switch tag filtering on.
pub(crate) fn from_comma_separated_string_array<'de, D>(
    deserializer: D,
) -> Result<Option<Vec<String>>, D::Error>
where
    D: Deserializer<'de>,
{
    let s = Option::<String>::deserialize(deserializer).unwrap_or(None);
    let s = match s {
        None => return Ok(None),
        Some(s) => s,
    };
    let tags: Vec<String> = s
        .split(',')
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(String::from)
        .collect();
    Ok((!tags.is_empty()).then_some(tags))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_screen_answer_has_no_picture_field() {
        let result = SearchResult::OCR(misa_db::OCRResult {
            frame_id: 1,
            frame_name: "frame".into(),
            ocr_text: "text".into(),
            text_json: String::new(),
            timestamp: Utc::now(),
            file_path: "/tmp/video.mp4".into(),
            offset_index: 0,
            app_name: "App".into(),
            ocr_engine: String::new(),
            window_name: "Window".into(),
            tags: vec![],
            browser_url: None,
            focused: None,
            device_name: "monitor".into(),
            text_source: None,
        });
        let item = serde_json::to_value(search_result_to_content_item(&result, None)).unwrap();
        assert!(item["content"].get("frame").is_none(), "{item}");
        assert_eq!(item["content"]["text"], "text");
    }

    fn timeline_query(limit: u32, content_type: Option<TimelineContentType>) -> TimelineQuery {
        TimelineQuery {
            start_time: Utc::now() - misa_time::Duration::hours(1),
            end_time: Utc::now(),
            app_name: Some("Zoom".to_string()),
            content_type,
            limit,
            offset: 40,
        }
    }

    #[test]
    fn timeline_query_caps_limit_and_maps_content_type() {
        let query = timeline_query(500, Some(TimelineContentType::Screen)).into_search_query();
        assert_eq!(query.pagination.limit, TIMELINE_MAX_LIMIT);
        assert_eq!(query.pagination.offset, 40);
        assert_eq!(query.content_type, ContentType::OCR);
        assert_eq!(query.q, None);
        assert_eq!(query.app_name.as_deref(), Some("Zoom"));
        assert!(query.start_time.is_some() && query.end_time.is_some());

        let query = timeline_query(20, Some(TimelineContentType::Audio)).into_search_query();
        assert_eq!(query.pagination.limit, 20);
        assert_eq!(query.content_type, ContentType::Audio);

        let query = timeline_query(20, None).into_search_query();
        assert_eq!(query.content_type, ContentType::All);
    }

    #[test]
    fn flexible_bool_accepts_common_truthy_falsy_values() {
        for s in ["true", "TRUE", "True", "1", "yes", "YES", "on", "  true  "] {
            assert_eq!(parse_flexible_bool(s), Ok(true), "expected true for `{s}`");
        }
        for s in ["false", "FALSE", "0", "no", "off", ""] {
            assert_eq!(
                parse_flexible_bool(s),
                Ok(false),
                "expected false for `{s}`"
            );
        }
        assert!(parse_flexible_bool("maybe").is_err());
        assert!(parse_flexible_bool("2").is_err());
    }

    #[test]
    fn test_search_cache_key_deterministic() {
        // Same query should produce same cache key
        let query1 = SearchQuery {
            q: Some("test".to_string()),
            pagination: PaginationQuery {
                limit: 10,
                offset: 0,
            },
            content_type: ContentType::All,
            start_time: None,
            end_time: None,
            app_name: Some("chrome".to_string()),
            window_name: None,
            frame_name: None,
            include_frames: false,
            min_length: None,
            max_length: None,
            speaker_ids: None,
            focused: None,
            on_screen: None,
            browser_url: None,
            speaker_name: None,
            max_content_length: None,
            device_name: None,
            machine_id: None,
            tags: None,
        };

        let query2 = SearchQuery {
            q: Some("test".to_string()),
            pagination: PaginationQuery {
                limit: 10,
                offset: 0,
            },
            content_type: ContentType::All,
            start_time: None,
            end_time: None,
            app_name: Some("chrome".to_string()),
            window_name: None,
            frame_name: None,
            include_frames: false,
            min_length: None,
            max_length: None,
            speaker_ids: None,
            focused: None,
            on_screen: None,
            browser_url: None,
            speaker_name: None,
            max_content_length: None,
            device_name: None,
            machine_id: None,
            tags: None,
        };

        let key1 = compute_search_cache_key(&query1);
        let key2 = compute_search_cache_key(&query2);

        assert_eq!(key1, key2, "Same queries should produce same cache key");
    }

    #[test]
    fn test_search_cache_key_differs_for_different_queries() {
        let query1 = SearchQuery {
            q: Some("test".to_string()),
            pagination: PaginationQuery {
                limit: 10,
                offset: 0,
            },
            content_type: ContentType::All,
            start_time: None,
            end_time: None,
            app_name: None,
            window_name: None,
            frame_name: None,
            include_frames: false,
            min_length: None,
            max_length: None,
            speaker_ids: None,
            focused: None,
            on_screen: None,
            browser_url: None,
            speaker_name: None,
            max_content_length: None,
            device_name: None,
            machine_id: None,
            tags: None,
        };

        let query2 = SearchQuery {
            q: Some("different".to_string()),
            pagination: PaginationQuery {
                limit: 10,
                offset: 0,
            },
            content_type: ContentType::All,
            start_time: None,
            end_time: None,
            app_name: None,
            window_name: None,
            frame_name: None,
            include_frames: false,
            min_length: None,
            max_length: None,
            speaker_ids: None,
            focused: None,
            on_screen: None,
            browser_url: None,
            speaker_name: None,
            max_content_length: None,
            device_name: None,
            machine_id: None,
            tags: None,
        };

        let key1 = compute_search_cache_key(&query1);
        let key2 = compute_search_cache_key(&query2);

        assert_ne!(
            key1, key2,
            "Different queries should produce different cache keys"
        );
    }

    /// Changing `on_screen` must invalidate the cache —
    /// otherwise a query that was cached with the filter unset would be
    /// served back to a caller asking for `on_screen=true`, returning
    /// off-screen-text matches the caller explicitly excluded.
    #[test]
    fn test_search_cache_key_distinguishes_on_screen() {
        let mk = |on_screen: Option<bool>| SearchQuery {
            q: Some("test".to_string()),
            pagination: PaginationQuery {
                limit: 10,
                offset: 0,
            },
            content_type: ContentType::All,
            start_time: None,
            end_time: None,
            app_name: None,
            window_name: None,
            frame_name: None,
            include_frames: false,
            min_length: None,
            max_length: None,
            speaker_ids: None,
            focused: None,
            on_screen,
            browser_url: None,
            speaker_name: None,
            max_content_length: None,
            device_name: None,
            machine_id: None,
            tags: None,
        };
        let none = compute_search_cache_key(&mk(None));
        let yes = compute_search_cache_key(&mk(Some(true)));
        let no = compute_search_cache_key(&mk(Some(false)));
        assert_ne!(none, yes, "None vs Some(true) must hash differently");
        assert_ne!(none, no, "None vs Some(false) must hash differently");
        assert_ne!(yes, no, "Some(true) vs Some(false) must hash differently");
    }

    #[test]
    fn test_truncate_middle_short_text() {
        assert_eq!(truncate_middle("hello", 10), "hello");
        assert_eq!(truncate_middle("hello", 5), "hello");
    }

    #[test]
    fn test_truncate_middle_long_text() {
        let text = "abcdefghijklmnopqrstuvwxyz"; // 26 chars
        let result = truncate_middle(text, 10);
        assert!(result.starts_with("abcde"));
        assert!(result.ends_with("vwxyz"));
        assert!(result.contains("...(truncated 16 chars)..."));
    }

    #[test]
    fn test_truncate_middle_unicode() {
        let text = "hello 🌍 world 🎉 end";
        let result = truncate_middle(text, 10);
        assert!(result.chars().count() > 10); // marker adds chars, but original content is truncated
        assert!(result.contains("...(truncated"));
    }
}
