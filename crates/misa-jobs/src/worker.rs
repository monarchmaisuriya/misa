//! Runs queued jobs: one registered handler per job kind.
//!
//! The worker claims due jobs up to each kind's concurrency limit and runs
//! each handler in its own task. While a handler runs, the worker renews the
//! job's lease every third of the lease. When a renew finds the job lost
//! (cancelled, or its lease ran out and it was claimed again), the worker
//! stops the handler and drops its result. A handler that panics counts as a
//! failed run. On shutdown the worker stops claiming, asks running handlers to
//! stop, waits up to a grace period, and hands unfinished jobs back to the
//! queue without using up a run.
//!
//! When idle, the worker waits for the queue's wake signal or the next due
//! job, whichever is first, and sweeps expired leases every `sweep_every`.
//! Waiting reads the database but never writes it.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use serde_json::Value;
use tokio::sync::watch;
use tokio::task::JoinSet;

use crate::queue::{Claimed, FailOutcome, Queue, RetryPolicy};

/// A handler's error. `permanent` errors are not retried. A `later` error
/// is not a failure: the job waits until that time and keeps its runs.
#[derive(Debug, Clone)]
pub struct JobError {
    pub message: String,
    pub permanent: bool,
    /// Unix milliseconds to run again at, without using a run.
    pub later: Option<i64>,
}

impl JobError {
    pub fn retry(message: impl Into<String>) -> Self {
        JobError { message: message.into(), permanent: false, later: None }
    }
    pub fn permanent(message: impl Into<String>) -> Self {
        JobError { message: message.into(), permanent: true, later: None }
    }
    pub fn later(run_after_ms: i64, reason: impl Into<String>) -> Self {
        JobError { message: reason.into(), permanent: false, later: Some(run_after_ms) }
    }
}

/// What a handler gets besides its payload.
#[derive(Clone)]
pub struct JobContext {
    pub id: i64,
    /// 1 on the first run.
    pub attempt: u32,
    /// Turns true when the handler should stop: the job was cancelled or lost,
    /// or Misa is shutting down. A handler that ignores it is stopped anyway
    /// after the grace period.
    pub stop: watch::Receiver<bool>,
}

pub type JobFuture = Pin<Box<dyn Future<Output = std::result::Result<Option<Value>, JobError>> + Send>>;

/// Runs one job. Gets the payload and returns an optional short result.
pub trait Handler: Send + Sync + 'static {
    fn run(&self, ctx: JobContext, payload: Value) -> JobFuture;
}

impl<F, Fut> Handler for F
where
    F: Fn(JobContext, Value) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = std::result::Result<Option<Value>, JobError>> + Send + 'static,
{
    fn run(&self, ctx: JobContext, payload: Value) -> JobFuture {
        Box::pin(self(ctx, payload))
    }
}

/// How one job kind runs.
#[derive(Debug, Clone)]
pub struct KindSpec {
    pub kind: String,
    /// Most jobs of this kind running at once. At least 1.
    pub concurrency: u32,
    pub retry: RetryPolicy,
    /// How long a claim lasts without a renew.
    pub lease: Duration,
}

impl KindSpec {
    /// One at a time, the default retry policy, a 60 s lease.
    pub fn new(kind: impl Into<String>) -> Self {
        KindSpec {
            kind: kind.into(),
            concurrency: 1,
            retry: RetryPolicy::default(),
            lease: Duration::from_secs(60),
        }
    }
}

/// Worker timing.
#[derive(Debug, Clone, Copy)]
pub struct WorkerTiming {
    /// How often expired leases are swept back into the queue.
    pub sweep_every: Duration,
    /// How long running handlers get to stop on shutdown.
    pub shutdown_grace: Duration,
    /// Wait after a database error before the next try.
    pub db_backoff: Duration,
    /// How long a finished job's row is kept before it is deleted.
    pub keep_finished: Duration,
    /// How often finished rows older than `keep_finished` are deleted.
    pub cleanup_every: Duration,
}

/// Seconds running handlers get to stop when Misa shuts down.
pub const SHUTDOWN_GRACE_SECS: u64 = 7;

impl Default for WorkerTiming {
    fn default() -> Self {
        WorkerTiming {
            sweep_every: Duration::from_secs(30),
            // Shorter than the plugin registry's stop grace, so the worker
            // can hand unfinished jobs back before the registry aborts it.
            shutdown_grace: Duration::from_secs(SHUTDOWN_GRACE_SECS),
            db_backoff: Duration::from_secs(5),
            keep_finished: Duration::from_secs(30 * 24 * 60 * 60),
            cleanup_every: Duration::from_secs(60 * 60),
        }
    }
}

struct Kind {
    spec: KindSpec,
    handler: Arc<dyn Handler>,
}

/// Registers handlers, then runs until shutdown.
pub struct Worker {
    queue: Queue,
    kinds: HashMap<String, Arc<Kind>>,
    timing: WorkerTiming,
    /// Turns of the main loop; lets tests prove an idle worker is not spinning.
    turns: Arc<std::sync::atomic::AtomicU64>,
    /// Kinds handed over by plugins, read again on every turn.
    source: Option<KindSource>,
}

/// The job kinds of the plugins that are on right now.
pub type KindSource = Arc<dyn Fn() -> Vec<(KindSpec, Arc<dyn Handler>)> + Send + Sync>;

pub fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

impl Worker {
    pub fn new(queue: Queue, timing: WorkerTiming) -> Self {
        Worker { queue, kinds: HashMap::new(), timing, turns: Default::default(), source: None }
    }

    /// Adds a handler. A second handler for the same kind is refused, so two
    /// plugins can never both claim one kind.
    pub fn register(&mut self, spec: KindSpec, handler: impl Handler) -> Result<()> {
        self.register_shared(spec, Arc::new(handler))
    }

    /// `register` for a handler already shared, as plugins hand theirs over.
    pub fn register_shared(&mut self, spec: KindSpec, handler: Arc<dyn Handler>) -> Result<()> {
        anyhow::ensure!(spec.concurrency >= 1, "job kind {:?}: concurrency must be at least 1", spec.kind);
        anyhow::ensure!(!spec.lease.is_zero(), "job kind {:?}: lease must be longer than 0", spec.kind);
        anyhow::ensure!(
            !self.kinds.contains_key(&spec.kind),
            "job kind {:?} already has a handler",
            spec.kind
        );
        let kind = spec.kind.clone();
        self.kinds.insert(kind, Arc::new(Kind { spec, handler }));
        Ok(())
    }

    /// Also runs the kinds `source` returns. They are read again on every
    /// turn, so a kind whose plugin is turned off is no longer claimed, and
    /// one turned on is claimed from the next turn. Call `wake` on the
    /// queue's wake signal after a change so the turn starts at once.
    pub fn follow(&mut self, source: KindSource) {
        self.source = Some(source);
    }

    /// The kinds to claim this turn. A source kind that is invalid or
    /// clashes with one already present is skipped and logged.
    fn current_kinds(&self) -> Vec<Arc<Kind>> {
        let mut kinds: Vec<Arc<Kind>> = self.kinds.values().cloned().collect();
        let Some(source) = &self.source else { return kinds };
        for (spec, handler) in source() {
            if spec.concurrency == 0 || spec.lease.is_zero() {
                tracing::error!("jobs: kind {:?} has no concurrency or no lease; not running it", spec.kind);
            } else if kinds.iter().any(|k| k.spec.kind == spec.kind) {
                tracing::error!("jobs: kind {:?} has two handlers; running only the first", spec.kind);
            } else {
                kinds.push(Arc::new(Kind { spec, handler }));
            }
        }
        kinds
    }

    /// Deletes finished jobs older than `keep_finished`. A failure is logged
    /// and tried again at the next cleanup; it never stops the worker.
    async fn delete_old_finished(&self) {
        let cutoff = now_ms() - i64::try_from(self.timing.keep_finished.as_millis()).unwrap_or(i64::MAX);
        match self.queue.delete_finished_before(cutoff).await {
            Ok(0) => {}
            Ok(deleted) => tracing::info!(deleted, "jobs: deleted finished jobs older than the keep time"),
            Err(e) => tracing::error!("jobs: could not delete old finished jobs: {e:#}"),
        }
    }

    /// Runs until `shutdown` turns true. Returns after running handlers
    /// stopped or the grace period ended; jobs still unfinished go back to
    /// the queue.
    pub async fn run(self, mut shutdown: watch::Receiver<bool>) -> Result<()> {
        let wake = self.queue.wake_signal();
        let (stop_all_tx, stop_all_rx) = watch::channel(false);
        let mut running: JoinSet<()> = JoinSet::new();
        let mut running_per_kind: HashMap<String, u32> = HashMap::new();
        let (done_tx, mut done_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        // Jobs this worker's handlers are running now.
        let held: Arc<std::sync::Mutex<std::collections::HashSet<i64>>> = Arc::default();
        // Each running job's kind, and the switch that hands it back when its
        // kind is no longer run (its plugin was turned off).
        let hand_backs: Arc<std::sync::Mutex<HashMap<i64, (String, watch::Sender<bool>)>>> = Arc::default();

        // At start this worker holds nothing, so every expired lease belongs
        // to a run that ended with the old process.
        match self.queue.recover_expired(now_ms(), &[]).await {
            Ok(0) => {}
            Ok(recovered) => tracing::info!(recovered, "jobs: put jobs with expired leases back in the queue"),
            Err(e) => tracing::error!("jobs: could not recover expired leases at start: {e:#}"),
        }
        match self.queue.delete_superseded().await {
            Ok(0) => {}
            Ok(deleted) => tracing::info!(deleted, "jobs: deleted failed jobs that a newer job replaced"),
            Err(e) => tracing::error!("jobs: could not delete replaced failed jobs: {e:#}"),
        }
        let mut next_sweep = tokio::time::Instant::now() + self.timing.sweep_every;
        self.delete_old_finished().await;
        let mut next_cleanup = tokio::time::Instant::now() + self.timing.cleanup_every;

        loop {
            if *shutdown.borrow() {
                break;
            }
            self.turns.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            // Register interest before reading the queue, so an enqueue that
            // lands between the read and the wait still wakes this loop.
            let notified = wake.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();

            // A database error (busy past its timeout, disk full) must not end
            // the worker: log it, wait `db_backoff`, and try again.
            let kinds = self.current_kinds();
            for (job_id, (kind, hand_back)) in hand_backs.lock().unwrap_or_else(|p| p.into_inner()).iter() {
                if !kinds.iter().any(|k| &k.spec.kind == kind) && !*hand_back.borrow() {
                    tracing::info!(job = job_id, kind = %kind, "jobs: kind is no longer run; handing its job back");
                    let _ = hand_back.send(true);
                }
            }
            let planned: Result<tokio::time::Instant> = async {
                for kind in &kinds {
                    let limit = kind.spec.concurrency;
                    while running_per_kind.get(&kind.spec.kind).copied().unwrap_or(0) < limit {
                        let claimed = self
                            .queue
                            .claim(&kind.spec.kind, limit, kind.spec.lease, now_ms())
                            .await?;
                        let Some(job) = claimed else { break };
                        let job_id = job.id;
                        held.lock().unwrap_or_else(|p| p.into_inner()).insert(job_id);
                        *running_per_kind.entry(kind.spec.kind.clone()).or_default() += 1;
                        let (hand_back_tx, hand_back_rx) = watch::channel(false);
                        hand_backs
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .insert(job_id, (kind.spec.kind.clone(), hand_back_tx));
                        let fut = run_one(
                            self.queue.clone(),
                            kind.clone(),
                            job,
                            stop_all_rx.clone(),
                            hand_back_rx,
                            self.timing.shutdown_grace,
                        );
                        let done_tx = done_tx.clone();
                        let name = kind.spec.kind.clone();
                        let held = held.clone();
                        let hand_backs = hand_backs.clone();
                        running.spawn(async move {
                            fut.await;
                            held.lock().unwrap_or_else(|p| p.into_inner()).remove(&job_id);
                            hand_backs.lock().unwrap_or_else(|p| p.into_inner()).remove(&job_id);
                            let _ = done_tx.send(name);
                        });
                    }
                }

                // Only kinds with a free slot: a full kind is woken by a job
                // finishing, so its due jobs must not turn this wait into a spin.
                let names: Vec<&str> = kinds
                    .iter()
                    .filter(|k| running_per_kind.get(&k.spec.kind).copied().unwrap_or(0) < k.spec.concurrency)
                    .map(|k| k.spec.kind.as_str())
                    .collect();
                let next_due = self.queue.next_due_ms(&names).await?;
                let mut deadline = next_sweep;
                if let Some(due) = next_due {
                    let wait = Duration::from_millis(due.saturating_sub(now_ms()).max(0) as u64);
                    deadline = deadline.min(tokio::time::Instant::now() + wait);
                }
                Ok(deadline)
            }
            .await;
            let deadline = match planned {
                Ok(d) => d,
                Err(e) => {
                    tracing::error!("jobs: database error, retrying in {:?}: {e:#}", self.timing.db_backoff);
                    tokio::time::Instant::now() + self.timing.db_backoff
                }
            };

            tokio::select! {
                _ = &mut notified => {}
                _ = tokio::time::sleep_until(deadline) => {}
                Some(name) = done_rx.recv() => {
                    if let Some(n) = running_per_kind.get_mut(&name) { *n = n.saturating_sub(1); }
                }
                Some(joined) = running.join_next(), if !running.is_empty() => {
                    if let Err(e) = joined { tracing::error!("jobs: a job task ended abnormally: {e}"); }
                }
                _ = shutdown.changed() => {}
            }
            // Counts may have several updates waiting.
            while let Ok(name) = done_rx.try_recv() {
                if let Some(n) = running_per_kind.get_mut(&name) {
                    *n = n.saturating_sub(1);
                }
            }
            if tokio::time::Instant::now() >= next_sweep {
                let held: Vec<i64> = held.lock().unwrap_or_else(|p| p.into_inner()).iter().copied().collect();
                match self.queue.recover_expired(now_ms(), &held).await {
                    Ok(0) => {}
                    Ok(recovered) => tracing::warn!(recovered, "jobs: put jobs with expired leases back in the queue"),
                    Err(e) => tracing::error!("jobs: could not recover expired leases: {e:#}"),
                }
                next_sweep = tokio::time::Instant::now() + self.timing.sweep_every;
            }
            if tokio::time::Instant::now() >= next_cleanup {
                self.delete_old_finished().await;
                next_cleanup = tokio::time::Instant::now() + self.timing.cleanup_every;
            }
        }

        let _ = stop_all_tx.send(true);
        while running.join_next().await.is_some() {}
        Ok(())
    }
}

/// Runs one claimed job to its end and records the outcome.
async fn run_one(
    queue: Queue,
    kind: Arc<Kind>,
    job: Claimed,
    mut stop_all: watch::Receiver<bool>,
    mut hand_back: watch::Receiver<bool>,
    grace: Duration,
) {
    let (stop_tx, stop_rx) = watch::channel(false);
    let ctx = JobContext { id: job.id, attempt: job.attempts, stop: stop_rx };
    let mut handler = tokio::spawn(kind.handler.run(ctx, job.payload.clone()));
    // If this future is dropped (the jobs plugin was aborted), the handler
    // must not keep running detached from the queue.
    let _abort_handler = AbortOnDrop(handler.abort_handle());
    let renew_every = kind.spec.lease / 3;
    let mut renew = tokio::time::interval_at(tokio::time::Instant::now() + renew_every, renew_every);

    enum End {
        Finished(std::result::Result<std::result::Result<Option<Value>, JobError>, tokio::task::JoinError>),
        Lost,
        Shutdown,
    }

    let end = loop {
        tokio::select! {
            res = &mut handler => break End::Finished(res),
            _ = renew.tick() => match queue.renew(&job, kind.spec.lease, now_ms()).await {
                Ok(true) => {}
                Ok(false) => break End::Lost,
                // A failed renew is not proof the job was lost; the lease
                // still has two thirds left, so try again next tick.
                Err(e) => tracing::warn!(job = job.id, "jobs: lease renew failed: {e:#}"),
            },
            _ = stop_all.changed() => break End::Shutdown,
            // Its kind stopped being run: hand it back like at shutdown, so it
            // runs again, unspent, when the kind is run again.
            _ = hand_back.changed() => break End::Shutdown,
        }
    };

    match end {
        End::Finished(Ok(Ok(result))) => match queue.succeed(&job, result.as_ref(), now_ms()).await {
            Ok(true) => tracing::info!(job = job.id, kind = %kind.spec.kind, "jobs: job succeeded"),
            Ok(false) => tracing::warn!(job = job.id, "jobs: job finished after it was lost; result dropped"),
            Err(e) => tracing::error!(job = job.id, "jobs: could not record success: {e:#}"),
        },
        End::Finished(Ok(Err(JobError { later: Some(run_after_ms), message, .. }))) => {
            match queue.defer(&job, run_after_ms, now_ms()).await {
                Ok(true) => tracing::info!(job = job.id, kind = %kind.spec.kind, run_after_ms, "jobs: job waits: {message}"),
                Ok(false) => tracing::warn!(job = job.id, "jobs: job asked to wait after it was lost"),
                Err(e) => tracing::error!(job = job.id, "jobs: could not hold the job: {e:#}"),
            }
        }
        End::Finished(Ok(Err(err))) => record_failure(&queue, &kind, &job, &err.message, err.permanent).await,
        End::Finished(Err(join_err)) => {
            let msg = if join_err.is_panic() { "handler panicked" } else { "handler task ended" };
            record_failure(&queue, &kind, &job, msg, false).await;
        }
        End::Lost => {
            tracing::warn!(job = job.id, "jobs: job was cancelled or lost its lease; stopping its handler");
            stop_handler(stop_tx, handler, grace).await;
        }
        End::Shutdown => {
            let _ = stop_tx.send(true);
            match tokio::time::timeout(grace, &mut handler).await {
                Ok(Ok(Ok(result))) => {
                    if let Err(e) = queue.succeed(&job, result.as_ref(), now_ms()).await {
                        tracing::error!(job = job.id, "jobs: could not record success: {e:#}");
                    }
                }
                other => {
                    if other.is_err() {
                        handler.abort();
                    }
                    match queue.release(&job, now_ms()).await {
                        Ok(_) => tracing::info!(job = job.id, "jobs: job handed back for the next start"),
                        Err(e) => tracing::error!(job = job.id, "jobs: could not hand the job back: {e:#}"),
                    }
                }
            }
        }
    }
}

struct AbortOnDrop(tokio::task::AbortHandle);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn stop_handler(
    stop_tx: watch::Sender<bool>,
    mut handler: tokio::task::JoinHandle<std::result::Result<Option<Value>, JobError>>,
    grace: Duration,
) {
    let _ = stop_tx.send(true);
    if tokio::time::timeout(grace, &mut handler).await.is_err() {
        handler.abort();
    }
}

async fn record_failure(queue: &Queue, kind: &Kind, job: &Claimed, message: &str, permanent: bool) {
    match queue.fail(job, message, kind.spec.retry, permanent, now_ms()).await {
        Ok(FailOutcome::Retrying { run_after_ms }) => tracing::warn!(
            job = job.id, kind = %kind.spec.kind, attempt = job.attempts, run_after_ms,
            "jobs: job failed, will retry: {message}"
        ),
        Ok(FailOutcome::Failed) => tracing::error!(
            job = job.id, kind = %kind.spec.kind, attempt = job.attempts,
            "jobs: job failed: {message}"
        ),
        Ok(FailOutcome::Lost) => tracing::warn!(job = job.id, "jobs: job failed after it was lost"),
        Err(e) => tracing::error!(job = job.id, "jobs: could not record failure: {e:#}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::queue::{JobState, NewJob};
    use misa_db::DatabaseManager;
    use serde_json::json;
    use std::sync::atomic::{AtomicU32, Ordering};

    async fn queue() -> Queue {
        let db = DatabaseManager::new("sqlite::memory:", Default::default()).await.unwrap();
        Queue::new(Arc::new(db))
    }

    fn fast() -> WorkerTiming {
        WorkerTiming {
            sweep_every: Duration::from_millis(100),
            shutdown_grace: Duration::from_millis(300),
            db_backoff: Duration::from_millis(50),
            keep_finished: Duration::from_secs(30 * 24 * 60 * 60),
            cleanup_every: Duration::from_millis(100),
        }
    }

    fn new_job(kind: &str, max_attempts: u32) -> NewJob {
        NewJob { kind: kind.into(), payload: json!({"n": 1}), max_attempts, dedupe_key: None, run_after_ms: 0 }
    }

    async fn wait_for_state(q: &Queue, id: i64, want: JobState) -> crate::queue::JobRow {
        for _ in 0..200 {
            let rows = q.list(None, 100).await.unwrap();
            if let Some(r) = rows.into_iter().find(|r| r.id == id && r.state == want) {
                return r;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("job {id} never reached {want:?}: {:?}", q.list(None, 100).await.unwrap());
    }

    fn start(worker: Worker) -> (watch::Sender<bool>, tokio::task::JoinHandle<Result<()>>) {
        let (tx, rx) = watch::channel(false);
        (tx, tokio::spawn(worker.run(rx)))
    }

    #[tokio::test]
    async fn aborting_the_worker_also_stops_its_running_handlers() {
        let q = queue().await;
        let mut w = Worker::new(q.clone(), fast());
        let ticks = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let counter = ticks.clone();
        w.register(KindSpec::new("tick"), move |_ctx: JobContext, _p: Value| {
            let counter = counter.clone();
            async move {
                loop {
                    counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            }
        })
        .unwrap();
        let (_stop, task) = start(w);
        let id = q.enqueue(&new_job("tick", 1), now_ms()).await.unwrap().id();
        wait_for_state(&q, id, JobState::Running).await;
        task.abort();
        let _ = task.await;
        tokio::time::sleep(Duration::from_millis(30)).await;
        let after_abort = ticks.load(std::sync::atomic::Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(ticks.load(std::sync::atomic::Ordering::SeqCst), after_abort, "the handler kept running detached");
    }

    #[tokio::test]
    async fn a_job_asked_to_wait_runs_again_later_without_using_a_run() {
        let q = queue().await;
        let calls = Arc::new(AtomicU32::new(0));
        let counter = calls.clone();
        let mut w = Worker::new(q.clone(), fast());
        w.register(KindSpec::new("wait"), move |_ctx: JobContext, _p: Value| {
            let counter = counter.clone();
            async move {
                if counter.fetch_add(1, Ordering::SeqCst) == 0 {
                    return Err(JobError::later(now_ms() + 150, "not yet"));
                }
                Ok(None)
            }
        })
        .unwrap();
        let (stop, task) = start(w);
        let id = q.enqueue(&new_job("wait", 1), now_ms()).await.unwrap().id();
        let row = wait_for_state(&q, id, JobState::Succeeded).await;
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(row.attempts, 1, "waiting used no run");
        assert_eq!(row.last_error, None, "waiting is not a failure");
        stop.send(true).unwrap();
        task.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn a_queued_job_runs_and_its_result_is_saved() {
        let q = queue().await;
        let mut w = Worker::new(q.clone(), fast());
        w.register(KindSpec::new("echo"), |_ctx: JobContext, p: Value| async move { Ok(Some(p)) }).unwrap();
        let (stop, task) = start(w);
        let id = q.enqueue(&new_job("echo", 1), now_ms()).await.unwrap().id();
        let row = wait_for_state(&q, id, JobState::Succeeded).await;
        assert_eq!(row.result, Some(json!({"n": 1})));
        stop.send(true).unwrap();
        task.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn a_failing_job_is_retried_then_succeeds() {
        let q = queue().await;
        let calls = Arc::new(AtomicU32::new(0));
        let mut w = Worker::new(q.clone(), fast());
        let mut spec = KindSpec::new("flaky");
        spec.retry = RetryPolicy {
            max_attempts: 3,
            first_backoff: Duration::from_millis(10),
            max_backoff: Duration::from_millis(10),
        };
        let c = calls.clone();
        w.register(spec, move |ctx: JobContext, _p: Value| {
            let c = c.clone();
            async move {
                c.fetch_add(1, Ordering::SeqCst);
                if ctx.attempt < 2 { Err(JobError::retry("first try fails")) } else { Ok(None) }
            }
        })
        .unwrap();
        let (stop, task) = start(w);
        let id = q.enqueue(&new_job("flaky", 3), now_ms()).await.unwrap().id();
        let row = wait_for_state(&q, id, JobState::Succeeded).await;
        assert_eq!((row.attempts, calls.load(Ordering::SeqCst)), (2, 2));
        stop.send(true).unwrap();
        task.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn an_invalid_payload_fails_at_once_without_retries() {
        let q = queue().await;
        let mut w = Worker::new(q.clone(), fast());
        w.register(KindSpec::new("needs_day"), |_ctx: JobContext, p: Value| async move {
            p.get("day").and_then(Value::as_str).ok_or_else(|| JobError::permanent("payload has no day"))?;
            Ok(None)
        })
        .unwrap();
        let (stop, task) = start(w);
        let id = q.enqueue(&new_job("needs_day", 5), now_ms()).await.unwrap().id();
        let row = wait_for_state(&q, id, JobState::Failed).await;
        assert_eq!((row.attempts, row.last_error.as_deref()), (1, Some("payload has no day")));
        stop.send(true).unwrap();
        task.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn a_panicking_handler_counts_as_a_failed_run_and_the_worker_keeps_going() {
        let q = queue().await;
        let mut w = Worker::new(q.clone(), fast());
        w.register(KindSpec::new("boom"), |_ctx: JobContext, _p: Value| async move {
            if true {
                panic!("handler bug");
            }
            Ok(None)
        })
        .unwrap();
        w.register(KindSpec::new("echo"), |_ctx: JobContext, p: Value| async move { Ok(Some(p)) }).unwrap();
        let (stop, task) = start(w);
        let bad = q.enqueue(&new_job("boom", 1), now_ms()).await.unwrap().id();
        let row = wait_for_state(&q, bad, JobState::Failed).await;
        assert_eq!(row.last_error.as_deref(), Some("handler panicked"));
        let good = q.enqueue(&new_job("echo", 1), now_ms()).await.unwrap().id();
        wait_for_state(&q, good, JobState::Succeeded).await;
        stop.send(true).unwrap();
        task.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn concurrency_one_never_runs_two_jobs_of_a_kind_at_once() {
        let q = queue().await;
        let now = Arc::new(AtomicU32::new(0));
        let peak = Arc::new(AtomicU32::new(0));
        let mut w = Worker::new(q.clone(), fast());
        let (n, p) = (now.clone(), peak.clone());
        w.register(KindSpec::new("one"), move |_ctx: JobContext, _p: Value| {
            let (n, p) = (n.clone(), p.clone());
            async move {
                let cur = n.fetch_add(1, Ordering::SeqCst) + 1;
                p.fetch_max(cur, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(30)).await;
                n.fetch_sub(1, Ordering::SeqCst);
                Ok(None)
            }
        })
        .unwrap();
        let (stop, task) = start(w);
        let mut ids = vec![];
        for _ in 0..4 {
            ids.push(q.enqueue(&new_job("one", 1), now_ms()).await.unwrap().id());
        }
        for id in ids {
            wait_for_state(&q, id, JobState::Succeeded).await;
        }
        assert_eq!(peak.load(Ordering::SeqCst), 1);
        stop.send(true).unwrap();
        task.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn cancelling_a_running_job_stops_its_handler_and_drops_the_result() {
        let q = queue().await;
        let stopped = Arc::new(AtomicU32::new(0));
        let mut w = Worker::new(q.clone(), fast());
        let mut spec = KindSpec::new("slow");
        spec.lease = Duration::from_millis(90); // renew every 30 ms
        let st = stopped.clone();
        w.register(spec, move |mut ctx: JobContext, _p: Value| {
            let st = st.clone();
            async move {
                let _ = ctx.stop.wait_for(|s| *s).await;
                st.store(1, Ordering::SeqCst);
                Ok(Some(json!("should be dropped")))
            }
        })
        .unwrap();
        let (stop, task) = start(w);
        let id = q.enqueue(&new_job("slow", 1), now_ms()).await.unwrap().id();
        wait_for_state(&q, id, JobState::Running).await;
        assert!(q.cancel(id, now_ms()).await.unwrap());
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(stopped.load(Ordering::SeqCst), 1, "the handler was told to stop before shutdown");
        let row = wait_for_state(&q, id, JobState::Cancelled).await;
        assert_eq!(row.result, None);
        stop.send(true).unwrap();
        task.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn a_full_kind_with_due_jobs_does_not_spin() {
        let q = queue().await;
        let mut timing = fast();
        timing.sweep_every = Duration::from_secs(60);
        let mut w = Worker::new(q.clone(), timing);
        let turns = w.turns.clone();
        w.register(KindSpec::new("one"), |_ctx: JobContext, _p: Value| async move {
            tokio::time::sleep(Duration::from_millis(400)).await;
            Ok(None)
        })
        .unwrap();
        q.enqueue(&new_job("one", 1), now_ms()).await.unwrap();
        q.enqueue(&new_job("one", 1), now_ms()).await.unwrap();
        let (stop, task) = start(w);
        tokio::time::sleep(Duration::from_millis(300)).await;
        // One job runs and one waits; the loop should be asleep, not polling.
        assert!(turns.load(Ordering::Relaxed) < 10, "loop turned {} times", turns.load(Ordering::Relaxed));
        stop.send(true).unwrap();
        task.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn shutdown_hands_an_unfinished_job_back_without_using_its_run() {
        let q = queue().await;
        let mut w = Worker::new(q.clone(), fast());
        w.register(KindSpec::new("stuck"), |_ctx: JobContext, _p: Value| async move {
            // Ignores the stop signal; the worker must give up after the grace.
            tokio::time::sleep(Duration::from_secs(3600)).await;
            Ok(None)
        })
        .unwrap();
        let (stop, task) = start(w);
        let id = q.enqueue(&new_job("stuck", 1), now_ms()).await.unwrap().id();
        wait_for_state(&q, id, JobState::Running).await;
        stop.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(5), task).await.expect("worker stopped").unwrap().unwrap();
        let row = wait_for_state(&q, id, JobState::Queued).await;
        assert_eq!(row.attempts, 0);
    }

    #[tokio::test]
    async fn the_worker_deletes_finished_jobs_older_than_the_keep_time() {
        let q = queue().await;
        let lease = Duration::from_secs(60);
        let old = q.enqueue(&new_job("old", 1), 0).await.unwrap().id();
        let c = q.claim("old", 1, lease, 1_000).await.unwrap().unwrap();
        q.succeed(&c, None, 2_000).await.unwrap();
        let now = now_ms();
        let recent = q.enqueue(&new_job("recent", 1), now).await.unwrap().id();
        let c = q.claim("recent", 1, lease, now).await.unwrap().unwrap();
        q.succeed(&c, None, now).await.unwrap();

        let (stop, task) = start(Worker::new(q.clone(), fast()));
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while q.state_of(old).await.unwrap().is_some() {
            assert!(tokio::time::Instant::now() < deadline, "the old finished job was never deleted");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(q.state_of(recent).await.unwrap(), Some(JobState::Succeeded), "a job finished just now is kept");
        stop.send(true).unwrap();
        task.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn a_running_job_is_handed_back_unspent_when_its_plugin_is_turned_off() {
        let q = queue().await;
        let on = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let runs = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let mut w = Worker::new(q.clone(), fast());
        let (source_on, source_runs) = (on.clone(), runs.clone());
        w.follow(Arc::new(move || {
            if !source_on.load(std::sync::atomic::Ordering::SeqCst) {
                return Vec::new();
            }
            let runs = source_runs.clone();
            let handler: Arc<dyn Handler> = Arc::new(move |_ctx: JobContext, _p: Value| {
                let runs = runs.clone();
                async move {
                    // The second run finishes; the first ignores the stop
                    // signal, so the worker must hand it back after the grace.
                    if runs.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                        tokio::time::sleep(Duration::from_secs(3600)).await;
                    }
                    Ok(None)
                }
            });
            vec![(KindSpec::new("plugin-kind"), handler)]
        }));
        let (stop, task) = start(w);
        let id = q.enqueue(&new_job("plugin-kind", 1), now_ms()).await.unwrap().id();
        wait_for_state(&q, id, JobState::Running).await;

        on.store(false, std::sync::atomic::Ordering::SeqCst);
        q.wake_signal().notify_one();
        let row = wait_for_state(&q, id, JobState::Queued).await;
        assert_eq!(row.attempts, 0, "handing back does not use up the job's one run");
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(q.state_of(id).await.unwrap(), Some(JobState::Queued), "an off kind is not claimed again");

        on.store(true, std::sync::atomic::Ordering::SeqCst);
        q.wake_signal().notify_one();
        wait_for_state(&q, id, JobState::Succeeded).await;
        stop.send(true).unwrap();
        task.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn a_start_deletes_failed_jobs_that_a_newer_job_replaced() {
        let db = Arc::new(DatabaseManager::new("sqlite::memory:", Default::default()).await.unwrap());
        let q = Queue::new(db.clone());
        let mut old = new_job("echo", 1);
        old.dedupe_key = Some("same-work".into());
        let old = q.enqueue(&old, now_ms()).await.unwrap().id();
        assert!(q.cancel(old, now_ms()).await.unwrap());
        // A row written before queuing replaced failed jobs: same work, newer job.
        sqlx::query(
            "INSERT INTO jobs (kind, payload, state, max_attempts, run_after, dedupe_key, created_at, updated_at)
             VALUES ('other-kind', '{}', 'queued', 1, 9000000000000000, 'same-work', 0, 0)",
        )
        .execute(&db.pool)
        .await
        .unwrap();
        let (stop, task) = start(Worker::new(q.clone(), fast()));
        for _ in 0..200 {
            if q.state_of(old).await.unwrap().is_none() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(q.state_of(old).await.unwrap(), None, "the replaced job is deleted at start");
        assert_eq!(q.list(None, 100).await.unwrap().len(), 1, "the newer job stays");
        stop.send(true).unwrap();
        task.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn a_job_left_running_by_a_crash_is_picked_up_on_the_next_start() {
        let q = queue().await;
        let id = q.enqueue(&new_job("echo", 2), now_ms()).await.unwrap().id();
        // A previous process claimed it with a short lease and died.
        q.claim("echo", 1, Duration::from_millis(1), now_ms()).await.unwrap().unwrap();
        tokio::time::sleep(Duration::from_millis(5)).await;
        let mut w = Worker::new(q.clone(), fast());
        w.register(KindSpec::new("echo"), |_ctx: JobContext, p: Value| async move { Ok(Some(p)) }).unwrap();
        let (stop, task) = start(w);
        let row = wait_for_state(&q, id, JobState::Succeeded).await;
        assert_eq!(row.attempts, 2);
        stop.send(true).unwrap();
        task.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn a_database_error_does_not_stop_the_worker() {
        let db = Arc::new(DatabaseManager::new("sqlite::memory:", Default::default()).await.unwrap());
        let q = Queue::new(db.clone());
        let mut w = Worker::new(q, fast());
        w.register(KindSpec::new("k"), |_c: JobContext, _p: Value| async move { Ok(None) }).unwrap();
        // Reads now fail on every turn.
        db.pool.close().await;
        let (stop, task) = start(w);
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!task.is_finished(), "the worker gave up on a database error");
        stop.send(true).unwrap();
        task.await.unwrap().unwrap();
    }

    #[test]
    fn a_kind_cannot_get_two_handlers() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let q = rt.block_on(queue());
        let mut w = Worker::new(q, fast());
        w.register(KindSpec::new("k"), |_c: JobContext, _p: Value| async move { Ok(None) }).unwrap();
        assert!(w.register(KindSpec::new("k"), |_c: JobContext, _p: Value| async move { Ok(None) }).is_err());
    }

    #[tokio::test]
    async fn a_kind_from_a_followed_source_runs_only_while_it_is_offered() {
        use std::sync::atomic::AtomicBool;
        let q = queue().await;
        let on = Arc::new(AtomicBool::new(false));
        let handler: Arc<dyn Handler> = Arc::new(|_c: JobContext, p: Value| async move { Ok(Some(p)) });
        let mut w = Worker::new(q.clone(), fast());
        let (flag, h) = (on.clone(), handler.clone());
        w.follow(Arc::new(move || {
            if flag.load(Ordering::SeqCst) { vec![(KindSpec::new("plug"), h.clone())] } else { Vec::new() }
        }));
        let (stop, task) = start(w);
        let id = q.enqueue(&new_job("plug", 1), now_ms()).await.unwrap().id();
        tokio::time::sleep(Duration::from_millis(400)).await;
        let row = q.list(None, 100).await.unwrap().into_iter().find(|r| r.id == id).unwrap();
        assert_eq!(row.state, JobState::Queued, "a kind that is off must not be claimed");
        on.store(true, Ordering::SeqCst);
        q.wake_signal().notify_one();
        wait_for_state(&q, id, JobState::Succeeded).await;
        stop.send(true).unwrap();
        task.await.unwrap().unwrap();
    }
}
