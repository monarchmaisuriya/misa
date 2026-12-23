//! Local data retention: deletes data older than the user's limits. Media
//! (screenshots, video and audio files) and text (frames, OCR, transcripts,
//! UI events) have separate limits from `config.toml`.

use misa_time::{DateTime, Duration, Utc};
use misa_config::UserConfig;
use misa_db::DatabaseManager;
use std::sync::Arc;
use tracing::{info, warn};

/// What one cleanup pass removes before its cutoff.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RetentionMode {
    /// Delete media files; keep the rows, so text stays searchable.
    Media,
    /// Delete rows and their files.
    All,
}

/// How many days each kind of data is kept. `None` keeps it forever.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetentionLimits {
    pub media_days: Option<u32>,
    pub text_days: Option<u32>,
}

impl RetentionLimits {
    pub fn from_user_config(config: &UserConfig) -> Self {
        Self {
            media_days: config.keep_media_days.days(),
            text_days: config.keep_text_days.days(),
        }
    }
}

/// Pause between one-hour batches so capture writes are not starved.
const BATCH_PAUSE: std::time::Duration = std::time::Duration::from_millis(500);

/// Reads the limits from `config` on each pass, so a change from the menu
/// bar applies at the next pass without a restart.
pub fn start_retention(
    db: Arc<DatabaseManager>,
    config: tokio::sync::watch::Receiver<UserConfig>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        // Short initial delay
        tokio::time::sleep(std::time::Duration::from_secs(30)).await;

        let mut interval = tokio::time::interval(std::time::Duration::from_secs(300));
        interval.tick().await; // consume immediate tick

        loop {
            interval.tick().await;
            let limits = RetentionLimits::from_user_config(&config.borrow());
            match run_retention(&db, limits, Utc::now(), BATCH_PAUSE).await {
                Ok(deleted) => {
                    if deleted > 0 {
                        info!("retention: deleted {} records", deleted);
                    }
                }
                Err(e) => {
                    warn!("retention: cleanup error: {}", e);
                }
            }
        }
    })
}

/// One retention pass: rows and files older than the text limit go, then
/// media files older than the media limit go while their text stays.
pub async fn run_retention(
    db: &Arc<DatabaseManager>,
    limits: RetentionLimits,
    now: DateTime<Utc>,
    batch_pause: std::time::Duration,
) -> anyhow::Result<u64> {
    let mut total = 0;
    for (days, mode) in [
        (limits.text_days, RetentionMode::All),
        (limits.media_days, RetentionMode::Media),
    ] {
        let Some(days) = days else { continue };
        let cutoff = now - Duration::days(i64::from(days));
        info!(
            "retention: cleaning up data before {} ({}d, mode={:?})",
            cutoff.to_rfc3339(),
            days,
            mode
        );
        total += do_local_cleanup(db, cutoff, mode, batch_pause).await?;
    }
    Ok(total)
}

async fn do_local_cleanup(
    db: &Arc<DatabaseManager>,
    cutoff: DateTime<Utc>,
    mode: RetentionMode,
    batch_pause: std::time::Duration,
) -> anyhow::Result<u64> {
    let batch_size = Duration::hours(1);
    let mut total: u64 = 0;

    let oldest = match db.get_oldest_timestamp().await {
        Ok(Some(ts)) => ts,
        Ok(None) => return Ok(0),
        Err(e) => {
            warn!("retention: failed to get oldest timestamp: {}", e);
            return Ok(0);
        }
    };

    let mut batch_start = oldest;
    let mut any_deleted = false;

    while batch_start < cutoff {
        let batch_end = (batch_start + batch_size).min(cutoff);

        match mode {
            RetentionMode::All => {
                match db
                    .delete_time_range_batch(batch_start, batch_end, true)
                    .await
                {
                    Ok(result) => {
                        let batch_total = result.frames_deleted
                            + result.ocr_deleted
                            + result.audio_transcriptions_deleted
                            + result.ui_events_deleted;

                        if batch_total > 0 {
                            any_deleted = true;
                            info!(
                                "retention: batch deleted frames={} ocr={} audio={} ui_events={} \
                                 (video_files={} snapshot_files={} audio_files={})",
                                result.frames_deleted,
                                result.ocr_deleted,
                                result.audio_transcriptions_deleted,
                                result.ui_events_deleted,
                                result.video_files.len(),
                                result.snapshot_files.len(),
                                result.audio_files.len(),
                            );
                        }

                        total += batch_total;

                        for path in result
                            .video_files
                            .iter()
                            .chain(result.audio_files.iter())
                            .chain(result.snapshot_files.iter())
                        {
                            if let Err(e) = misa_db::sealed::remove_data_file(std::path::Path::new(path)) {
                                warn!("retention: failed to delete file {}: {}", path, e);
                            }
                        }
                    }
                    Err(e) => {
                        warn!(
                            "retention: batch delete failed for range {} to {}: {}",
                            batch_start, batch_end, e
                        );
                    }
                }
            }
            RetentionMode::Media => match db.evict_media_in_range(batch_start, batch_end).await {
                Ok(result) => {
                    let batch_total = result.video_chunks_evicted
                        + result.audio_chunks_evicted
                        + result.snapshots_evicted;

                    if batch_total > 0 {
                        any_deleted = true;
                        info!(
                            "retention: batch evicted video_chunks={} audio_chunks={} snapshots={} \
                             (files: video={} audio={} snapshots={})",
                            result.video_chunks_evicted,
                            result.audio_chunks_evicted,
                            result.snapshots_evicted,
                            result.video_files.len(),
                            result.audio_files.len(),
                            result.snapshot_files.len(),
                        );
                    }

                    total += batch_total;

                    for path in result
                        .video_files
                        .iter()
                        .chain(result.audio_files.iter())
                        .chain(result.snapshot_files.iter())
                    {
                        if let Err(e) = misa_db::sealed::remove_data_file(std::path::Path::new(path)) {
                            warn!("retention: failed to evict file {}: {}", path, e);
                        }
                    }
                }
                Err(e) => {
                    warn!(
                        "retention: batch evict failed for range {} to {}: {}",
                        batch_start, batch_end, e
                    );
                }
            },
        }

        batch_start = batch_end;

        // Yield between batches so other writes can acquire the semaphore
        tokio::time::sleep(batch_pause).await;
    }

    if any_deleted && matches!(mode, RetentionMode::All) {
        if let Err(e) = db.cleanup_orphaned_chunks().await {
            warn!("retention: orphan chunk cleanup failed: {}", e);
        }
        info!("retention: running incremental vacuum to reclaim disk space");
        if let Err(e) = db.execute_raw_sql("PRAGMA incremental_vacuum(1000)").await {
            warn!("retention: incremental vacuum failed: {}", e);
        }
    }

    Ok(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn search_count(db: &DatabaseManager, query: &str) -> usize {
        db.search(
            query,
            misa_db::ContentType::All,
            10,
            0,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap()
        .len()
    }

    /// A screen frame and an audio chunk, both with text and a file, `age` old.
    async fn store_old_data(
        db: &DatabaseManager,
        dir: &std::path::Path,
        now: DateTime<Utc>,
        age: Duration,
    ) -> (std::path::PathBuf, std::path::PathBuf) {
        let at = now - age;
        let snapshot = dir.join("old.jpg");
        let audio = dir.join("old.wav");
        std::fs::write(&snapshot, b"jpg").unwrap();
        std::fs::write(&audio, b"wav").unwrap();
        db.insert_snapshot_frame(
            "monitor_1",
            at,
            snapshot.to_str().unwrap(),
            Some("Editor"),
            Some("notes"),
            None,
            true,
            Some("click"),
            Some("quarterly budget draft"),
            Some("accessibility"),
            None,
            None,
            None,
        )
        .await
        .unwrap();
        let chunk = db
            .insert_audio_chunk(audio.to_str().unwrap(), Some(at))
            .await
            .unwrap();
        db.insert_audio_transcription(
            chunk,
            "budget call with finance",
            0,
            "test",
            &misa_db::AudioDevice {
                name: "mic".to_string(),
                device_type: misa_db::DeviceType::Input,
            },
            None,
            None,
            None,
            Some(at),
        )
        .await
        .unwrap();
        (snapshot, audio)
    }

    #[tokio::test]
    async fn old_media_is_deleted_while_its_text_stays_searchable() {
        let dir = tempfile::tempdir().unwrap();
        let db = Arc::new(
            DatabaseManager::new("sqlite::memory:", Default::default())
                .await
                .unwrap(),
        );
        let now = Utc::now();
        let (snapshot, audio) = store_old_data(&db, dir.path(), now, Duration::days(10)).await;
        // Screen text and transcript both match (screen text can match twice).
        let stored = search_count(&db, "budget").await;
        assert!(stored >= 2);

        let limits = RetentionLimits {
            media_days: Some(7),
            text_days: Some(90),
        };
        run_retention(&db, limits, now, std::time::Duration::ZERO)
            .await
            .unwrap();

        assert!(!snapshot.exists(), "screenshot older than 7 days was kept");
        assert!(!audio.exists(), "audio file older than 7 days was kept");
        assert_eq!(search_count(&db, "budget").await, stored);
    }

    #[tokio::test]
    async fn text_older_than_its_limit_is_deleted_and_forever_keeps_all() {
        let dir = tempfile::tempdir().unwrap();
        let db = Arc::new(
            DatabaseManager::new("sqlite::memory:", Default::default())
                .await
                .unwrap(),
        );
        let now = Utc::now();
        let (snapshot, audio) = store_old_data(&db, dir.path(), now, Duration::days(10)).await;
        let stored = search_count(&db, "budget").await;
        assert!(stored >= 2);

        let forever = RetentionLimits::from_user_config(
            &misa_config::parse_user_config("keep_media_days = \"forever\"\nkeep_text_days = \"forever\"")
                .unwrap(),
        );
        run_retention(&db, forever, now, std::time::Duration::ZERO)
            .await
            .unwrap();
        assert!(snapshot.exists() && audio.exists());
        assert_eq!(search_count(&db, "budget").await, stored);

        let week = RetentionLimits {
            media_days: Some(7),
            text_days: Some(7),
        };
        run_retention(&db, week, now, std::time::Duration::ZERO)
            .await
            .unwrap();
        assert!(!snapshot.exists() && !audio.exists());
        assert_eq!(search_count(&db, "budget").await, 0);
    }
}
