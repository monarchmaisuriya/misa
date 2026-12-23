//! A process killed with SIGKILL while it holds a job must not lose the job,
//! and the job must finish exactly once after the next start.
//!
//! The test runs this same test binary again as a child (selected by an
//! environment variable). The child claims the job, writes a marker file, and
//! hangs inside the handler. The parent kills it with SIGKILL, then starts a
//! worker on the same database file and checks the job ran to the end once.

use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use misa_db::DatabaseManager;
use misa_jobs::queue::{JobState, NewJob, Queue};
use misa_jobs::worker::{now_ms, JobContext, KindSpec, Worker, WorkerTiming};
use serde_json::{json, Value};

const CHILD_ENV: &str = "MISA_JOBS_CRASH_CHILD_DB";
const KIND: &str = "crash.test";
const LEASE: Duration = Duration::from_millis(400);

async fn open(db: &Path) -> Queue {
    let db = DatabaseManager::new(db.to_str().unwrap(), Default::default()).await.unwrap();
    Queue::new(Arc::new(db))
}

fn spec() -> KindSpec {
    let mut s = KindSpec::new(KIND);
    s.lease = LEASE;
    s
}

fn timing() -> WorkerTiming {
    WorkerTiming {
        sweep_every: Duration::from_millis(100),
        shutdown_grace: Duration::from_millis(200),
        db_backoff: Duration::from_millis(50),
        ..WorkerTiming::default()
    }
}

/// Child role: claim the job through a real worker, then hang in the handler.
#[tokio::test]
async fn crash_child_role() {
    let Ok(db) = std::env::var(CHILD_ENV) else { return };
    let db = Path::new(&db).to_path_buf();
    let marker = db.with_extension("claimed");
    let q = open(&db).await;
    let mut w = Worker::new(q, timing());
    w.register(spec(), move |_ctx: JobContext, _p: Value| {
        let marker = marker.clone();
        async move {
            std::fs::write(&marker, b"1").unwrap();
            tokio::time::sleep(Duration::from_secs(3600)).await;
            Ok(None)
        }
    })
    .unwrap();
    let (_tx, rx) = tokio::sync::watch::channel(false);
    w.run(rx).await.unwrap();
}

async fn one_round(round: u32) {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("db.sqlite");
    let q = open(&db).await;
    let id = q
        .enqueue(
            &NewJob { kind: KIND.into(), payload: json!({"round": round}), max_attempts: 3, dedupe_key: None, run_after_ms: 0 },
            now_ms(),
        )
        .await
        .unwrap()
        .id();

    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "crash_child_role", "--nocapture", "--test-threads=1"])
        .env(CHILD_ENV, &db)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let marker = db.with_extension("claimed");
    let start = Instant::now();
    while !marker.exists() {
        assert!(start.elapsed() < Duration::from_secs(20), "child never claimed the job");
        assert!(child.try_wait().unwrap().is_none(), "child exited before claiming");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // SIGKILL: no destructor, no release, no flush.
    child.kill().unwrap();
    child.wait().unwrap();

    let row = q.list(None, 10).await.unwrap().into_iter().find(|r| r.id == id).unwrap();
    assert_eq!(row.state, JobState::Running, "the killed child still holds the job");

    let runs = Arc::new(AtomicU32::new(0));
    let mut w = Worker::new(q.clone(), timing());
    let r = runs.clone();
    w.register(spec(), move |_ctx: JobContext, p: Value| {
        let r = r.clone();
        async move {
            r.fetch_add(1, Ordering::SeqCst);
            Ok(Some(p))
        }
    })
    .unwrap();
    let (tx, rx) = tokio::sync::watch::channel(false);
    let task = tokio::spawn(w.run(rx));
    let start = Instant::now();
    let row = loop {
        let row = q.list(None, 10).await.unwrap().into_iter().find(|r| r.id == id).unwrap();
        if row.state == JobState::Succeeded {
            break row;
        }
        assert!(start.elapsed() < Duration::from_secs(10), "job not finished after restart: {row:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    // Let any duplicate run show itself before counting.
    tokio::time::sleep(Duration::from_millis(300)).await;
    tx.send(true).unwrap();
    task.await.unwrap().unwrap();
    assert_eq!(runs.load(Ordering::SeqCst), 1, "round {round}: job ran more than once after restart");
    assert_eq!(row.attempts, 2, "round {round}: the killed run counts as one try");
    assert_eq!(row.result, Some(json!({"round": round})));
}

#[tokio::test]
async fn a_job_held_by_a_killed_process_finishes_exactly_once_after_restart() {
    if std::env::var(CHILD_ENV).is_ok() {
        return;
    }
    let rounds: u32 = std::env::var("MISA_JOBS_CRASH_ROUNDS").ok().and_then(|v| v.parse().ok()).unwrap_or(3);
    for round in 0..rounds {
        one_round(round).await;
    }
}
