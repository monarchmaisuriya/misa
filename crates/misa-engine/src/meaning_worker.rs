//! Prepares recorded moments for search by meaning, newest first and slowly
//! enough that recording stays smooth.

use crate::power::{PowerManagerHandle, PowerState, ThermalState};
use crate::routes::search::is_misa_app;
use crate::shared_meaning_model::SharedMeaningModel;
use anyhow::Result;
use misa_config::UserConfig;
use misa_db::{DatabaseManager, Moment, PendingMoment, PreparedMoment};
use misa_meaning::{cut_into_pieces, MeaningModel};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, watch};
use tracing::{info, warn};

const MOMENTS_PER_BATCH: usize = 32;
/// How long to wait when no moment is waiting, or the Mac should rest.
const POLL_INTERVAL: Duration = Duration::from_secs(2);
/// At most three tries an hour for the download, and for a model that does not
/// load.
const MODEL_RETRY: Duration = Duration::from_secs(20 * 60);
const DATABASE_RETRY: Duration = Duration::from_secs(60);
const UNLOAD_AFTER_IDLE: Duration = Duration::from_secs(5 * 60);
/// A moment that fails this often waits until the next start.
const MAX_FAILURES: u32 = 3;
const REPORT_INTERVAL: Duration = Duration::from_secs(60 * 60);

/// Runs until shutdown. Does nothing while `search_by_meaning` is off.
pub fn start_meaning_worker(
    db: Arc<DatabaseManager>,
    model: Arc<SharedMeaningModel>,
    mut config: watch::Receiver<UserConfig>,
    power: Arc<PowerManagerHandle>,
    mut shutdown: broadcast::Receiver<()>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut worker = MeaningWorker::new(db, model.clone());
        let work = async {
            while config.wait_for(|config| config.search_by_meaning).await.is_ok() {
                tokio::select! {
                    _ = config.wait_for(|config| !config.search_by_meaning) => {}
                    _ = worker.run(&power) => {}
                }
                model.unload_after(Duration::ZERO);
            }
        };
        tokio::select! {
            _ = shutdown.recv() => {}
            _ = work => {}
        }
    })
}

/// Preparing can wait; a hot Mac or a low battery cannot.
fn may_work(power: &PowerState) -> bool {
    !power.os_low_power
        && !matches!(
            power.thermal_state,
            ThermalState::Serious | ThermalState::Critical
        )
}

struct MeaningWorker {
    db: Arc<DatabaseManager>,
    model: Arc<SharedMeaningModel>,
    failures: HashMap<Moment, u32>,
    /// Moments that failed too often.
    given_up: HashSet<Moment>,
    done: WorkDone,
    last_report: Instant,
}

/// Work since the last log line.
#[derive(Debug, Default, PartialEq)]
struct WorkDone {
    moments: usize,
    pieces: usize,
    model_time: Duration,
}

impl MeaningWorker {
    fn new(db: Arc<DatabaseManager>, model: Arc<SharedMeaningModel>) -> Self {
        Self {
            db,
            model,
            failures: HashMap::new(),
            given_up: HashSet::new(),
            done: WorkDone::default(),
            last_report: Instant::now(),
        }
    }

    async fn run(&mut self, power: &PowerManagerHandle) {
        while let Err(error) = self.model.download().await {
            warn!("search by meaning: the model could not be downloaded, trying again in 20 minutes: {error:#}");
            tokio::time::sleep(MODEL_RETRY).await;
        }
        loop {
            self.report().await;
            let read = if may_work(&power.current_state().await) {
                self.db.pending_meaning_moments(MOMENTS_PER_BATCH, &self.given_up).await
            } else {
                Ok(Vec::new())
            };
            let batch = match read {
                Ok(batch) => batch,
                Err(error) => {
                    warn!("search by meaning: could not read the waiting moments: {error}");
                    tokio::time::sleep(DATABASE_RETRY).await;
                    continue;
                }
            };
            if batch.is_empty() {
                self.model.unload_after(UNLOAD_AFTER_IDLE);
                tokio::time::sleep(POLL_INTERVAL).await;
                continue;
            }
            // Loaded apart from the texts, so a broken model is not counted as
            // a failure of every moment.
            if let Err(error) = self.model.load().await {
                warn!("search by meaning: the model did not load, trying again in 20 minutes: {error:#}");
                tokio::time::sleep(MODEL_RETRY).await;
                continue;
            }
            if let Err(error) = self.prepare(batch).await {
                warn!("search by meaning: could not store the prepared moments: {error}");
                tokio::time::sleep(DATABASE_RETRY).await;
            }
        }
    }

    /// Prepares and stores one batch.
    async fn prepare(&mut self, batch: Vec<PendingMoment>) -> Result<(), sqlx::Error> {
        let mut prepared = Vec::with_capacity(batch.len());
        let mut in_this_batch = HashSet::new();
        for pending in batch {
            let moment = pending.moment;
            match self.vectors(pending, &in_this_batch).await? {
                Ok(ready) => {
                    let new = ready.pieces.iter().filter(|(_, vector)| vector.is_some());
                    in_this_batch.extend(new.map(|(key, _)| *key));
                    prepared.push(ready);
                }
                Err(error) => {
                    let failures = self.failures.entry(moment).or_default();
                    *failures += 1;
                    if *failures == MAX_FAILURES {
                        self.failures.remove(&moment);
                        self.given_up.insert(moment);
                        warn!("search by meaning: {moment:?} failed {MAX_FAILURES} times and waits for the next start: {error:#}");
                    }
                }
            }
        }
        self.done.moments += self.db.store_meaning(&prepared).await?;
        self.done.pieces += in_this_batch.len();
        for ready in &prepared {
            self.failures.remove(&ready.moment);
        }
        Ok(())
    }

    /// The outer error is the database's, the inner one the model's. `earlier`
    /// holds the pieces that this batch stores before this moment.
    async fn vectors(
        &mut self,
        pending: PendingMoment,
        earlier: &HashSet<misa_db::PieceKey>,
    ) -> Result<Result<PreparedMoment>, sqlx::Error> {
        // Answers never show Misa's own windows, so they get no pieces.
        let own_window = pending.app_name.as_deref().is_some_and(is_misa_app);
        let pieces = if own_window {
            Vec::new()
        } else {
            cut_into_pieces(&pending.text, MeaningModel::ID)
        };
        let keys: Vec<_> = pieces.iter().map(|piece| piece.key.0).collect();
        let stored = self.db.stored_meaning_pieces(&keys).await?;

        let mut ready = Vec::with_capacity(pieces.len());
        for piece in pieces {
            let key = piece.key.0;
            if stored.contains(&key) || earlier.contains(&key) {
                ready.push((key, None));
                continue;
            }
            let started = Instant::now();
            let vector = match self.model.vector(piece.text).await {
                Ok(vector) => vector,
                Err(error) => return Ok(Err(error)),
            };
            let busy = started.elapsed();
            self.done.model_time += busy;
            ready.push((key, Some(vector)));
            // The model runs on two threads. Resting as long as it ran keeps
            // the average at one processor core.
            tokio::time::sleep(busy).await;
        }
        Ok(Ok(PreparedMoment {
            moment: pending.moment,
            text: pending.text,
            pieces: ready,
        }))
    }

    /// One log line an hour, with counts only.
    async fn report(&mut self) {
        if self.last_report.elapsed() < REPORT_INTERVAL {
            return;
        }
        self.last_report = Instant::now();
        let done = std::mem::take(&mut self.done);
        if done == WorkDone::default() {
            return;
        }
        match self.db.count_pending_meaning_moments().await {
            Ok(waiting) => info!(
                "search by meaning: prepared {} moments, {} new pieces, {:.0} s of model time, {} waiting",
                done.moments,
                done.pieces,
                done.model_time.as_secs_f64(),
                waiting
            ),
            Err(error) => warn!("search by meaning: could not count the waiting moments: {error}"),
        }
    }
}

#[cfg(test)]
mod tests;
