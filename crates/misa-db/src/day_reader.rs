//! Reads recorded days for the timeline window. It cannot change anything:
//! the database opens read-only, and media files outside the data folder are
//! refused.

use crate::meaning_index::Moment;
use misa_time::{DateTime, Utc};
use sqlx::sqlite::SqlitePoolOptions;
use sqlx::{Row, SqlitePool};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The microphone and the computer's sound are recorded as two clips. Clips
/// that start this close together are one part of a call.
const SAME_PART_OF_CALL: misa_time::Duration = misa_time::Duration::seconds(15);

/// One row of a day.
#[derive(Debug, Clone, PartialEq)]
pub struct DayMoment {
    pub at: DateTime<Utc>,
    pub kind: DayMomentKind,
}

#[derive(Debug, Clone, PartialEq)]
pub enum DayMomentKind {
    Screen { id: i64, app: String, title: String },
    /// Clips that were recorded at the same time.
    Call { clips: Vec<i64> },
}

impl DayMoment {
    pub fn holds(&self, moment: Moment) -> bool {
        match (&self.kind, moment) {
            (DayMomentKind::Screen { id, .. }, Moment::Screen(wanted)) => *id == wanted,
            (DayMomentKind::Call { clips }, Moment::Clip(wanted)) => clips.contains(&wanted),
            _ => false,
        }
    }
}

/// Where the picture of a screen is now. Pictures move into a video a few
/// minutes after they are taken, so ask just before reading one.
#[derive(Debug, Clone, PartialEq)]
pub enum PicturePlace {
    File(PathBuf),
    /// `position` counts the pictures of the video from 0.
    InVideo { video: PathBuf, position: u32, pictures_per_second: f64 },
    NotKept,
    DeletedByAge,
}

/// Who a line of a call was recorded from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallSide {
    Microphone,
    Computer,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CallLine {
    pub side: CallSide,
    /// When the line was said: the clip's start plus the line's second in it.
    pub at: DateTime<Utc>,
    pub text: String,
}

/// A call Misa noticed, with the clips recorded during it.
#[derive(Debug, Clone, PartialEq)]
pub struct RecordedCall {
    pub id: i64,
    pub start: DateTime<Utc>,
    /// `None` while the call goes on.
    pub end: Option<DateTime<Utc>>,
    pub app: String,
    pub title: Option<String>,
    /// The clips `misa export --meeting-id` puts in the call's video.
    pub clips: Vec<i64>,
    /// The start as stored, so the next page begins exactly after this call.
    stored_start: String,
}

pub struct DayReader {
    pool: SqlitePool,
    data_dir: PathBuf,
}

impl DayReader {
    /// `Ok(None)` when nothing was ever recorded in `data_dir`.
    pub async fn open(data_dir: &Path) -> Result<Option<Self>, sqlx::Error> {
        let database = data_dir.join("db.sqlite");
        if !database.exists() {
            return Ok(None);
        }
        crate::encrypt_in_place::wait_while_encrypting(&database).await.map_err(|e| sqlx::Error::Io(std::io::Error::other(e)))?;
        let options = crate::data_file::connect_options(&database, true)
            .busy_timeout(Duration::from_secs(5));
        let pool = SqlitePoolOptions::new()
            .max_connections(2)
            .connect_with(options)
            .await?;
        Ok(Some(Self { pool, data_dir: data_dir.canonicalize()? }))
    }

    /// Closes the reader's connections and waits until each one is closed.
    /// Call it before the process ends: a keyed connection still closing
    /// when the process exits crashes it.
    pub async fn close(&self) {
        self.pool.close().await;
    }

    /// Everything recorded from `from` up to, not including, `until`, oldest
    /// first. Silent clips are left out.
    pub async fn moments(
        &self,
        from: DateTime<Utc>,
        until: DateTime<Utc>,
    ) -> Result<Vec<DayMoment>, sqlx::Error> {
        let screens = sqlx::query(
            "SELECT id, timestamp, app_name, window_name FROM frames
             WHERE timestamp >= ?1 AND timestamp < ?2",
        )
        .bind(from)
        .bind(until)
        .fetch_all(&self.pool)
        .await?;
        let clips = sqlx::query(
            "SELECT id, timestamp FROM audio_chunks
             WHERE timestamp >= ?1 AND timestamp < ?2 AND transcription_status != 'silent'
             ORDER BY timestamp, id",
        )
        .bind(from)
        .bind(until)
        .fetch_all(&self.pool)
        .await?;

        let mut moments = Vec::with_capacity(screens.len() + clips.len());
        for clip in &clips {
            let (id, at) = (clip.try_get("id")?, clip.try_get("timestamp")?);
            match moments.last_mut() {
                Some(DayMoment { at: start, kind: DayMomentKind::Call { clips } })
                    if at - *start < SAME_PART_OF_CALL => clips.push(id),
                _ => moments.push(DayMoment { at, kind: DayMomentKind::Call { clips: vec![id] } }),
            }
        }
        for screen in &screens {
            let text = |column| screen.try_get::<Option<String>, _>(column).map(Option::unwrap_or_default);
            moments.push(DayMoment {
                at: screen.try_get("timestamp")?,
                kind: DayMomentKind::Screen {
                    id: screen.try_get("id")?,
                    app: text("app_name")?,
                    title: text("window_name")?,
                },
            });
        }
        moments.sort_by_key(|moment| moment.at);
        Ok(moments)
    }

    /// The newest moment before `time`.
    pub async fn last_before(&self, time: DateTime<Utc>) -> Result<Option<DateTime<Utc>>, sqlx::Error> {
        sqlx::query_scalar(
            "SELECT MAX(latest) FROM (
                 SELECT MAX(timestamp) AS latest FROM frames WHERE timestamp < ?1
                 UNION ALL
                 SELECT MAX(timestamp) FROM audio_chunks
                 WHERE timestamp < ?1 AND transcription_status != 'silent')",
        )
        .bind(time)
        .fetch_one(&self.pool)
        .await
    }

    pub async fn picture(&self, screen: i64) -> Result<PicturePlace, sqlx::Error> {
        let Some(row) = sqlx::query(
            "SELECT f.snapshot_path, f.offset_index, v.id AS video, v.file_path, v.fps
             FROM frames f LEFT JOIN video_chunks v ON v.id = f.video_chunk_id
             WHERE f.id = ?1",
        )
        .bind(screen)
        .fetch_optional(&self.pool)
        .await?
        else {
            return Ok(PicturePlace::DeletedByAge);
        };
        if row.try_get::<Option<i64>, _>("video")?.is_some() {
            return Ok(match self.media_file(row.try_get("file_path")?)? {
                Some(video) => PicturePlace::InVideo {
                    video,
                    position: row.try_get("offset_index")?,
                    pictures_per_second: row.try_get("fps")?,
                },
                None => PicturePlace::DeletedByAge,
            });
        }
        Ok(match row.try_get::<Option<String>, _>("snapshot_path")?.filter(|path| !path.is_empty()) {
            Some(path) => self.media_file(&path)?.map_or(PicturePlace::DeletedByAge, PicturePlace::File),
            None => PicturePlace::NotKept,
        })
    }

    /// What was said in clips that were recorded together, in spoken order.
    pub async fn call_lines(&self, clips: &[i64]) -> Result<Vec<CallLine>, sqlx::Error> {
        let mut lines = Vec::new();
        for clip in clips {
            let rows = sqlx::query(
                "SELECT t.transcription, t.is_input_device,
                        CAST(COALESCE(t.start_time, t.offset_index) AS REAL) AS second, c.timestamp
                 FROM audio_transcriptions t JOIN audio_chunks c ON c.id = t.audio_chunk_id
                 WHERE t.audio_chunk_id = ?1",
            )
            .bind(clip)
            .fetch_all(&self.pool)
            .await?;
            for row in rows {
                let start: DateTime<Utc> = row.try_get("timestamp")?;
                let second: f64 = row.try_get("second")?;
                let side = if row.try_get("is_input_device")? { CallSide::Microphone } else { CallSide::Computer };
                let at = start + misa_time::Duration::milliseconds((second * 1000.0).round() as i64);
                lines.push(CallLine { side, at, text: row.try_get("transcription")? });
            }
        }
        lines.sort_by_key(|line| line.at);
        Ok(lines)
    }

    /// Up to `limit` calls, newest first; only those older than `older_than` when given.
    pub async fn calls(&self, older_than: Option<&RecordedCall>, limit: u32) -> Result<Vec<RecordedCall>, sqlx::Error> {
        let rows = sqlx::query(
            "SELECT id, meeting_start, meeting_end, meeting_app, title FROM meetings
             WHERE ?1 IS NULL OR (meeting_start, id) < (?1, ?2)
             ORDER BY meeting_start DESC, id DESC LIMIT ?3",
        )
        .bind(older_than.map(|call| call.stored_start.clone()))
        .bind(older_than.map(|call| call.id))
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        let mut calls = Vec::with_capacity(rows.len());
        for row in rows {
            let id: i64 = row.try_get("id")?;
            let time = |text: &str| {
                DateTime::parse_from_rfc3339(text)
                    .map(|time| time.with_timezone(&Utc))
                    .map_err(|error| sqlx::Error::Decode(format!("call {id} has a bad time '{text}': {error}").into()))
            };
            let stored_start: String = row.try_get("meeting_start")?;
            let start = time(&stored_start)?;
            let end = match row.try_get::<Option<String>, _>("meeting_end")?.filter(|end| !end.is_empty()) {
                Some(end) => Some(time(&end)?),
                None => None,
            };
            // As `misa export --meeting-id` chooses its sound: both ends
            // included, a call still going on runs to now.
            let clips = sqlx::query_scalar(
                "SELECT id FROM audio_chunks
                 WHERE timestamp >= ?1 AND timestamp <= ?2 AND file_path NOT LIKE 'cloud://%'
                 ORDER BY timestamp, id",
            )
            .bind(start)
            .bind(end.unwrap_or_else(Utc::now))
            .fetch_all(&self.pool)
            .await?;
            calls.push(RecordedCall {
                id,
                start,
                end,
                app: row.try_get("meeting_app")?,
                title: row.try_get::<Option<String>, _>("title")?.filter(|title| !title.is_empty()),
                clips,
                stored_start,
            });
        }
        Ok(calls)
    }

    /// True while Misa is recording a call: the call's row has no end yet.
    pub async fn call_in_progress(&self) -> Result<bool, sqlx::Error> {
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM meetings WHERE meeting_end IS NULL)")
            .fetch_one(&self.pool)
            .await
    }

    /// The sound files of clips that were recorded together. Files deleted by
    /// age are left out.
    pub async fn sound_files(&self, clips: &[i64]) -> Result<Vec<PathBuf>, sqlx::Error> {
        let mut files = Vec::new();
        for clip in clips {
            let path: Option<String> = sqlx::query_scalar("SELECT file_path FROM audio_chunks WHERE id = ?1")
                .bind(clip)
                .fetch_optional(&self.pool)
                .await?;
            if let Some(file) = self.media_file(path.as_deref().unwrap_or_default())? {
                files.push(file);
            }
        }
        Ok(files)
    }

    /// `None` when the file is gone. A file outside the data folder is an
    /// error: Misa never writes there, so the row is wrong or was tampered with.
    fn media_file(&self, stored: &str) -> Result<Option<PathBuf>, sqlx::Error> {
        if stored.is_empty() {
            return Ok(None);
        }
        let file = match self.data_dir.join(stored).canonicalize() {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        if !file.starts_with(&self.data_dir) {
            return Err(sqlx::Error::Protocol(
                "a recording points to a file outside Misa's data folder, so it was not opened".into(),
            ));
        }
        Ok(Some(file))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DatabaseManager;

    #[tokio::test]
    async fn the_connection_cannot_write() {
        let dir = std::env::temp_dir().join(format!("day-reader-write-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("db.sqlite");
        let _db = DatabaseManager::new(path.to_str().unwrap(), Default::default()).await.unwrap();
        let reader = DayReader::open(&dir).await.unwrap().unwrap();
        for change in ["DELETE FROM frames", "CREATE TABLE extra (id)", "INSERT INTO video_chunks (file_path) VALUES ('x')"] {
            let error = sqlx::query(change).execute(&reader.pool).await.unwrap_err().to_string();
            assert!(error.contains("readonly"), "{change}: {error}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn calls_come_newest_first_with_the_clips_their_export_holds() {
        let dir = std::env::temp_dir().join(format!("day-reader-calls-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = DatabaseManager::new(dir.join("db.sqlite").to_str().unwrap(), Default::default()).await.unwrap();
        let time = |text: &str| DateTime::parse_from_rfc3339(text).unwrap().with_timezone(&Utc);
        let meeting = |start: &str, end: Option<&str>, app: &str, title: Option<&str>| {
            sqlx::query("INSERT INTO meetings (meeting_start, meeting_end, meeting_app, title) VALUES (?1, ?2, ?3, ?4)")
                .bind(start.to_string())
                .bind(end.map(str::to_string))
                .bind(app.to_string())
                .bind(title.map(str::to_string))
                .execute(&db.pool)
        };
        let standup = meeting("2026-12-22T10:00:00.000Z", Some("2026-12-22T10:30:00+00:00"), "zoom", Some("Standup"))
            .await.unwrap().last_insert_rowid();
        let short = meeting("2026-12-22T12:00:00.000Z", Some("2026-12-22T12:05:00+00:00"), "Google Meet", None)
            .await.unwrap().last_insert_rowid();
        let live = meeting("2026-12-22T14:00:00.000Z", None, "Slack", Some("Huddle")).await.unwrap().last_insert_rowid();
        let clip = |path: &'static str, at: &'static str| {
            let db = &db;
            async move { db.insert_audio_chunk(path, Some(time(at))).await.unwrap() }
        };
        clip("before.mp4", "2026-12-22T09:59:59Z").await;
        let microphone = clip("mic.mp4", "2026-12-22T10:05:00Z").await;
        let speakers = clip("speakers.mp4", "2026-12-22T10:05:01Z").await;
        let last = clip("last.mp4", "2026-12-22T10:30:00Z").await;
        clip("after.mp4", "2026-12-22T10:30:01Z").await;
        clip("cloud://elsewhere.mp4", "2026-12-22T12:01:00Z").await;
        let now = clip("now.mp4", "2026-12-22T14:10:00Z").await;

        let reader = DayReader::open(&dir).await.unwrap().unwrap();
        let calls = reader.calls(None, 10).await.unwrap();
        let seen: Vec<_> = calls.iter().map(|call| (call.id, call.app.as_str(), call.title.as_deref(), call.clips.clone())).collect();
        assert_eq!(
            seen,
            vec![
                (live, "Slack", Some("Huddle"), vec![now]),
                (short, "Google Meet", None, vec![]),
                (standup, "zoom", Some("Standup"), vec![microphone, speakers, last]),
            ]
        );
        assert_eq!(calls[2].start, time("2026-12-22T10:00:00Z"));
        assert_eq!(calls[2].end, Some(time("2026-12-22T10:30:00Z")));
        assert_eq!(calls[0].end, None);

        let first_page = reader.calls(None, 2).await.unwrap();
        assert_eq!(first_page.iter().map(|call| call.id).collect::<Vec<_>>(), vec![live, short]);
        let next_page = reader.calls(Some(&first_page[1]), 2).await.unwrap();
        assert_eq!(next_page.iter().map(|call| call.id).collect::<Vec<_>>(), vec![standup]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn a_call_is_in_progress_until_its_row_has_an_end() {
        let dir = std::env::temp_dir().join(format!("day-reader-call-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("db.sqlite");
        let db = DatabaseManager::new(path.to_str().unwrap(), Default::default()).await.unwrap();
        let reader = DayReader::open(&dir).await.unwrap().unwrap();
        assert!(!reader.call_in_progress().await.unwrap());
        sqlx::query("INSERT INTO meetings (meeting_start, meeting_app) VALUES ('2026-12-22T10:00:00Z', 'zoom')")
            .execute(&db.pool)
            .await
            .unwrap();
        assert!(reader.call_in_progress().await.unwrap());
        sqlx::query("UPDATE meetings SET meeting_end = '2026-12-22T10:30:00Z'").execute(&db.pool).await.unwrap();
        assert!(!reader.call_in_progress().await.unwrap());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
