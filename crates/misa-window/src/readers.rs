//! The database readers the window has open, so each one is closed before the
//! process ends. A keyed connection still closing at exit crashes the process,
//! because SQLCipher frees its state at exit.

use misa_db::DayReader;
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How long quitting waits for the readers to close.
const CLOSE_LIMIT: Duration = Duration::from_secs(3);

pub trait Closes: Send + Sync + 'static {
    fn close(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>>;
}

impl Closes for DayReader {
    fn close(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(DayReader::close(self))
    }
}

#[derive(Clone, Default)]
pub struct Readers {
    /// The one reader of recordings every page shares.
    day: Arc<tokio::sync::Mutex<Option<Arc<DayReader>>>>,
    open: Arc<Mutex<Vec<Arc<dyn Closes>>>>,
}

/// Two handles are equal when they are the same store.
impl PartialEq for Readers {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.open, &other.open)
    }
}

impl Readers {
    /// The reader of recordings, opened on first use. `None` when this Mac
    /// has no recordings yet; the next call looks again.
    pub async fn day(&self, data_dir: &Path) -> anyhow::Result<Option<Arc<DayReader>>> {
        let mut day = self.day.lock().await;
        if day.is_none() {
            if let Some(reader) = DayReader::open(data_dir).await? {
                let reader = Arc::new(reader);
                self.keep(reader.clone());
                *day = Some(reader);
            }
        }
        Ok(day.clone())
    }

    fn keep(&self, reader: Arc<dyn Closes>) {
        self.open.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).push(reader);
    }

    /// Closes every reader and waits for each.
    pub async fn close_all(&self) {
        let open = std::mem::take(&mut *self.open.lock().unwrap_or_else(|poisoned| poisoned.into_inner()));
        for reader in open {
            reader.close().await;
        }
    }

    /// Closes every reader from the thread that is ending the process. It
    /// runs on a thread and runtime of its own, because the window's runtime
    /// is the one being stopped.
    pub fn close_before_exit(&self) {
        let readers = self.clone();
        let closing = std::thread::spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                Ok(runtime) => runtime,
                Err(error) => return eprintln!("could not close the database readers: {error}"),
            };
            if runtime.block_on(async { tokio::time::timeout(CLOSE_LIMIT, readers.close_all()).await }).is_err() {
                eprintln!("the database readers did not close in time");
            }
        });
        let _ = closing.join();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Counted(Arc<AtomicUsize>);

    impl Closes for Counted {
        fn close(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
            Box::pin(async {
                tokio::task::yield_now().await;
                self.0.fetch_add(1, Ordering::SeqCst);
            })
        }
    }

    #[test]
    fn every_open_reader_is_closed_before_exit_and_only_once() {
        let closed = Arc::new(AtomicUsize::new(0));
        let readers = Readers::default();
        readers.keep(Arc::new(Counted(closed.clone())));
        readers.clone().keep(Arc::new(Counted(closed.clone())));

        readers.close_before_exit();
        assert_eq!(closed.load(Ordering::SeqCst), 2);

        readers.close_before_exit();
        assert_eq!(closed.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn a_mac_with_no_recordings_has_no_reader_to_close() {
        let folder = tempfile::tempdir().unwrap();
        let readers = Readers::default();
        assert!(readers.day(folder.path()).await.unwrap().is_none());
        assert!(readers.open.lock().unwrap().is_empty());
    }
}
