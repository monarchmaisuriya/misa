use std::fmt::Debug;
use std::future::Future;
use tokio::sync::broadcast;
use tracing::{error, info};

/// Start screen capture and its monitor watcher, then wait for shutdown.
///
/// A failed start does not end this: the watcher starts capture again later,
/// for example once Screen Recording is allowed. The app treats the end of
/// this future as the end of the recording and quits.
pub async fn run_until_shutdown<E: Debug>(
    start: impl Future<Output = Result<(), E>>,
    watch: impl Future<Output = Result<(), E>>,
    mut shutdown: broadcast::Receiver<()>,
) {
    if let Err(e) = start.await {
        error!("Failed to start VisionManager, the monitor watcher will retry: {:?}", e);
    }
    if let Err(e) = watch.await {
        error!("Failed to start monitor watcher: {:?}", e);
    }
    let _ = shutdown.recv().await;
    info!("received shutdown signal for VisionManager");
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    #[tokio::test]
    async fn a_failed_start_still_watches_and_keeps_running_until_shutdown() {
        let (tx, rx) = broadcast::channel(1);
        let watching = AtomicBool::new(false);
        let run = run_until_shutdown(
            async { Err("no permission") },
            async {
                watching.store(true, Ordering::SeqCst);
                Ok(())
            },
            rx,
        );
        tokio::pin!(run);

        let ended = tokio::time::timeout(Duration::from_millis(50), &mut run).await;
        assert!(ended.is_err(), "ended although nothing asked for shutdown");
        assert!(watching.load(Ordering::SeqCst));

        tx.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(5), run)
            .await
            .expect("shutdown ends it");
    }
}
