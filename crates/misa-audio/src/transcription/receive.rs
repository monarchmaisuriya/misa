use crossbeam::channel::{Receiver, TryRecvError};
use std::time::Duration;

const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The next message, or None once every sender is gone.
///
/// Waits at an await instead of blocking the thread in `recv()`: a cancelled
/// task blocked there would live on, take the next message, and lose it.
pub(crate) async fn next_message<T>(receiver: &Receiver<T>) -> Option<T> {
    loop {
        match receiver.try_recv() {
            Ok(message) => return Some(message),
            Err(TryRecvError::Disconnected) => return None,
            Err(TryRecvError::Empty) => tokio::time::sleep(POLL_INTERVAL).await,
        }
    }
}
