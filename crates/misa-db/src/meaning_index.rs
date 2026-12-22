//! Stores and finds the vectors behind search by meaning.
//!
//! Triggers (migrations `meaning_search` and
//! `meaning_search_hides_flagged_speakers`) queue new and changed moments and
//! remove the vectors of deleted ones, so no other write path knows about them.

use crate::text_normalizer::value_to_fts5_column_query;
use crate::DatabaseManager;
use misa_time::{DateTime, Utc};
use sqlx::SqliteConnection;
use std::collections::{HashMap, HashSet};

/// Identifies one piece of text.
pub type PieceKey = [u8; 16];

/// Something search can return: a screen, or a 30-second clip of a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Moment {
    Screen(i64),
    Clip(i64),
}

impl Moment {
    fn kind_and_id(self) -> (&'static str, i64) {
        match self {
            Moment::Screen(id) => ("screen", id),
            Moment::Clip(id) => ("audio", id),
        }
    }

    /// The table that links this kind of moment to its pieces, and its column.
    fn links(self) -> (&'static str, &'static str) {
        match self {
            Moment::Screen(_) => ("frame_meaning_pieces", "frame_id"),
            Moment::Clip(_) => ("audio_meaning_pieces", "audio_chunk_id"),
        }
    }
}

/// A moment whose vectors are missing or out of date.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingMoment {
    pub moment: Moment,
    /// `None` for a call.
    pub app_name: Option<String>,
    pub text: String,
}

/// A pending moment with its pieces. A piece has no vector when it was already
/// stored.
#[derive(Debug, Clone)]
pub struct PreparedMoment {
    pub moment: Moment,
    pub text: String,
    pub pieces: Vec<(PieceKey, Option<Vec<u8>>)>,
}

/// Which moments a search by meaning may return.
#[derive(Debug, Clone, Default)]
pub struct MeaningFilter {
    pub screens: bool,
    pub clips: bool,
    pub start_time: Option<DateTime<Utc>>,
    pub end_time: Option<DateTime<Utc>>,
    /// Matched as in word search. Calls have no app or window.
    pub app_name: Option<String>,
    pub window_name: Option<String>,
}

/// The newest moment that holds a piece near the question.
#[derive(Debug, Clone, PartialEq)]
pub struct NearMoment {
    pub moment: Moment,
    pub piece_key: PieceKey,
    /// 0 is the same direction, 1 is unrelated.
    pub distance: f32,
    pub timestamp: DateTime<Utc>,
    pub app_name: Option<String>,
    pub window_name: Option<String>,
}

impl MeaningFilter {
    fn app_and_window_query(&self) -> String {
        [("app_name", &self.app_name), ("window_name", &self.window_name)]
            .into_iter()
            .filter_map(|(column, value)| {
                let value = value.as_deref().filter(|value| !value.is_empty())?;
                Some(value_to_fts5_column_query(column, value))
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn includes_clips(&self) -> bool {
        self.clips && self.app_name.is_none() && self.window_name.is_none()
    }
}

/// The text of a moment as it is now. `None` when the moment is gone.
async fn moment_text(
    conn: &mut SqliteConnection,
    moment: Moment,
) -> Result<Option<(Option<String>, String)>, sqlx::Error> {
    match moment {
        Moment::Screen(id) => {
            sqlx::query_as(
                "SELECT app_name, COALESCE(full_text, '') FROM frames WHERE id = ?1",
            )
            .bind(id)
            .fetch_optional(conn)
            .await
        }
        Moment::Clip(id) => {
            // The lines word search shows (`CallLineFilter::conditions`):
            // a line whose speaker is flagged as a hallucination is left out.
            let lines: Vec<String> = sqlx::query_scalar(
                "SELECT t.transcription FROM audio_transcriptions t
                 LEFT JOIN speakers s ON s.id = t.speaker_id
                 WHERE t.audio_chunk_id = ?1 AND (s.id IS NULL OR s.hallucination = 0)
                 ORDER BY t.offset_index, t.id",
            )
            .bind(id)
            .fetch_all(conn)
            .await?;
            Ok((!lines.is_empty()).then(|| (None, lines.join("\n"))))
        }
    }
}

impl DatabaseManager {
    /// The newest moments that wait to be prepared, without those in `skip`.
    pub async fn pending_meaning_moments(
        &self,
        limit: usize,
        skip: &HashSet<Moment>,
    ) -> Result<Vec<PendingMoment>, sqlx::Error> {
        let mut conn = self.pool.acquire().await?;
        let waiting: Vec<(String, i64)> = sqlx::query_as(
            "SELECT kind, moment_id FROM meaning_pending ORDER BY id DESC LIMIT ?1",
        )
        .bind((limit + skip.len()) as i64)
        .fetch_all(&mut *conn)
        .await?;

        let mut pending = Vec::new();
        let mut gone = Vec::new();
        for (kind, id) in waiting {
            let moment = match kind.as_str() {
                "screen" => Moment::Screen(id),
                _ => Moment::Clip(id),
            };
            if skip.contains(&moment) || pending.len() == limit {
                continue;
            }
            match moment_text(&mut conn, moment).await? {
                Some((app_name, text)) => pending.push(PendingMoment { moment, app_name, text }),
                None => gone.push(moment),
            }
        }
        drop(conn);
        if !gone.is_empty() {
            self.forget_meaning(&gone).await?;
        }
        Ok(pending)
    }

    /// Takes moments with no text left to search (every line of a clip is
    /// hidden) off the waiting list, with their pieces. A moment that has
    /// text again by the time of the write is left waiting.
    async fn forget_meaning(&self, moments: &[Moment]) -> Result<(), sqlx::Error> {
        let mut tx = self.begin_immediate_with_retry().await?;
        let conn: &mut SqliteConnection = tx.conn();
        for moment in moments {
            if moment_text(&mut *conn, *moment).await?.is_some() {
                continue;
            }
            let (kind, id) = moment.kind_and_id();
            let (table, column) = moment.links();
            sqlx::query(sqlx::AssertSqlSafe(format!("DELETE FROM {table} WHERE {column} = ?1")))
                .bind(id)
                .execute(&mut *conn)
                .await?;
            sqlx::query("DELETE FROM meaning_pending WHERE kind = ?1 AND moment_id = ?2")
                .bind(kind)
                .bind(id)
                .execute(&mut *conn)
                .await?;
        }
        tx.commit().await
    }

    /// How many moments wait to be prepared.
    pub async fn count_pending_meaning_moments(&self) -> Result<i64, sqlx::Error> {
        sqlx::query_scalar("SELECT COUNT(*) FROM meaning_pending")
            .fetch_one(&self.pool)
            .await
    }

    /// The text of `moment` as it is now, cut into pieces when it was prepared.
    /// `None` when the moment is gone.
    pub async fn meaning_text(&self, moment: Moment) -> Result<Option<String>, sqlx::Error> {
        let mut conn = self.pool.acquire().await?;
        Ok(moment_text(&mut conn, moment).await?.map(|(_, text)| text))
    }

    /// Those of `keys` that already have a vector.
    pub async fn stored_meaning_pieces(
        &self,
        keys: &[PieceKey],
    ) -> Result<HashSet<PieceKey>, sqlx::Error> {
        let mut conn = self.pool.acquire().await?;
        let mut stored = HashSet::new();
        for key in keys {
            if piece_id(&mut conn, key).await?.is_some() {
                stored.insert(*key);
            }
        }
        Ok(stored)
    }

    /// Stores the pieces of each moment in place of its earlier ones, and takes
    /// it off the waiting list. A moment that was deleted or changed since it
    /// was read stores nothing; a changed one keeps waiting. Returns how many
    /// were stored.
    pub async fn store_meaning(&self, prepared: &[PreparedMoment]) -> Result<usize, sqlx::Error> {
        if prepared.is_empty() {
            return Ok(0);
        }
        let mut tx = self.begin_immediate_with_retry().await?;
        let mut stored = 0;
        for moment in prepared {
            if store_moment(tx.conn(), moment).await? {
                stored += 1;
            }
        }
        tx.commit().await?;
        Ok(stored)
    }

    /// The nearest pieces to `question` within `max_distance` that a moment
    /// allowed by `filter` holds, nearest first and at most `limit`, each with
    /// the newest such moment.
    ///
    /// Every vector is compared once, and the filter runs once over the
    /// moments of the near pieces, so a filter costs little on top.
    pub async fn nearest_meaning(
        &self,
        question: &[u8],
        filter: &MeaningFilter,
        max_distance: f32,
        limit: usize,
    ) -> Result<Vec<NearMoment>, sqlx::Error> {
        let _permit = self
            .heavy_read_semaphore
            .acquire()
            .await
            .map_err(|_| sqlx::Error::Protocol("heavy_read_semaphore closed".to_string()))?;
        let mut conn = self.pool.acquire().await?;

        let near: Vec<(i64, Vec<u8>, f32)> = sqlx::query_as(
            "SELECT id, piece_key, distance FROM (
                 SELECT id, piece_key,
                        vec_distance_cosine(vec_int8(vector), vec_int8(?1)) AS distance
                 FROM meaning_pieces
             ) WHERE distance <= ?2",
        )
        .bind(question)
        .bind(max_distance)
        .fetch_all(&mut *conn)
        .await?;
        let piece_ids: Vec<i64> = near.iter().map(|(id, ..)| *id).collect();
        let piece_ids =
            serde_json::to_string(&piece_ids).map_err(|e| sqlx::Error::Decode(e.into()))?;

        // SQLite takes the other columns from the row that holds the MAX.
        let mut newest: HashMap<i64, NewestHolder> = HashMap::new();
        if filter.screens {
            let rows: Vec<(i64, i64, DateTime<Utc>, Option<String>, Option<String>)> =
                sqlx::query_as(
                    "SELECT piece_id, frames.id, MAX(frames.timestamp),
                            frames.app_name, frames.window_name
                     FROM frame_meaning_pieces JOIN frames ON frames.id = frame_id
                     WHERE piece_id IN (SELECT value FROM json_each(?1))
                       AND (?2 IS NULL OR frames.timestamp >= ?2)
                       AND (?3 IS NULL OR frames.timestamp <= ?3)
                       AND (?4 = '' OR frames.id IN
                            (SELECT rowid FROM frames_fts WHERE frames_fts MATCH ?4))
                     GROUP BY piece_id",
                )
                .bind(&piece_ids)
                .bind(filter.start_time)
                .bind(filter.end_time)
                .bind(filter.app_and_window_query())
                .fetch_all(&mut *conn)
                .await?;
            for (piece_id, id, timestamp, app_name, window_name) in rows {
                newest.insert(
                    piece_id,
                    NewestHolder {
                        moment: Moment::Screen(id),
                        timestamp,
                        app_name,
                        window_name,
                    },
                );
            }
        }
        if filter.includes_clips() {
            let rows: Vec<(i64, i64, DateTime<Utc>)> = sqlx::query_as(
                "SELECT piece_id, audio_chunk_id, MAX(audio_transcriptions.timestamp)
                 FROM audio_meaning_pieces JOIN audio_transcriptions USING (audio_chunk_id)
                 WHERE piece_id IN (SELECT value FROM json_each(?1))
                   AND (?2 IS NULL OR audio_transcriptions.timestamp >= ?2)
                   AND (?3 IS NULL OR audio_transcriptions.timestamp <= ?3)
                 GROUP BY piece_id",
            )
            .bind(&piece_ids)
            .bind(filter.start_time)
            .bind(filter.end_time)
            .fetch_all(&mut *conn)
            .await?;
            for (piece_id, id, timestamp) in rows {
                if newest.get(&piece_id).is_some_and(|held| held.timestamp >= timestamp) {
                    continue;
                }
                newest.insert(
                    piece_id,
                    NewestHolder {
                        moment: Moment::Clip(id),
                        timestamp,
                        app_name: None,
                        window_name: None,
                    },
                );
            }
        }

        let mut moments = Vec::with_capacity(newest.len());
        for (piece_id, key, distance) in near {
            let Some(held) = newest.remove(&piece_id) else {
                continue;
            };
            let piece_key = PieceKey::try_from(key.as_slice()).map_err(|_| {
                sqlx::Error::Decode(
                    format!("piece {piece_id} has a key of {} bytes, not 16", key.len()).into(),
                )
            })?;
            moments.push(NearMoment {
                moment: held.moment,
                piece_key,
                distance,
                timestamp: held.timestamp,
                app_name: held.app_name,
                window_name: held.window_name,
            });
        }
        moments.sort_by(|a, b| {
            a.distance
                .total_cmp(&b.distance)
                .then(b.timestamp.cmp(&a.timestamp))
        });
        moments.truncate(limit);
        Ok(moments)
    }
}

struct NewestHolder {
    moment: Moment,
    timestamp: DateTime<Utc>,
    app_name: Option<String>,
    window_name: Option<String>,
}

async fn piece_id(
    conn: &mut SqliteConnection,
    key: &PieceKey,
) -> Result<Option<i64>, sqlx::Error> {
    sqlx::query_scalar("SELECT id FROM meaning_pieces WHERE piece_key = ?1")
        .bind(&key[..])
        .fetch_optional(conn)
        .await
}

/// Returns false, and writes nothing, when the moment cannot be stored as read.
async fn store_moment(
    conn: &mut SqliteConnection,
    prepared: &PreparedMoment,
) -> Result<bool, sqlx::Error> {
    let (kind, id) = prepared.moment.kind_and_id();
    match moment_text(&mut *conn, prepared.moment).await? {
        Some((_, text)) if text == prepared.text => {}
        _ => return Ok(false),
    }

    // Checked before the first write. A piece can be gone because its last
    // holder was deleted after the caller saw it stored; the moment then keeps
    // waiting and is prepared again.
    for (key, _) in prepared.pieces.iter().filter(|(_, vector)| vector.is_none()) {
        if piece_id(&mut *conn, key).await?.is_none() {
            return Ok(false);
        }
    }
    let mut piece_ids = Vec::with_capacity(prepared.pieces.len());
    for (key, vector) in &prepared.pieces {
        if let Some(vector) = vector {
            sqlx::query("INSERT OR IGNORE INTO meaning_pieces (piece_key, vector) VALUES (?1, ?2)")
                .bind(&key[..])
                .bind(vector)
                .execute(&mut *conn)
                .await?;
        }
        piece_ids.extend(piece_id(&mut *conn, key).await?);
    }

    let (table, column) = prepared.moment.links();
    // New links first: removing the old ones may delete pieces nothing holds.
    for piece_id in &piece_ids {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "INSERT OR IGNORE INTO {table} ({column}, piece_id) VALUES (?1, ?2)"
        )))
        .bind(id)
        .bind(piece_id)
        .execute(&mut *conn)
        .await?;
    }
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "DELETE FROM {table} WHERE {column} = ?1
         AND piece_id NOT IN (SELECT value FROM json_each(?2))"
    )))
    .bind(id)
    .bind(serde_json::to_string(&piece_ids).map_err(|e| sqlx::Error::Decode(e.into()))?)
    .execute(&mut *conn)
    .await?;
    sqlx::query("DELETE FROM meaning_pending WHERE kind = ?1 AND moment_id = ?2")
        .bind(kind)
        .bind(id)
        .execute(&mut *conn)
        .await?;
    Ok(true)
}
