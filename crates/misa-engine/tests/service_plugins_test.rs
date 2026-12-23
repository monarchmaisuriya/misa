//! Misa's background services run as built-in plugins: a flag that disables
//! one keeps it from running, a service Misa needs asks Misa to stop when it
//! ends, and a stop asks the service to end and waits for it.

use misa_db::DatabaseManager;
use misa_engine::plugins::{abort_when_stopped, run_until_stopped, start_service, EngineRegistry, EngineShared, ServicePlugin};
use misa_plugin::{ExitRequest, PluginState, SupervisorTiming};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc::UnboundedReceiver, oneshot};

async fn registry() -> (Arc<EngineRegistry>, UnboundedReceiver<ExitRequest>) {
    let db = Arc::new(DatabaseManager::new("sqlite::memory:", Default::default()).await.unwrap());
    let (registry, exits) = EngineRegistry::new(EngineShared { db }, BTreeMap::new(), SupervisorTiming::default());
    (Arc::new(registry), exits)
}

fn state(registry: &EngineRegistry, id: &str) -> PluginState {
    registry.list().into_iter().find(|p| p.id == id).unwrap().state
}

#[tokio::test]
async fn a_service_turned_off_by_a_flag_never_runs() {
    let (registry, _exits) = registry().await;
    let runs = Arc::new(AtomicUsize::new(0));
    let counted = runs.clone();
    start_service(
        &registry,
        ServicePlugin::new("snapshot-compaction", "Snapshot compaction", move |mut cx| {
            counted.fetch_add(1, Ordering::SeqCst);
            async move {
                cx.stopped().await;
                Ok(())
            }
        }),
        Some("--disable-snapshot-compaction"),
    );
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(runs.load(Ordering::SeqCst), 0);
    assert_eq!(state(&registry, "snapshot-compaction"), PluginState::Disabled { by: "--disable-snapshot-compaction".into() });
}

#[tokio::test]
async fn a_service_misa_needs_asks_misa_to_stop_when_it_ends() {
    let (registry, mut exits) = registry().await;
    start_service(&registry, ServicePlugin::new("vision", "Screen capture", |_cx| async { Ok(()) }).stops_misa(), None);
    let exit = tokio::time::timeout(Duration::from_secs(5), exits.recv()).await.unwrap().unwrap();
    assert_eq!(exit, ExitRequest { plugin: "vision".into(), reason: "finished".into() });
}

#[tokio::test]
async fn a_requested_stop_asks_the_task_to_end_and_waits_for_it() {
    let (registry, mut exits) = registry().await;
    let (finished_tx, mut finished_rx) = oneshot::channel::<()>();
    let finished_tx = Arc::new(std::sync::Mutex::new(Some(finished_tx)));
    start_service(
        &registry,
        ServicePlugin::new("vision", "Screen capture", move |cx| {
            let finished_tx = finished_tx.clone();
            async move {
                let (ask, asked) = oneshot::channel::<()>();
                let task = tokio::spawn(async move {
                    let _ = asked.await;
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    if let Some(tx) = finished_tx.lock().unwrap().take() {
                        let _ = tx.send(());
                    }
                });
                run_until_stopped(cx, task, move || drop(ask.send(()))).await
            }
        })
        .stops_misa(),
        None,
    );
    tokio::time::sleep(Duration::from_millis(50)).await;
    registry.stop("vision").await;
    assert!(finished_rx.try_recv().is_ok(), "stop returned before the task finished");
    assert_eq!(state(&registry, "vision"), PluginState::Stopped);
    assert!(exits.try_recv().is_err(), "a requested stop must not stop Misa");
}

#[tokio::test]
async fn a_panicking_task_is_a_failure() {
    let (registry, mut exits) = registry().await;
    start_service(
        &registry,
        ServicePlugin::new("auto-destruct", "Stop with parent", |cx| async move {
            abort_when_stopped(cx, tokio::spawn(async { panic!("boom") })).await
        })
        .stops_misa(),
        None,
    );
    let exit = tokio::time::timeout(Duration::from_secs(5), exits.recv()).await.unwrap().unwrap();
    assert_eq!(exit, ExitRequest { plugin: "auto-destruct".into(), reason: "the service panicked".into() });
}

#[test]
fn the_job_worker_hands_jobs_back_before_the_registry_gives_up_on_it() {
    // The registry aborts a plugin that has not stopped after its stop grace.
    // The worker needs its own grace plus time to write each hand-back first.
    let worker = Duration::from_secs(misa_jobs::worker::SHUTDOWN_GRACE_SECS);
    let hand_back_writes = Duration::from_secs(2);
    assert!(worker + hand_back_writes <= SupervisorTiming::default().stop_grace);
}
