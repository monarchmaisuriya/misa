//! One search model for the whole process. The worker that prepares moments and
//! the search route take turns with it, so it is in memory at most once.

use crate::meaning_process::ModelProgram;
use anyhow::{bail, Result};
use misa_config::UserConfig;
use misa_meaning::ModelFiles;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tokio::sync::watch;
use tracing::info;

/// Turns a text into the vector of its meaning.
pub trait TextToVector: Send {
    fn vector(&mut self, text: &str) -> Result<Vec<u8>>;
}

/// What the search route needs to search by meaning.
#[derive(Clone)]
pub struct MeaningSearch {
    pub model: Arc<SharedMeaningModel>,
    pub config: watch::Receiver<UserConfig>,
}

impl MeaningSearch {
    /// The setting as it is now.
    pub fn is_on(&self) -> bool {
        self.config.borrow().search_by_meaning
    }
}

type Loader = Box<dyn Fn() -> Result<Box<dyn TextToVector>> + Send + Sync>;

struct Loaded {
    model: Box<dyn TextToVector>,
    last_used: Instant,
}

/// Loads the model when a vector is first needed.
pub struct SharedMeaningModel {
    /// `None` when the model needs no files, as in tests.
    program: Option<ModelProgram>,
    load: Loader,
    loaded: Mutex<Option<Loaded>>,
}

impl SharedMeaningModel {
    /// Runs the model in `model_dir` in a process of its own, started from
    /// `program`: a path to Misa itself.
    pub fn in_own_process(program: PathBuf, model_dir: PathBuf) -> Self {
        let program = ModelProgram::new(program, model_dir);
        let to_load = program.clone();
        Self {
            program: Some(program),
            load: Box::new(move || Ok(Box::new(to_load.start()?))),
            loaded: Mutex::new(None),
        }
    }

    pub fn from_loader(
        load: impl Fn() -> Result<Box<dyn TextToVector>> + Send + Sync + 'static,
    ) -> Self {
        Self {
            program: None,
            load: Box::new(load),
            loaded: Mutex::new(None),
        }
    }

    /// True when the model's files are on this Mac.
    pub fn is_downloaded(&self) -> bool {
        self.program
            .as_ref()
            .is_none_or(|program| ModelFiles::in_dir(&program.model_dir).are_present())
    }

    /// Downloads the files unless they are here already.
    pub async fn download(&self) -> Result<()> {
        match &self.program {
            Some(program) if !self.is_downloaded() => {
                info!("downloading the search model (415 MB)");
                program.download().await
            }
            _ => Ok(()),
        }
    }

    /// Loads the model if it is not in memory.
    pub async fn load(self: &Arc<Self>) -> Result<()> {
        self.with_model(|_| Ok(())).await
    }

    /// The vector of `text`. Fails when the files are not here: only the
    /// worker downloads.
    pub async fn vector(self: &Arc<Self>, text: String) -> Result<Vec<u8>> {
        self.with_model(move |model| model.vector(&text)).await
    }

    async fn with_model<T: Send + 'static>(
        self: &Arc<Self>,
        run: impl FnOnce(&mut dyn TextToVector) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let shared = self.clone();
        tokio::task::spawn_blocking(move || {
            let mut slot = shared.lock();
            if slot.is_none() {
                if !shared.is_downloaded() {
                    bail!("the search model is not downloaded");
                }
                *slot = Some(Loaded {
                    model: (shared.load)()?,
                    last_used: Instant::now(),
                });
            }
            let Some(loaded) = slot.as_mut() else {
                bail!("the search model did not load");
            };
            let result = run(loaded.model.as_mut());
            loaded.last_used = Instant::now();
            // Its process may have ended.
            if result.is_err() {
                *slot = None;
            }
            result
        })
        .await?
    }

    /// Frees the model's memory when nothing used it for `idle`.
    pub fn unload_after(&self, idle: Duration) {
        // A model in use is not idle. Waiting here would also block the
        // caller's thread for as long as the model takes.
        let mut slot = match self.loaded.try_lock() {
            Ok(slot) => slot,
            Err(std::sync::TryLockError::WouldBlock) => return,
            Err(std::sync::TryLockError::Poisoned(_)) => self.lock(),
        };
        if slot.as_ref().is_some_and(|loaded| loaded.last_used.elapsed() >= idle) {
            *slot = None;
        }
    }

    /// A model that panicked in the middle of a run is dropped, not reused.
    fn lock(&self) -> MutexGuard<'_, Option<Loaded>> {
        self.loaded.lock().unwrap_or_else(|poisoned| {
            self.loaded.clear_poison();
            let mut slot = poisoned.into_inner();
            *slot = None;
            slot
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Fixed;

    impl TextToVector for Fixed {
        fn vector(&mut self, text: &str) -> Result<Vec<u8>> {
            assert_ne!(text, "panic");
            anyhow::ensure!(text != "fail", "failed");
            Ok(vec![text.len() as u8])
        }
    }

    fn counting_loads() -> (Arc<SharedMeaningModel>, Arc<AtomicUsize>) {
        let loads = Arc::new(AtomicUsize::new(0));
        let counter = loads.clone();
        let model = SharedMeaningModel::from_loader(move || {
            counter.fetch_add(1, Ordering::SeqCst);
            Ok(Box::new(Fixed))
        });
        (Arc::new(model), loads)
    }

    #[tokio::test]
    async fn the_model_loads_once_and_again_only_after_it_was_idle() {
        let (model, loads) = counting_loads();
        assert_eq!(model.vector("abc".into()).await.unwrap(), [3]);
        model.vector("abcd".into()).await.unwrap();
        model.unload_after(Duration::from_secs(300));
        model.vector("abc".into()).await.unwrap();
        assert_eq!(loads.load(Ordering::SeqCst), 1);

        model.unload_after(Duration::ZERO);
        model.vector("abc".into()).await.unwrap();
        assert_eq!(loads.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn a_model_that_failed_or_panicked_is_loaded_again() {
        let (model, loads) = counting_loads();
        for (text, loaded) in [("panic", 2), ("fail", 3)] {
            assert!(model.vector(text.into()).await.is_err());
            assert_eq!(model.vector("abc".into()).await.unwrap(), [3]);
            assert_eq!(loads.load(Ordering::SeqCst), loaded);
        }
    }

    #[tokio::test]
    async fn a_missing_model_is_named_and_not_downloaded() {
        let folder = tempfile::tempdir().unwrap();
        let model = Arc::new(SharedMeaningModel::in_own_process(
            "/nowhere/misa".into(),
            folder.path().into(),
        ));
        let error = model.vector("abc".into()).await.unwrap_err();
        assert_eq!(error.to_string(), "the search model is not downloaded");
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 0);
    }
}
