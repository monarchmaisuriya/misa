//! One answer from two searches: up to `MOST_BY_MEANING` moments near the
//! question's meaning take every second place, and word matches, newest first,
//! fill the rest. A moment is in the answer once, so pages never repeat or
//! skip one.

use super::{
    count_by_words, find_by_words, is_misa_app, Found, FoundRow, Match, SearchQuery,
};
use crate::routes::content::MatchedBy;
use crate::server::AppState;
use crate::shared_meaning_model::MeaningSearch;
use misa_db::{AudioResult, ContentType, DatabaseManager, MeaningFilter, Moment, SearchResult};
use misa_meaning::{cut_into_pieces, MeaningModel};
use std::collections::{HashMap, HashSet};
use tracing::warn;

const MOST_BY_MEANING: usize = 20;
/// Moments farther from the question than this are not an answer. With this
/// model, the right moments of the test questions are 0.10 to 0.21 away. In a
/// recorded day of 4,839 pieces, most questions have under 600 pieces within
/// 0.22, but up to 3,200 within 0.24.
const MAX_DISTANCE: f32 = 0.22;
/// Near moments looked at to find `MOST_BY_MEANING` that differ.
const CANDIDATES: usize = 1_000;

/// `None` when this query is answered by words alone: the setting is off, there
/// is no text to compare, or a filter is set that the vectors do not cover.
pub(super) fn meaning_search_for<'a>(
    state: &'a AppState,
    query: &SearchQuery,
) -> Option<&'a MeaningSearch> {
    let meaning = state.meaning_search.as_ref().filter(|meaning| meaning.is_on())?;
    let has_words = query
        .q
        .as_deref()
        .is_some_and(|q| !misa_db::text_normalizer::sanitize_fts5_query(q).is_empty());
    let covered_kind = matches!(
        query.content_type,
        ContentType::All | ContentType::OCR | ContentType::Audio
    );
    let other_filter = query.frame_name.is_some()
        || query.min_length.is_some()
        || query.max_length.is_some()
        || query.speaker_ids.is_some()
        || query.speaker_name.is_some()
        || query.focused.is_some()
        || query.on_screen.is_some()
        || query.browser_url.is_some()
        || query.device_name.is_some()
        || query.machine_id.is_some()
        || query.tags.is_some();
    (has_words && covered_kind && !other_filter).then_some(meaning)
}

/// A moment near the question, with the passage that is near.
struct NearResult {
    moment: Moment,
    passage: String,
    /// How many rows of the word search are this moment. A call clip holds one
    /// row per line.
    word_rows: usize,
}

pub(super) async fn search(
    state: &AppState,
    meaning: &MeaningSearch,
    query: &SearchQuery,
) -> Result<Found, sqlx::Error> {
    let db = &state.db;
    let (near, note) = match question_vector(meaning, query).await {
        Ok(vector) => (
            near_results(db, &vector, query).await?,
            waiting_note(db.count_pending_meaning_moments().await?),
        ),
        Err(note) => (Vec::new(), Some(note)),
    };

    let kind = &query.content_type;
    let near_moments: HashSet<Moment> = near.iter().map(|result| result.moment).collect();
    let repeated_rows: usize = near.iter().map(|result| result.word_rows).sum();
    let end = query.pagination.offset.saturating_add(query.pagination.limit);
    let word_limit = end.saturating_add(repeated_rows as u32);
    let (word_rows, word_screens, word_calls) = tokio::try_join!(
        find_by_words(db, query, word_limit, 0),
        count_unless(*kind == ContentType::Audio, db, query, ContentType::OCR),
        count_unless(*kind == ContentType::OCR, db, query, ContentType::Audio),
    )?;

    // Each kind loses its rows that a near moment already shows.
    let total_of = |word_total: usize, is_kind: fn(&Moment) -> bool| {
        let of_kind = || near.iter().filter(|result| is_kind(&result.moment));
        let repeated: usize = of_kind().map(|result| result.word_rows).sum();
        word_total.saturating_sub(repeated) + of_kind().count()
    };
    let screens = total_of(word_screens, |moment| matches!(moment, Moment::Screen(_)));
    let audio_total = total_of(word_calls, |moment| matches!(moment, Moment::Clip(_)));

    let by_meaning = rows_of(db, near).await?;
    let by_words = word_rows
        .into_iter()
        .filter(|row| moment_of(row).is_none_or(|moment| !near_moments.contains(&moment)))
        .map(|result| FoundRow {
            result,
            matched: Some(Match { by: MatchedBy::Words, passage: None }),
        });
    let rows = take_turns(by_meaning.into_iter(), by_words)
        .skip(query.pagination.offset as usize)
        .take(query.pagination.limit as usize)
        .collect();
    Ok(Found { rows, total: screens + audio_total, audio_total, note })
}

async fn count_unless(
    left_out: bool,
    db: &DatabaseManager,
    query: &SearchQuery,
    kind: ContentType,
) -> Result<usize, sqlx::Error> {
    if left_out {
        return Ok(0);
    }
    count_by_words(db, query, kind).await
}

/// The question's vector, or the note that says why there is none.
async fn question_vector(meaning: &MeaningSearch, query: &SearchQuery) -> Result<Vec<u8>, String> {
    if !meaning.model.is_downloaded() {
        return Err(
            "The model for search by meaning is not downloaded yet; only word matches are shown."
                .to_string(),
        );
    }
    let question = query.q.clone().unwrap_or_default();
    meaning.model.vector(question).await.map_err(|e| {
        warn!("search by meaning failed, answering with word matches only: {e:#}");
        "Search by meaning failed, so only word matches are shown. Misa's log has the reason."
            .to_string()
    })
}

fn waiting_note(waiting: i64) -> Option<String> {
    match waiting {
        0 => None,
        1 => Some(
            "1 moment is not yet searchable by meaning; word matches cover it.".to_string(),
        ),
        n => Some(format!(
            "{n} moments are not yet searchable by meaning; word matches cover them."
        )),
    }
}

/// The nearest moments, those that also hold the words first. One window gives
/// at most one moment an hour, so a page left open does not fill the list.
async fn near_results(
    db: &DatabaseManager,
    question: &[u8],
    query: &SearchQuery,
) -> Result<Vec<NearResult>, sqlx::Error> {
    let filter = MeaningFilter {
        screens: query.content_type != ContentType::Audio,
        clips: query.content_type != ContentType::OCR,
        start_time: query.start_time,
        end_time: query.end_time,
        app_name: query.app_name.clone(),
        window_name: query.window_name.clone(),
    };
    let mut results: Vec<NearResult> = Vec::new();
    let mut taken = HashSet::new();
    let mut taken_windows = HashSet::new();
    for near in db.nearest_meaning(question, &filter, MAX_DISTANCE, CANDIDATES).await? {
        if results.len() == MOST_BY_MEANING {
            break;
        }
        let hour = near.timestamp.timestamp().div_euclid(3600);
        let window = near.app_name.map(|app| (app, near.window_name, hour));
        if window.as_ref().is_some_and(|(app, ..)| is_misa_app(app))
            || taken.contains(&near.moment)
            || window.as_ref().is_some_and(|window| taken_windows.contains(window))
        {
            continue;
        }
        // The text can have changed, or gone, after it was prepared.
        let Some(text) = db.meaning_text(near.moment).await? else {
            continue;
        };
        let Some(piece) = cut_into_pieces(&text, MeaningModel::ID)
            .into_iter()
            .find(|piece| piece.key.0 == near.piece_key)
        else {
            continue;
        };
        taken.insert(near.moment);
        taken_windows.extend(window);
        results.push(NearResult { moment: near.moment, passage: piece.text, word_rows: 0 });
    }

    let words = query.q.as_deref().unwrap_or("");
    let (screens, _) = ids_by_kind(&results);
    let screens_with_words = db.screens_with_words(words, &screens).await?;
    for result in &mut results {
        result.word_rows = match result.moment {
            Moment::Screen(id) => usize::from(screens_with_words.contains(&id)),
            Moment::Clip(id) => {
                db.count_call_lines_with_words(words, id, query.start_time, query.end_time)
                    .await?
            }
        };
    }
    results.sort_by_key(|result| result.word_rows == 0);
    Ok(results)
}

fn ids_by_kind(results: &[NearResult]) -> (Vec<i64>, Vec<i64>) {
    let mut screens = Vec::new();
    let mut clips = Vec::new();
    for result in results {
        match result.moment {
            Moment::Screen(id) => screens.push(id),
            Moment::Clip(id) => clips.push(id),
        }
    }
    (screens, clips)
}

/// The full rows of `near`, in the same order.
async fn rows_of(
    db: &DatabaseManager,
    near: Vec<NearResult>,
) -> Result<Vec<FoundRow>, sqlx::Error> {
    let (screens, clips) = ids_by_kind(&near);
    let mut rows: HashMap<Moment, SearchResult> = HashMap::new();
    for screen in db.screens_by_id(&screens).await? {
        rows.insert(Moment::Screen(screen.frame_id), SearchResult::OCR(screen));
    }
    for clip in whole_clips(db.call_lines_by_clip(&clips).await?) {
        rows.insert(Moment::Clip(clip.audio_chunk_id), SearchResult::Audio(clip));
    }
    Ok(near
        .into_iter()
        .filter_map(|near| {
            let by = if near.word_rows > 0 { MatchedBy::Both } else { MatchedBy::Meaning };
            Some(FoundRow {
                result: rows.remove(&near.moment)?,
                matched: Some(Match { by, passage: Some(near.passage) }),
            })
        })
        .collect())
}

/// One row per clip with all its text. `lines` are in spoken order within a
/// clip. A clip with several speakers names none.
fn whole_clips(lines: Vec<AudioResult>) -> Vec<AudioResult> {
    let mut clips: Vec<AudioResult> = Vec::new();
    for line in lines {
        match clips.last_mut() {
            Some(clip) if clip.audio_chunk_id == line.audio_chunk_id => {
                clip.transcription.push('\n');
                clip.transcription.push_str(&line.transcription);
                clip.end_time = line.end_time;
                if clip.speaker_label != line.speaker_label {
                    clip.speaker = None;
                    clip.speaker_label = None;
                    clip.speaker_source = None;
                    clip.speaker_confidence = None;
                    clip.speaker_provisional = false;
                }
            }
            _ => clips.push(line),
        }
    }
    clips
}

/// The moment a word row belongs to. Lines of a live meeting belong to none:
/// their ids are negative.
fn moment_of(row: &SearchResult) -> Option<Moment> {
    match row {
        SearchResult::OCR(screen) => Some(Moment::Screen(screen.frame_id)),
        SearchResult::Audio(line) => Some(Moment::Clip(line.audio_chunk_id)),
        _ => None,
    }
}

/// First, second, first, second, until one ends; then the rest of the other.
fn take_turns<T>(
    mut first: impl Iterator<Item = T>,
    mut second: impl Iterator<Item = T>,
) -> impl Iterator<Item = T> {
    let mut first_is_next = true;
    std::iter::from_fn(move || {
        let from_first = first_is_next;
        first_is_next = !first_is_next;
        if from_first {
            first.next().or_else(|| second.next())
        } else {
            second.next().or_else(|| first.next())
        }
    })
}
