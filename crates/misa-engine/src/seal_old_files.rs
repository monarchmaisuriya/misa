//! Seals the files recorded before encryption: pictures, videos, audio,
//! pending transcripts, notes and chats. Writers seal every new file from the
//! start, so this only ever finds files from before the upgrade.
//!
//! It walks only the folders Misa records into, on one background thread at the lowest priority, so recording goes on.
//! Each file is sealed under its path lock (see `misa_db::sealed::lock_path`).

use std::path::Path;
use std::time::Duration;

use tracing::{info, warn};

/// The folders Misa records into. Every other folder stays plain: exported
/// videos, the work folder, job definitions and outside plugins, which other
/// programs or Misa's plugin loader read as plain files.
pub const RECORDING_FOLDERS: &[&str] = &["data", "notes", "chats"];

/// The pause between two files, so the disk stays free for recording.
const PAUSE_BETWEEN_FILES: Duration = Duration::from_millis(5);

#[derive(Debug, Default, PartialEq, Eq)]
pub struct SealReport {
    /// Files that were sealed, or unsealed by `unseal_all_files`.
    pub changed: u64,
    pub failed: u64,
}

/// Starts sealing older files in the background when a data key is set.
pub fn start(base_dir: &Path) {
    if !misa_db::sealed::seals_new_files() {
        return;
    }
    let base_dir = base_dir.to_path_buf();
    let started = std::thread::Builder::new().name("seal-old-files".into()).spawn(move || {
        // SAFETY: changes only this thread's own scheduling class.
        unsafe { libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_BACKGROUND, 0) };
        let report = seal_old_files(&base_dir, PAUSE_BETWEEN_FILES);
        if report.changed > 0 || report.failed > 0 {
            info!("sealed {} files recorded before encryption, {} failed", report.changed, report.failed);
        }
    });
    if let Err(e) = started {
        warn!("could not start sealing older files: {e}");
    }
}

/// Seals every plain file under `base_dir`'s recording folders. Files directly
/// in `base_dir` (the database, settings, tokens, logs and the lock) and every
/// other folder are left alone.
pub fn seal_old_files(base_dir: &Path, pause: Duration) -> SealReport {
    walk_data_files(base_dir, pause, misa_db::sealed::seal_in_place)
}

/// Writes every sealed file under the same folders back as plain bytes, for
/// going back to a build without encryption. Misa must not be running.
pub fn unseal_all_files(base_dir: &Path) -> SealReport {
    walk_data_files(base_dir, Duration::ZERO, misa_db::sealed::unseal_in_place)
}

/// Counts the files `seal_old_files` would still seal, without changing any;
/// `changed` holds the count. For `misa doctor`.
pub fn count_unsealed_files(base_dir: &Path) -> SealReport {
    walk_data_files(base_dir, Duration::ZERO, misa_db::sealed::is_unsealed_file)
}

/// The first sealed file in the recording folders, if any. A sealed file is
/// encrypted data even when the database is missing or plain, so its key
/// must never be replaced by a new one.
pub fn first_sealed_file(base_dir: &Path) -> Option<std::path::PathBuf> {
    RECORDING_FOLDERS.iter().find_map(|name| {
        let folder = base_dir.join(name);
        std::fs::symlink_metadata(&folder).is_ok_and(|m| m.is_dir()).then(|| find_sealed(&folder)).flatten()
    })
}

fn find_sealed(folder: &Path) -> Option<std::path::PathBuf> {
    use std::io::Read;
    for entry in std::fs::read_dir(folder).ok()?.flatten() {
        let Ok(kind) = entry.file_type() else { continue };
        let path = entry.path();
        if kind.is_dir() {
            if let Some(found) = find_sealed(&path) {
                return Some(found);
            }
        } else if kind.is_file() {
            let mut start = Vec::with_capacity(8);
            let read = std::fs::File::open(&path).and_then(|file| file.take(8).read_to_end(&mut start));
            if read.is_ok() && misa_db::sealed::is_sealed(&start) {
                return Some(path);
            }
        }
    }
    None
}

type FileChange = fn(&Path) -> std::io::Result<bool>;

fn walk_data_files(base_dir: &Path, pause: Duration, change: FileChange) -> SealReport {
    let mut report = SealReport::default();
    for name in RECORDING_FOLDERS {
        let folder = base_dir.join(name);
        // A link in place of a recording folder is never followed.
        if std::fs::symlink_metadata(&folder).is_ok_and(|m| m.is_dir()) {
            change_folder(&folder, pause, change, &mut report);
        }
    }
    report
}

fn change_folder(folder: &Path, pause: Duration, change: FileChange, report: &mut SealReport) {
    let Ok(entries) = std::fs::read_dir(folder) else { return };
    for entry in entries.flatten() {
        // Links are never followed, so nothing outside the folder is touched.
        let Ok(kind) = entry.file_type() else { continue };
        let path = entry.path();
        if kind.is_dir() {
            change_folder(&path, pause, change, report);
            continue;
        }
        // A name with ".tmp" is a file another task is still writing.
        if !kind.is_file() || entry.file_name().to_string_lossy().contains(".tmp") {
            continue;
        }
        match change(&path) {
            Ok(true) => {
                report.changed += 1;
                std::thread::sleep(pause);
            }
            Ok(false) => {}
            Err(e) => {
                report.failed += 1;
                warn!("could not change {}: {e}", path.display());
            }
        }
    }
}
