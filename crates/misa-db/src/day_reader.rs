//! Reads recorded days for the timeline window. It cannot change anything:
//! the database opens read-only, and media files outside the data folder are
//! refused.

use crate::meaning_index::Moment;
use misa_time::{DateTime, Utc};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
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
    pub text: String,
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
        let options = SqliteConnectOptions::new()
            .filename(&database)
            .read_only(true)
            .busy_timeout(Duration::from_secs(5));
        let pool = SqlitePoolOptions::new()
            .max_connections(2)
            .connect_with(options)
            .await?;
        Ok(Some(Self { pool, data_dir: data_dir.canonicalize()? }))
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
                lines.push((
                    start.timestamp_millis() as f64 / 1000.0 + second,
                    CallLine { side, text: row.try_get("transcription")? },
                ));
            }
        }
        lines.sort_by(|a, b| a.0.total_cmp(&b.0));
        Ok(lines.into_iter().map(|(_, line)| line).collect())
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
