//! Durable job queue in Misa's database (table `jobs`).
//!
//! A job is queued, then claimed by a worker, which holds a lease on it and
//! renews the lease while its handler runs. A job whose lease runs out goes
//! back to the queue (`recover_expired`), so a crash never loses it.
//!
//! Ownership fence: `claim` returns the job's new `attempts` value as a token.
//! Renew, succeed and fail only change the row while it is still `running`
//! with that same `attempts`. When they change nothing, this worker has lost
//! the job (its lease ran out and it was claimed again, or it was cancelled),
//! and the caller must stop the handler and drop its result. So one job never
//! finishes twice, and never runs twice at the same time.
//!
//! Every write goes through `DatabaseManager::begin_immediate_with_retry`,
//! Misa's single write lock, so the queue never competes with capture writes
//! for SQLite's lock.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use misa_db::DatabaseManager;
use serde_json::Value;
use sqlx::Row;
use tokio::sync::Notify;

/// How a job kind retries after a failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryPolicy {
    /// Most runs of one job, the first included. At least 1.
    pub max_attempts: u32,
    /// Wait before the second run; doubles for each later run.
    pub first_backoff: Duration,
    /// Longest wait between two runs.
    pub max_backoff: Duration,
}

impl RetryPolicy {
    /// Runs once and never retries.
    pub const ONCE: RetryPolicy = RetryPolicy {
        max_attempts: 1,
        first_backoff: Duration::ZERO,
        max_backoff: Duration::ZERO,
    };

    /// Wait after the run numbered `attempts` (1 = first run) failed.
    pub fn backoff_after(&self, attempts: u32) -> Duration {
        let doublings = attempts.saturating_sub(1).min(31);
        self.first_backoff
            .saturating_mul(1u32 << doublings)
            .min(self.max_backoff)
    }
}

impl Default for RetryPolicy {
    /// 3 runs, 30 s then 60 s apart, never more than 1 h.
    fn default() -> Self {
        RetryPolicy {
            max_attempts: 3,
            first_backoff: Duration::from_secs(30),
            max_backoff: Duration::from_secs(3600),
        }
    }
}

/// A job to add to the queue.
#[derive(Debug, Clone)]
pub struct NewJob {
    pub kind: String,
    pub payload: Value,
    pub max_attempts: u32,
    /// When set, the job is not added while another unfinished job has it.
    pub dedupe_key: Option<String>,
    /// Earliest start, Unix ms.
    pub run_after_ms: i64,
}

/// Result of `enqueue`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Enqueued {
    Added(i64),
    /// An unfinished job with the same dedupe key exists; its id.
    AlreadyQueued(i64),
}

impl Enqueued {
    pub fn id(self) -> i64 {
        match self {
            Enqueued::Added(id) | Enqueued::AlreadyQueued(id) => id,
        }
    }
}

/// A job this worker holds. `attempts` is the ownership token.
#[derive(Debug, Clone, PartialEq)]
pub struct Claimed {
    pub id: i64,
    pub kind: String,
    pub payload: Value,
    pub attempts: u32,
    pub max_attempts: u32,
    /// Names this claim; only the worker holding it may change the job.
    pub claim_token: i64,
}

/// State of a job row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum JobState {
    Queued,
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

impl JobState {
    pub fn as_str(self) -> &'static str {
        match self {
            JobState::Queued => "queued",
            JobState::Running => "running",
            JobState::Succeeded => "succeeded",
            JobState::Failed => "failed",
            JobState::Cancelled => "cancelled",
        }
    }

    pub fn parse(s: &str) -> Result<Self> {
        Ok(match s {
            "queued" => JobState::Queued,
            "running" => JobState::Running,
            "succeeded" => JobState::Succeeded,
            "failed" => JobState::Failed,
            "cancelled" => JobState::Cancelled,
            other => bail!("unknown job state {other:?}"),
        })
    }
}

/// One row, as listed.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct JobRow {
    pub id: i64,
    pub kind: String,
    pub state: JobState,
    pub attempts: u32,
    pub max_attempts: u32,
    pub run_after_ms: i64,
    pub dedupe_key: Option<String>,
    pub last_error: Option<String>,
    pub result: Option<Value>,
    pub created_at_ms: i64,
    pub finished_at_ms: Option<i64>,
}

/// What `retry` did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Retried {
    Queued,
    /// The job is not failed or cancelled, or does not exist.
    NotRetryable,
    /// This unfinished job already does the same work.
    HeldBy(i64),
}

/// What `fail` did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailOutcome {
    /// Queued again; earliest start, Unix ms.
    Retrying { run_after_ms: i64 },
    /// No runs left, or the error can never succeed.
    Failed,
    /// This worker no longer held the job; nothing changed.
    Lost,
}

/// The durable queue. Cheap to clone.
#[derive(Clone)]
pub struct Queue {
    db: Arc<DatabaseManager>,
    wake: Arc<Notify>,
}

impl Queue {
    pub fn new(db: Arc<DatabaseManager>) -> Self {
        Queue { db, wake: Arc::new(Notify::new()) }
    }

    /// Signal sent each time a job is added or put back; workers wait on it.
    pub fn wake_signal(&self) -> Arc<Notify> {
        self.wake.clone()
    }

    /// Adds a job, unless an unfinished job has the same dedupe key. A failed
    /// or cancelled job with that key is replaced: the new job is the same
    /// work tried again, so a key never has more than one row to retry.
    pub async fn enqueue(&self, job: &NewJob, now_ms: i64) -> Result<Enqueued> {
        if job.max_attempts == 0 {
            bail!("job {:?}: max_attempts must be at least 1", job.kind);
        }
        let payload = serde_json::to_string(&job.payload)?;
        let mut tx = self.db.begin_immediate_with_retry().await?;
        if let Some(key) = &job.dedupe_key {
            let existing: Option<i64> = sqlx::query_scalar(
                "SELECT id FROM jobs WHERE dedupe_key = ? AND state IN ('queued', 'running')",
            )
            .bind(key)
            .fetch_optional(&mut **tx.conn())
            .await?;
            if let Some(id) = existing {
                tx.commit().await?;
                return Ok(Enqueued::AlreadyQueued(id));
            }
        }
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO jobs (kind, payload, state, max_attempts, run_after, dedupe_key, created_at, updated_at)
             VALUES (?, ?, 'queued', ?, ?, ?, ?, ?) RETURNING id",
        )
        .bind(&job.kind)
        .bind(&payload)
        .bind(job.max_attempts as i64)
        .bind(job.run_after_ms)
        .bind(&job.dedupe_key)
        .bind(now_ms)
        .bind(now_ms)
        .fetch_one(&mut **tx.conn())
        .await?;
        if let Some(key) = &job.dedupe_key {
            // In the insert's transaction: the failed or cancelled job is
            // replaced by the new one in one step.
            sqlx::query("DELETE FROM jobs WHERE dedupe_key = ? AND state IN ('failed', 'cancelled')")
                .bind(key)
                .execute(&mut **tx.conn())
                .await?;
        }
        tx.commit().await?;
        self.wake.notify_waiters();
        Ok(Enqueued::Added(id))
    }

    /// Takes the next due job of `kind`, if fewer than `concurrency` of that
    /// kind are running. One statement, so two workers never take one job.
    pub async fn claim(
        &self,
        kind: &str,
        concurrency: u32,
        lease: Duration,
        now_ms: i64,
    ) -> Result<Option<Claimed>> {
        let mut tx = self.db.begin_immediate_with_retry().await?;
        let row = sqlx::query(
            "UPDATE jobs
                SET state = 'running', attempts = attempts + 1, claim_token = claim_token + 1,
                    lease_until = ?1, updated_at = ?2
              WHERE id = (
                    SELECT id FROM jobs
                     WHERE kind = ?3 AND state = 'queued' AND run_after <= ?2
                       AND (SELECT COUNT(*) FROM jobs WHERE kind = ?3 AND state = 'running') < ?4
                     ORDER BY run_after, id
                     LIMIT 1)
             RETURNING id, kind, payload, attempts, max_attempts, claim_token",
        )
        .bind(now_ms + lease.as_millis() as i64)
        .bind(now_ms)
        .bind(kind)
        .bind(concurrency as i64)
        .fetch_optional(&mut **tx.conn())
        .await?;
        tx.commit().await?;
        let Some(row) = row else { return Ok(None) };
        let payload: String = row.try_get("payload")?;
        Ok(Some(Claimed {
            id: row.try_get("id")?,
            kind: row.try_get("kind")?,
            payload: serde_json::from_str(&payload)
                .with_context(|| "job payload is not JSON")?,
            attempts: row.try_get::<i64, _>("attempts")? as u32,
            max_attempts: row.try_get::<i64, _>("max_attempts")? as u32,
            claim_token: row.try_get("claim_token")?,
        }))
    }

    /// Extends the lease. `false` means this worker lost the job.
    pub async fn renew(&self, job: &Claimed, lease: Duration, now_ms: i64) -> Result<bool> {
        let changed = self
            .update_owned(
                job,
                "UPDATE jobs SET lease_until = ?, updated_at = ?
                  WHERE id = ? AND state = 'running' AND claim_token = ?",
                |q| q.bind(now_ms + lease.as_millis() as i64).bind(now_ms),
            )
            .await?;
        Ok(changed)
    }

    /// Marks the job done. `false` means this worker lost it; drop the result.
    pub async fn succeed(&self, job: &Claimed, result: Option<&Value>, now_ms: i64) -> Result<bool> {
        let result = result.map(serde_json::to_string).transpose()?;
        self.update_owned(
            job,
            "UPDATE jobs SET state = 'succeeded', result = ?, lease_until = NULL,
                    updated_at = ?, finished_at = ?
              WHERE id = ? AND state = 'running' AND claim_token = ?",
            |q| q.bind(result).bind(now_ms).bind(now_ms),
        )
        .await
    }

    /// Records a failed run. Queues it again after the policy's backoff while
    /// runs are left and `permanent` is false; otherwise marks it failed.
    pub async fn fail(
        &self,
        job: &Claimed,
        error: &str,
        policy: RetryPolicy,
        permanent: bool,
        now_ms: i64,
    ) -> Result<FailOutcome> {
        let retry = !permanent && job.attempts < job.max_attempts;
        if retry {
            let run_after_ms = now_ms + policy.backoff_after(job.attempts).as_millis() as i64;
            let changed = self
                .update_owned(
                    job,
                    "UPDATE jobs SET state = 'queued', last_error = ?, run_after = ?,
                            lease_until = NULL, updated_at = ?
                      WHERE id = ? AND state = 'running' AND claim_token = ?",
                    |q| q.bind(error.to_owned()).bind(run_after_ms).bind(now_ms),
                )
                .await?;
            if !changed {
                return Ok(FailOutcome::Lost);
            }
            self.wake.notify_waiters();
            Ok(FailOutcome::Retrying { run_after_ms })
        } else {
            let changed = self
                .update_owned(
                    job,
                    "UPDATE jobs SET state = 'failed', last_error = ?, lease_until = NULL,
                            updated_at = ?, finished_at = ?
                      WHERE id = ? AND state = 'running' AND claim_token = ?",
                    |q| q.bind(error.to_owned()).bind(now_ms).bind(now_ms),
                )
                .await?;
            Ok(if changed { FailOutcome::Failed } else { FailOutcome::Lost })
        }
    }

    /// Hands a running job back without using up a run: Misa is shutting
    /// down, and the job did not fail. `false` means this worker lost it.
    pub async fn release(&self, job: &Claimed, now_ms: i64) -> Result<bool> {
        let changed = self
            .update_owned(
                job,
                "UPDATE jobs SET state = 'queued', attempts = attempts - 1, lease_until = NULL,
                        run_after = ?, updated_at = ?
                  WHERE id = ? AND state = 'running' AND claim_token = ?",
                |q| q.bind(now_ms).bind(now_ms),
            )
            .await?;
        if changed {
            self.wake.notify_waiters();
        }
        Ok(changed)
    }

    /// Puts a running job back until `run_after_ms` without using a run,
    /// for a handler that must wait (a call is on, quiet hours).
    pub async fn defer(&self, job: &Claimed, run_after_ms: i64, now_ms: i64) -> Result<bool> {
        let changed = self
            .update_owned(
                job,
                "UPDATE jobs SET state = 'queued', attempts = attempts - 1, lease_until = NULL,
                        run_after = ?, updated_at = ?
                  WHERE id = ? AND state = 'running' AND claim_token = ?",
                move |q| q.bind(run_after_ms.max(now_ms)).bind(now_ms),
            )
            .await?;
        if changed {
            self.wake.notify_waiters();
        }
        Ok(changed)
    }

    /// Cancels a queued or running job. A running handler finds out at its
    /// next renew. `false` when the job was already finished or does not exist.
    pub async fn cancel(&self, id: i64, now_ms: i64) -> Result<bool> {
        let mut tx = self.db.begin_immediate_with_retry().await?;
        let n = sqlx::query(
            "UPDATE jobs SET state = 'cancelled', lease_until = NULL, updated_at = ?, finished_at = ?
              WHERE id = ? AND state IN ('queued', 'running')",
        )
        .bind(now_ms)
        .bind(now_ms)
        .bind(id)
        .execute(&mut **tx.conn())
        .await?
        .rows_affected();
        tx.commit().await?;
        Ok(n == 1)
    }

    /// Queues a failed or cancelled job again with a fresh set of runs.
    pub async fn retry(&self, id: i64, now_ms: i64) -> Result<Retried> {
        let mut tx = self.db.begin_immediate_with_retry().await?;
        let held: Option<i64> = sqlx::query_scalar(
            "SELECT other.id FROM jobs job JOIN jobs other ON other.dedupe_key = job.dedupe_key
              WHERE job.id = ? AND other.id <> job.id AND other.state IN ('queued', 'running')",
        )
        .bind(id)
        .fetch_optional(&mut **tx.conn())
        .await?;
        if let Some(other) = held {
            return Ok(Retried::HeldBy(other));
        }
        let n = sqlx::query(
            "UPDATE jobs SET state = 'queued', attempts = 0, run_after = ?, last_error = NULL,
                    result = NULL, updated_at = ?, finished_at = NULL
              WHERE id = ? AND state IN ('failed', 'cancelled')",
        )
        .bind(now_ms)
        .bind(now_ms)
        .bind(id)
        .execute(&mut **tx.conn())
        .await?
        .rows_affected();
        tx.commit().await?;
        if n == 0 {
            return Ok(Retried::NotRetryable);
        }
        self.wake.notify_waiters();
        Ok(Retried::Queued)
    }

    /// Puts running jobs whose lease ran out back in the queue. Returns how many.
    /// Their `attempts` stays, so a job that keeps crashing Misa runs out of tries.
    /// `held` lists jobs the calling worker still runs: their handlers are
    /// alive, so an old lease means the clock jumped (the Mac slept), not
    /// that the worker died.
    pub async fn recover_expired(&self, now_ms: i64, held: &[i64]) -> Result<u64> {
        let mut tx = self.db.begin_immediate_with_retry().await?;
        let n = sqlx::query(
            "UPDATE jobs
                SET state = CASE WHEN attempts >= max_attempts THEN 'failed' ELSE 'queued' END,
                    last_error = COALESCE(last_error, 'lease expired: the worker stopped without finishing'),
                    finished_at = CASE WHEN attempts >= max_attempts THEN ?1 ELSE NULL END,
                    lease_until = NULL, run_after = ?1, updated_at = ?1
              WHERE state = 'running' AND lease_until < ?1
                AND id NOT IN (SELECT value FROM json_each(?2))",
        )
        .bind(now_ms)
        .bind(serde_json::to_string(held)?)
        .execute(&mut **tx.conn())
        .await?
        .rows_affected();
        tx.commit().await?;
        if n > 0 {
            self.wake.notify_waiters();
        }
        Ok(n)
    }

    /// Earliest `run_after` among queued jobs of these kinds. Read only.
    pub async fn next_due_ms(&self, kinds: &[&str]) -> Result<Option<i64>> {
        if kinds.is_empty() {
            return Ok(None);
        }
        // One fixed statement: the kinds travel as a JSON array bind.
        let q = sqlx::query_scalar::<_, Option<i64>>(
            "SELECT MIN(run_after) FROM jobs
              WHERE state = 'queued' AND kind IN (SELECT value FROM json_each(?))",
        )
        .bind(serde_json::to_string(kinds)?);
        Ok(q.fetch_one(&self.db.pool).await?)
    }

    /// Newest first, optionally only one state.
    pub async fn list(&self, state: Option<JobState>, limit: u32) -> Result<Vec<JobRow>> {
        let rows = sqlx::query(
            "SELECT id, kind, state, attempts, max_attempts, run_after, dedupe_key, last_error,
                    result, created_at, finished_at
               FROM jobs WHERE (?1 IS NULL OR state = ?1)
              ORDER BY id DESC LIMIT ?2",
        )
        .bind(state.map(JobState::as_str))
        .bind(limit as i64)
        .fetch_all(&self.db.pool)
        .await?;
        rows.iter()
            .map(|r| {
                let result: Option<String> = r.try_get("result")?;
                Ok(JobRow {
                    id: r.try_get("id")?,
                    kind: r.try_get("kind")?,
                    state: JobState::parse(&r.try_get::<String, _>("state")?)?,
                    attempts: r.try_get::<i64, _>("attempts")? as u32,
                    max_attempts: r.try_get::<i64, _>("max_attempts")? as u32,
                    run_after_ms: r.try_get("run_after")?,
                    dedupe_key: r.try_get("dedupe_key")?,
                    last_error: r.try_get("last_error")?,
                    result: result.map(|s| serde_json::from_str(&s)).transpose()?,
                    created_at_ms: r.try_get("created_at")?,
                    finished_at_ms: r.try_get("finished_at")?,
                })
            })
            .collect()
    }

    /// The state of one job; `None` when no job has that id.
    pub async fn state_of(&self, id: i64) -> Result<Option<JobState>> {
        let state: Option<String> = sqlx::query_scalar("SELECT state FROM jobs WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.db.pool)
            .await?;
        state.as_deref().map(JobState::parse).transpose()
    }

    /// The kind of one job; `None` when no job has that id.
    pub async fn kind_of(&self, id: i64) -> Result<Option<String>> {
        Ok(sqlx::query_scalar("SELECT kind FROM jobs WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.db.pool)
            .await?)
    }

    /// Deletes finished jobs that finished before `cutoff_ms`. Returns how many.
    pub async fn delete_finished_before(&self, cutoff_ms: i64) -> Result<u64> {
        let mut tx = self.db.begin_immediate_with_retry().await?;
        let n = sqlx::query("DELETE FROM jobs WHERE finished_at IS NOT NULL AND finished_at < ?")
            .bind(cutoff_ms)
            .execute(&mut **tx.conn())
            .await?
            .rows_affected();
        tx.commit().await?;
        Ok(n)
    }

    /// Deletes failed and cancelled jobs whose work a newer job with the same
    /// dedupe key took over. Returns how many. `enqueue` keeps this true for
    /// new jobs; this clears rows written before it did.
    pub async fn delete_superseded(&self) -> Result<u64> {
        let mut tx = self.db.begin_immediate_with_retry().await?;
        let n = sqlx::query(
            "DELETE FROM jobs WHERE state IN ('failed', 'cancelled') AND dedupe_key IS NOT NULL
               AND EXISTS (SELECT 1 FROM jobs newer WHERE newer.dedupe_key = jobs.dedupe_key AND newer.id > jobs.id)",
        )
        .execute(&mut **tx.conn())
        .await?
        .rows_affected();
        tx.commit().await?;
        Ok(n)
    }

    /// Runs `sql` (ending in `WHERE id = ? AND state = 'running' AND claim_token = ?`)
    /// with the leading binds from `bind`; true when the row changed.
    async fn update_owned(
        &self,
        job: &Claimed,
        sql: &'static str,
        bind: impl FnOnce(
            sqlx::query::Query<'static, sqlx::Sqlite, sqlx::sqlite::SqliteArguments>,
        ) -> sqlx::query::Query<'static, sqlx::Sqlite, sqlx::sqlite::SqliteArguments>,
    ) -> Result<bool> {
        let mut tx = self.db.begin_immediate_with_retry().await?;
        let n = bind(sqlx::query(sql))
            .bind(job.id)
            .bind(job.claim_token)
            .execute(&mut **tx.conn())
            .await?
            .rows_affected();
        tx.commit().await?;
        Ok(n == 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const LEASE: Duration = Duration::from_secs(60);

    async fn queue() -> Queue {
        let db = DatabaseManager::new("sqlite::memory:", Default::default()).await.unwrap();
        Queue::new(Arc::new(db))
    }

    fn job(kind: &str, key: Option<&str>, max_attempts: u32) -> NewJob {
        NewJob {
            kind: kind.into(),
            payload: json!({"day": "2026-12-23"}),
            max_attempts,
            dedupe_key: key.map(Into::into),
            run_after_ms: 1_000,
        }
    }

    #[tokio::test]
    async fn enqueue_then_claim_returns_the_payload_and_first_attempt() {
        let q = queue().await;
        let id = q.enqueue(&job("notes.daily", None, 3), 1_000).await.unwrap().id();
        let c = q.claim("notes.daily", 1, LEASE, 1_000).await.unwrap().unwrap();
        assert_eq!(c.id, id);
        assert_eq!(c.payload, json!({"day": "2026-12-23"}));
        assert_eq!(c.attempts, 1);
        assert_eq!(q.claim("notes.daily", 1, LEASE, 1_000).await.unwrap(), None);
    }

    #[tokio::test]
    async fn a_job_is_not_claimed_before_run_after() {
        let q = queue().await;
        q.enqueue(&job("k", None, 1), 0).await.unwrap();
        assert_eq!(q.claim("k", 1, LEASE, 999).await.unwrap(), None);
        assert!(q.claim("k", 1, LEASE, 1_000).await.unwrap().is_some());
    }

    #[tokio::test]
    async fn dedupe_key_blocks_a_second_unfinished_job_but_not_after_it_finishes() {
        let q = queue().await;
        let first = q.enqueue(&job("k", Some("daily/2026-12-23"), 1), 0).await.unwrap();
        assert!(matches!(first, Enqueued::Added(_)));
        let again = q.enqueue(&job("k", Some("daily/2026-12-23"), 1), 0).await.unwrap();
        assert_eq!(again, Enqueued::AlreadyQueued(first.id()));
        let c = q.claim("k", 1, LEASE, 1_000).await.unwrap().unwrap();
        assert_eq!(
            q.enqueue(&job("k", Some("daily/2026-12-23"), 1), 0).await.unwrap(),
            Enqueued::AlreadyQueued(first.id()),
            "a running job still holds its key"
        );
        assert!(q.succeed(&c, None, 2_000).await.unwrap());
        assert!(matches!(
            q.enqueue(&job("k", Some("daily/2026-12-23"), 1), 0).await.unwrap(),
            Enqueued::Added(_)
        ));
    }

    #[tokio::test]
    async fn state_of_follows_one_job_and_is_none_for_an_unknown_id() {
        let q = queue().await;
        let id = q.enqueue(&job("k", None, 1), 0).await.unwrap().id();
        assert_eq!(q.state_of(id).await.unwrap(), Some(JobState::Queued));
        let c = q.claim("k", 1, LEASE, 1_000).await.unwrap().unwrap();
        assert_eq!(q.state_of(id).await.unwrap(), Some(JobState::Running));
        assert!(q.succeed(&c, None, 2_000).await.unwrap());
        assert_eq!(q.state_of(id).await.unwrap(), Some(JobState::Succeeded));
        assert_eq!(q.state_of(id + 1).await.unwrap(), None);
    }

    #[tokio::test]
    async fn concurrency_limit_holds_a_second_job_of_the_same_kind() {
        let q = queue().await;
        q.enqueue(&job("k", None, 1), 0).await.unwrap();
        q.enqueue(&job("k", None, 1), 0).await.unwrap();
        q.enqueue(&job("other", None, 1), 0).await.unwrap();
        let first = q.claim("k", 1, LEASE, 1_000).await.unwrap().unwrap();
        assert_eq!(q.claim("k", 1, LEASE, 1_000).await.unwrap(), None);
        assert!(q.claim("other", 1, LEASE, 1_000).await.unwrap().is_some(), "limit is per kind");
        assert!(q.claim("k", 2, LEASE, 1_000).await.unwrap().is_some(), "a limit of 2 lets one more run");
        q.succeed(&first, None, 1_500).await.unwrap();
    }

    #[tokio::test]
    async fn fail_retries_with_doubling_backoff_then_fails_with_the_last_error() {
        let q = queue().await;
        let policy = RetryPolicy {
            max_attempts: 3,
            first_backoff: Duration::from_secs(30),
            max_backoff: Duration::from_secs(45),
        };
        let id = q.enqueue(&job("k", None, 3), 0).await.unwrap().id();
        let c1 = q.claim("k", 1, LEASE, 1_000).await.unwrap().unwrap();
        assert_eq!(
            q.fail(&c1, "e1", policy, false, 1_000).await.unwrap(),
            FailOutcome::Retrying { run_after_ms: 31_000 }
        );
        assert_eq!(q.claim("k", 1, LEASE, 30_999).await.unwrap(), None);
        let c2 = q.claim("k", 1, LEASE, 31_000).await.unwrap().unwrap();
        assert_eq!(c2.attempts, 2);
        assert_eq!(
            q.fail(&c2, "e2", policy, false, 31_000).await.unwrap(),
            FailOutcome::Retrying { run_after_ms: 31_000 + 45_000 },
            "60 s doubled, capped at 45 s"
        );
        let c3 = q.claim("k", 1, LEASE, 76_000).await.unwrap().unwrap();
        assert_eq!(q.fail(&c3, "e3", policy, false, 76_000).await.unwrap(), FailOutcome::Failed);
        let row = &q.list(Some(JobState::Failed), 10).await.unwrap()[0];
        assert_eq!((row.id, row.attempts, row.last_error.as_deref()), (id, 3, Some("e3")));
        assert_eq!(row.finished_at_ms, Some(76_000));
    }

    #[tokio::test]
    async fn a_permanent_error_fails_at_once_with_runs_left() {
        let q = queue().await;
        q.enqueue(&job("k", None, 5), 0).await.unwrap();
        let c = q.claim("k", 1, LEASE, 1_000).await.unwrap().unwrap();
        assert_eq!(
            q.fail(&c, "payload has no day", RetryPolicy::default(), true, 1_000).await.unwrap(),
            FailOutcome::Failed
        );
    }

    #[tokio::test]
    async fn an_expired_lease_goes_back_to_the_queue_and_the_old_worker_is_fenced_out() {
        let q = queue().await;
        q.enqueue(&job("k", None, 3), 0).await.unwrap();
        let old = q.claim("k", 1, LEASE, 1_000).await.unwrap().unwrap();
        assert_eq!(q.recover_expired(60_999, &[]).await.unwrap(), 0, "lease still valid");
        assert_eq!(q.recover_expired(61_001, &[]).await.unwrap(), 1);
        let new = q.claim("k", 1, LEASE, 61_001).await.unwrap().unwrap();
        assert_eq!(new.attempts, 2);
        // The first worker wakes up late: every write it tries is refused.
        assert!(!q.renew(&old, LEASE, 61_002).await.unwrap());
        assert!(!q.succeed(&old, None, 61_002).await.unwrap());
        assert_eq!(
            q.fail(&old, "late", RetryPolicy::default(), false, 61_002).await.unwrap(),
            FailOutcome::Lost
        );
        // The second worker still owns it.
        assert!(q.renew(&new, LEASE, 61_003).await.unwrap());
        assert!(q.succeed(&new, Some(&json!({"ok": true})), 61_004).await.unwrap());
        let row = &q.list(None, 10).await.unwrap()[0];
        assert_eq!(row.state, JobState::Succeeded);
        assert_eq!(row.result, Some(json!({"ok": true})));
    }

    #[tokio::test]
    async fn the_sweep_leaves_alone_a_job_its_own_worker_still_runs() {
        let q = queue().await;
        q.enqueue(&job("k", None, 3), 0).await.unwrap();
        let held = q.claim("k", 1, LEASE, 1_000).await.unwrap().unwrap();
        // The Mac slept past the lease: the wall clock jumped, the handler lives.
        assert_eq!(q.recover_expired(10_000_000, &[held.id]).await.unwrap(), 0);
        assert!(q.renew(&held, LEASE, 10_000_001).await.unwrap(), "the worker still owns its job");
        assert!(q.claim("k", 1, LEASE, 10_000_002).await.unwrap().is_none(), "the job ran twice");
    }

    #[tokio::test]
    async fn an_old_claim_cannot_match_a_new_one_after_a_cancel_and_retry() {
        let q = queue().await;
        let id = q.enqueue(&job("k", None, 3), 0).await.unwrap().id();
        let old = q.claim("k", 1, LEASE, 1_000).await.unwrap().unwrap();
        assert!(q.cancel(id, 1_001).await.unwrap());
        assert_eq!(q.retry(id, 1_002).await.unwrap(), Retried::Queued);
        let new = q.claim("k", 1, LEASE, 1_003).await.unwrap().unwrap();
        assert_eq!(new.attempts, old.attempts, "the retry reset the run count");
        // The first claim's late writes are refused; the new owner keeps it.
        assert!(!q.succeed(&old, None, 1_004).await.unwrap());
        assert!(q.renew(&new, LEASE, 1_005).await.unwrap());

        // A hand-back lowers the run count; the next claim still differs.
        assert!(q.release(&new, 1_006).await.unwrap());
        let again = q.claim("k", 1, LEASE, 1_007).await.unwrap().unwrap();
        assert_eq!(again.attempts, new.attempts);
        assert!(!q.renew(&new, LEASE, 1_008).await.unwrap());
    }

    #[tokio::test]
    async fn a_job_whose_worker_keeps_dying_runs_out_of_tries() {
        let q = queue().await;
        q.enqueue(&job("k", None, 1), 0).await.unwrap();
        q.claim("k", 1, LEASE, 1_000).await.unwrap().unwrap();
        assert_eq!(q.recover_expired(100_000, &[]).await.unwrap(), 1);
        let row = &q.list(None, 10).await.unwrap()[0];
        assert_eq!(row.state, JobState::Failed);
        assert!(row.last_error.as_deref().unwrap().contains("lease expired"));
    }

    #[tokio::test]
    async fn renew_keeps_a_long_job_from_being_recovered() {
        let q = queue().await;
        q.enqueue(&job("k", None, 1), 0).await.unwrap();
        let c = q.claim("k", 1, LEASE, 1_000).await.unwrap().unwrap();
        assert!(q.renew(&c, LEASE, 50_000).await.unwrap());
        assert_eq!(q.recover_expired(100_000, &[]).await.unwrap(), 0);
        assert!(q.succeed(&c, None, 100_001).await.unwrap());
    }

    #[tokio::test]
    async fn release_hands_a_job_back_without_using_a_run() {
        let q = queue().await;
        q.enqueue(&job("k", None, 1), 0).await.unwrap();
        let c = q.claim("k", 1, LEASE, 1_000).await.unwrap().unwrap();
        assert!(q.release(&c, 2_000).await.unwrap());
        assert!(!q.release(&c, 2_001).await.unwrap(), "a released job is no longer held");
        let again = q.claim("k", 1, LEASE, 2_000).await.unwrap().unwrap();
        assert_eq!(again.attempts, 1, "the single allowed run is still available");
    }

    #[tokio::test]
    async fn defer_holds_a_job_until_its_time_without_using_a_run() {
        let q = queue().await;
        q.enqueue(&job("k", None, 1), 0).await.unwrap();
        let c = q.claim("k", 1, LEASE, 1_000).await.unwrap().unwrap();
        assert!(q.defer(&c, 5_000, 2_000).await.unwrap());
        assert!(!q.defer(&c, 6_000, 2_001).await.unwrap(), "a deferred job is no longer held");
        assert!(q.claim("k", 1, LEASE, 4_999).await.unwrap().is_none(), "claimed before its time");
        let again = q.claim("k", 1, LEASE, 5_000).await.unwrap().unwrap();
        assert_eq!(again.attempts, 1, "the single allowed run is still available");
    }

    #[tokio::test]
    async fn cancel_stops_a_running_job_at_its_next_renew() {
        let q = queue().await;
        let id = q.enqueue(&job("k", None, 1), 0).await.unwrap().id();
        let c = q.claim("k", 1, LEASE, 1_000).await.unwrap().unwrap();
        assert!(q.cancel(id, 2_000).await.unwrap());
        assert!(!q.renew(&c, LEASE, 2_001).await.unwrap());
        assert!(!q.succeed(&c, None, 2_002).await.unwrap());
        assert!(!q.cancel(id, 2_003).await.unwrap(), "already finished");
    }

    #[tokio::test]
    async fn retry_requeues_a_failed_job_with_fresh_runs() {
        let q = queue().await;
        let id = q.enqueue(&job("k", Some("x"), 1), 0).await.unwrap().id();
        let c = q.claim("k", 1, LEASE, 1_000).await.unwrap().unwrap();
        q.fail(&c, "boom", RetryPolicy::ONCE, false, 1_000).await.unwrap();
        assert_eq!(q.retry(id, 5_000).await.unwrap(), Retried::Queued);
        let again = q.claim("k", 1, LEASE, 5_000).await.unwrap().unwrap();
        assert_eq!((again.id, again.attempts), (id, 1));
        assert_eq!(q.retry(id, 6_000).await.unwrap(), Retried::NotRetryable, "running jobs are not retried");
    }

    #[tokio::test]
    async fn retry_refuses_when_another_unfinished_job_holds_the_key() {
        let q = queue().await;
        let id = q.enqueue(&job("k", Some("x"), 1), 0).await.unwrap().id();
        let c = q.claim("k", 1, LEASE, 1_000).await.unwrap().unwrap();
        q.fail(&c, "boom", RetryPolicy::ONCE, false, 1_000).await.unwrap();
        let newer = failed_row_beside_a_newer_job(&q, id).await;
        assert_eq!(q.retry(id, 3_000).await.unwrap(), Retried::HeldBy(newer));
        assert_eq!(q.state_of(id).await.unwrap(), Some(JobState::Failed), "the refused job stays failed");
    }

    /// Puts `failed` (a failed job keyed "x") beside a newer queued job with
    /// the same key, as queues written before `enqueue` replaced failed jobs
    /// hold. Returns the newer job's id.
    async fn failed_row_beside_a_newer_job(q: &Queue, failed: i64) -> i64 {
        let mut tx = q.db.begin_immediate_with_retry().await.unwrap();
        let newer: i64 = sqlx::query_scalar(
            "INSERT INTO jobs (kind, payload, state, max_attempts, run_after, dedupe_key, created_at, updated_at)
             VALUES ('k', '{}', 'queued', 1, 0, 'x', 0, 0) RETURNING id",
        )
        .fetch_one(&mut **tx.conn())
        .await
        .unwrap();
        tx.commit().await.unwrap();
        assert!(newer > failed);
        newer
    }

    #[tokio::test]
    async fn queuing_the_same_work_again_replaces_its_failed_job() {
        let q = queue().await;
        let first = q.enqueue(&job("k", Some("x"), 1), 0).await.unwrap().id();
        let c = q.claim("k", 1, LEASE, 1_000).await.unwrap().unwrap();
        q.fail(&c, "boom", RetryPolicy::ONCE, false, 1_000).await.unwrap();
        let other = q.enqueue(&job("k", Some("y"), 1), 0).await.unwrap().id();
        let second = q.enqueue(&job("k", Some("x"), 1), 2_000).await.unwrap().id();
        let mut ids: Vec<i64> = q.list(None, 100).await.unwrap().into_iter().map(|r| r.id).collect();
        ids.sort();
        assert_eq!(ids, vec![other, second], "the failed job {first} is gone, other work stays");
    }

    #[tokio::test]
    async fn the_job_that_replaces_a_failed_job_gets_an_id_never_used_before() {
        let q = queue().await;
        let first = q.enqueue(&job("k", Some("x"), 1), 0).await.unwrap().id();
        assert!(q.cancel(first, 1_000).await.unwrap());
        let second = q.enqueue(&job("k", Some("x"), 1), 2_000).await.unwrap().id();
        assert!(second > first, "new job {second} must not reuse the id of replaced job {first}");
        assert_eq!(q.state_of(first).await.unwrap(), None);
    }

    #[tokio::test]
    async fn a_new_job_never_gets_the_id_of_a_cleaned_up_newest_job() {
        let q = queue().await;
        let newest = q.enqueue(&job("k", None, 1), 0).await.unwrap().id();
        let c = q.claim("k", 1, LEASE, 1_000).await.unwrap().unwrap();
        q.succeed(&c, None, 1_000).await.unwrap();
        assert_eq!(q.delete_finished_before(2_000).await.unwrap(), 1);
        let next = q.enqueue(&job("k", None, 1), 3_000).await.unwrap().id();
        assert!(next > newest, "new job {next} must not reuse the id of cleaned-up job {newest}");
    }

    #[tokio::test]
    async fn a_finished_job_stays_when_the_same_work_is_queued_again() {
        let q = queue().await;
        let first = q.enqueue(&job("k", Some("x"), 1), 0).await.unwrap().id();
        let c = q.claim("k", 1, LEASE, 1_000).await.unwrap().unwrap();
        q.succeed(&c, None, 1_000).await.unwrap();
        q.enqueue(&job("k", Some("x"), 1), 2_000).await.unwrap();
        assert_eq!(q.state_of(first).await.unwrap(), Some(JobState::Succeeded));
    }

    #[tokio::test]
    async fn only_failed_jobs_with_a_newer_job_for_the_same_work_are_deleted() {
        let q = queue().await;
        let old = q.enqueue(&job("k", Some("x"), 1), 0).await.unwrap().id();
        let c = q.claim("k", 1, LEASE, 1_000).await.unwrap().unwrap();
        q.fail(&c, "boom", RetryPolicy::ONCE, false, 1_000).await.unwrap();
        let alone = q.enqueue(&job("k", Some("alone"), 1), 0).await.unwrap().id();
        let c = q.claim("k", 1, LEASE, 1_000).await.unwrap().unwrap();
        q.fail(&c, "boom", RetryPolicy::ONCE, false, 1_000).await.unwrap();
        let newer = failed_row_beside_a_newer_job(&q, old).await;
        assert_eq!(q.delete_superseded().await.unwrap(), 1);
        assert_eq!(q.state_of(old).await.unwrap(), None);
        assert_eq!(q.state_of(alone).await.unwrap(), Some(JobState::Failed), "a failed job with no newer one keeps its Retry");
        assert_eq!(q.state_of(newer).await.unwrap(), Some(JobState::Queued));
    }

    #[tokio::test]
    async fn a_cancelled_job_with_a_newer_job_for_the_same_work_is_deleted() {
        let q = queue().await;
        let old = q.enqueue(&job("k", Some("x"), 1), 0).await.unwrap().id();
        assert!(q.cancel(old, 1_000).await.unwrap());
        let newer = failed_row_beside_a_newer_job(&q, old).await;
        assert_eq!(q.delete_superseded().await.unwrap(), 1);
        assert_eq!(q.state_of(old).await.unwrap(), None);
        assert_eq!(q.state_of(newer).await.unwrap(), Some(JobState::Queued));
    }

    #[tokio::test]
    async fn next_due_reads_the_earliest_queued_job_of_the_kinds() {
        let q = queue().await;
        assert_eq!(q.next_due_ms(&["a", "b"]).await.unwrap(), None);
        let mut late = job("a", None, 1);
        late.run_after_ms = 9_000;
        q.enqueue(&late, 0).await.unwrap();
        q.enqueue(&job("b", None, 1), 0).await.unwrap();
        q.enqueue(&job("c", None, 1), 0).await.unwrap();
        let mut early_c = job("c", None, 1);
        early_c.run_after_ms = 10;
        q.enqueue(&early_c, 0).await.unwrap();
        assert_eq!(q.next_due_ms(&["a", "b"]).await.unwrap(), Some(1_000));
    }

    #[tokio::test]
    async fn finished_jobs_are_deleted_after_the_cutoff_but_unfinished_ones_stay() {
        let q = queue().await;
        q.enqueue(&job("k", None, 1), 0).await.unwrap();
        q.enqueue(&job("k", None, 1), 0).await.unwrap();
        let c = q.claim("k", 1, LEASE, 1_000).await.unwrap().unwrap();
        q.succeed(&c, None, 2_000).await.unwrap();
        assert_eq!(q.delete_finished_before(2_000).await.unwrap(), 0);
        assert_eq!(q.delete_finished_before(2_001).await.unwrap(), 1);
        assert_eq!(q.list(None, 10).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn zero_max_attempts_is_refused() {
        let q = queue().await;
        assert!(q.enqueue(&job("k", None, 0), 0).await.is_err());
    }

    #[test]
    fn backoff_doubles_and_caps() {
        let p = RetryPolicy::default();
        assert_eq!(p.backoff_after(1), Duration::from_secs(30));
        assert_eq!(p.backoff_after(2), Duration::from_secs(60));
        assert_eq!(p.backoff_after(8), Duration::from_secs(3600));
        assert_eq!(p.backoff_after(200), Duration::from_secs(3600));
    }
}
