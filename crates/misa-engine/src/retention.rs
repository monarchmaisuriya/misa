//! Local data retention — auto-deletes old data after a configurable number of
//! days. Free alternative to cloud archive: no upload, just permanent deletion.

use chrono::{DateTime, Duration, Utc};
use clap::ValueEnum;
use oasgen::OaSchema;
use misa_db::DatabaseManager;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tracing::{info, warn};

/// What old data gets cleaned up. `Media` (default) keeps DB rows (search,
/// timeline, transcripts) and only reclaims mp4/wav/jpeg files; `All` is the
/// legacy behavior that wipes everything past the cutoff.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, OaSchema, ValueEnum, Default,
)]
#[serde(rename_all = "lowercase")]
#[clap(rename_all = "lowercase")]
pub enum RetentionMode {
    #[default]
    Media,
    All,
}

pub fn start_retention(
    db: Arc<DatabaseManager>,
    retention_days: u32,
    mode: RetentionMode,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        // Short initial delay
        tokio::time::sleep(std::time::Duration::from_secs(30)).await;

        let mut interval = tokio::time::interval(std::time::Duration::from_secs(300));
        interval.tick().await; // consume immediate tick

        loop {
            interval.tick().await;

            let cutoff = Utc::now() - Duration::days(retention_days as i64);

            info!(
                "retention: cleaning up data before {} ({}d retention, mode={:?})",
                cutoff.to_rfc3339(),
                retention_days,
                mode
            );

            match do_local_cleanup(&db, cutoff, mode).await {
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

async fn do_local_cleanup(
    db: &Arc<DatabaseManager>,
    cutoff: DateTime<Utc>,
    mode: RetentionMode,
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
                            if let Err(e) = tokio::fs::remove_file(path).await {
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
                        if let Err(e) = tokio::fs::remove_file(path).await {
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
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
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
