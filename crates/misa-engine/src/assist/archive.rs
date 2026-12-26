#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_key_never_creates_unencrypted_history() {
        let root = tempfile::tempdir().unwrap();
        assert!(Archive::default().save(root.path()).is_err());
        assert!(!root.path().join("data/assist/history.json").exists());
    }

    #[test]
    fn retention_accounts_for_encrypted_bytes_and_inclusive_age() {
        let now = AGE + 5;
        assert_eq!(expired(now, 5), true);
        assert!(!expired(now, 6));
        assert!(expired(now, now + 1));
        assert_eq!(sealed_size(65536), 65536 + 41 + 16);
        assert_eq!(sealed_size(65537), 65537 + 41 + 32);
    }

    #[test]
    fn purge_removes_orphans_but_rejects_linked_folders() {
        let dir = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let media = dir.path().join("data/assist/media");
        let id = Uuid::new_v4().to_string();
        let folder = media.join(&id);
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join(format!("1-{}.wav", Uuid::new_v4()));
        std::fs::write(&file, b"orphan").unwrap();
        prune(dir.path(), 0, Some("*")).unwrap();
        assert!(!file.exists());
        std::os::unix::fs::symlink(other.path(), media.join(Uuid::new_v4().to_string())).unwrap();
        assert!(prune(dir.path(), 0, Some("*")).is_err());
    }
}

use super::{Action, Entry, Routine};
use anyhow::{ensure, Result};
use misa_db::sealed::{self, sealed_size};
use misa_jobs::worker::now_ms;
use serde::{Deserialize, Serialize};
use std::{collections::{BTreeMap, HashSet}, fs, io::ErrorKind, path::{Path, PathBuf}, sync::Mutex};
use uuid::Uuid;

const AGE: i64 = 7 * 86_400_000;
const CAP: u64 = 2_000_000_000;
static MEDIA: Mutex<()> = Mutex::new(());

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Step {
    pub label: String,
    pub action: Action,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Archive {
    version: u8,
    pub history: Vec<Entry>,
    pub routines: Vec<Routine>,
    pub steps: BTreeMap<String, Vec<Step>>,
    pub apps: BTreeMap<String, String>,
    pub onboarded: bool,
    pub ask_key: String,
    pub talk_key: String,
}

impl Default for Archive {
    fn default() -> Self {
        Self {
            version: 1, history: vec![], routines: vec![], steps: BTreeMap::new(),
            apps: BTreeMap::new(), onboarded: false,
            ask_key: "Shift+Command+Space".into(), talk_key: "Control+Space".into(),
        }
    }
}

fn checked_folder(dir: &Path, parts: &[&str], create: bool) -> Result<PathBuf> {
    let mut path = dir.to_owned();
    for part in parts {
        path.push(part);
        if create {
            match fs::create_dir(&path) {
                Ok(()) => {}
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.into()),
            }
        }
        match fs::symlink_metadata(&path) {
            Ok(m) => ensure!(m.is_dir(), "Expected a local Assist folder."),
            Err(e) if !create && e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(path)
}

impl Archive {
    pub fn load(dir: &Path) -> Result<Self> {
        let path = checked_folder(dir, &["data", "assist"], false)?.join("history.json");
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e.into()),
            Ok(m) => ensure!(m.is_file() && m.len() <= 32 * 1024 * 1024, "Invalid Assist history file."),
        }
        let bytes = sealed::unseal_data(&fs::read(path)?)?;
        let store: Self = serde_json::from_slice(&bytes)?;
        ensure!(store.version == 1, "Unknown Assist history version.");
        Ok(store)
    }

    pub fn save(&self, dir: &Path) -> Result<()> {
        ensure!(sealed::seals_new_files(), "Unlock Misa before saving Assist history.");
        let path = checked_folder(dir, &["data", "assist"], true)?.join("history.json");
        let bytes = serde_json::to_vec(self)?;
        ensure!(sealed_size(bytes.len()) <= 32 * 1024 * 1024, "Assist history is full.");
        sealed::write_data_file(&path, &bytes)?;
        Ok(())
    }

    pub fn checkpoint(&mut self, entry: &Entry) {
        let mut pending = entry.clone();
        pending.status = "Interrupted".into();
        pending.replayable = false;
        pending.savable = false;
        self.remove(&pending.id);
        self.history.insert(0, pending);
        if self.history.len() > 200 {
            let last = self.history[200].id.clone();
            self.remove(&last);
        }
    }

    pub fn finish(&mut self, entry: Entry, app: Option<String>, steps: Vec<Step>) {
        // A concurrent delete or eviction wins over delayed session finalization.
        let Some(row) = self.history.iter_mut().find(|e| e.id == entry.id) else { return };
        if entry.savable {
            self.steps.insert(entry.id.clone(), steps);
            if let Some(app) = app { self.apps.insert(entry.id.clone(), app); }
        }
        *row = entry;
    }

    pub fn remove(&mut self, id: &str) {
        self.history.retain(|v| v.id != id);
        self.steps.remove(id);
        self.apps.remove(id);
    }

    pub fn save_routine(&mut self, id: &str, name: &str) -> Result<()> {
        let name = name.trim();
        ensure!(!name.is_empty() && name.chars().count() <= 80 && !name.contains(char::is_control),
            "Enter a routine name up to 80 characters.");
        ensure!(self.routines.len() < 32 && !self.routines.iter().any(|r| r.name.eq_ignore_ascii_case(name)),
            "Choose a unique routine name or remove an existing routine.");
        ensure!(self.history.iter().any(|e| e.id == id && e.savable), "This session cannot be saved as a routine.");
        let steps = self.steps.get(id).ok_or_else(|| anyhow::anyhow!("Steps missing."))?.clone();
        ensure!((1..=40).contains(&steps.len()) && steps.iter().all(|s| !s.label.is_empty() && matches!(s.action, Action::Click {..} | Action::Scroll {..})), "Steps cannot be reused.");
        let app = self.apps.get(id).ok_or_else(|| anyhow::anyhow!("Application missing."))?.clone();
        let key = Uuid::new_v4().to_string();
        self.steps.insert(key.clone(), steps);
        self.routines.push(Routine { id: key, name: name.into(), app });
        Ok(())
    }
}

fn expired(now: i64, then: i64) -> bool {
    then > now || now.saturating_sub(then) >= AGE
}

pub(super) fn prune(dir: &Path, reserve: u64, purge: Option<&str>) -> Result<HashSet<String>> {
    let _guard = MEDIA.lock().unwrap_or_else(|e| e.into_inner());
    prune_locked(dir, reserve, purge)
}

fn prune_locked(dir: &Path, reserve: u64, purge: Option<&str>) -> Result<HashSet<String>> {
    let path = checked_folder(dir, &["data", "assist", "media"], false)?;
    let folders = match fs::read_dir(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(HashSet::new()),
        entries => entries?,
    };
    let mut total = reserve;
    let mut chunks = Vec::new();
    for item in folders {
        let item = item?;
        let id = item.file_name().to_string_lossy().into_owned();
        ensure!(Uuid::parse_str(&id).is_ok() && item.file_type()?.is_dir(), "Unexpected media folder.");
        for file in fs::read_dir(item.path())? {
            let file = file?;
            ensure!(file.file_type()?.is_file(), "Unexpected media link.");
            let name = file.file_name();
            let name = name.to_string_lossy();
            let (time, suffix) = name.split_once('-').ok_or_else(|| anyhow::anyhow!("Invalid recording name."))?;
            let (key, ext) = suffix.trim_end_matches(".tmp").rsplit_once('.').ok_or_else(|| anyhow::anyhow!("Missing media type."))?;
            ensure!(Uuid::parse_str(key).is_ok() && matches!(ext, "jpg" | "wav"), "Unknown Assist recording.");
            let bytes = file.metadata()?.len();
            total = total.checked_add(bytes).ok_or_else(|| anyhow::anyhow!("Assist archive too large."))?;
            chunks.push((time.parse::<i64>()?, file.path(), id.clone(), bytes, name.ends_with(".tmp")));
        }
    }
    chunks.sort_unstable();
    let mut retained = HashSet::new();
    let now = now_ms();
    for (at, path, id, bytes, abandoned) in chunks {
        if abandoned || expired(now, at) || purge == Some("*") || purge == Some(&id) || total > CAP {
            fs::remove_file(path)?;
            total -= bytes;
        } else {
            retained.insert(id);
        }
    }
    ensure!(total <= CAP, "Assist recording exceeds the storage limit.");
    Ok(retained)
}

#[cfg(test)]
pub(super) fn media_locked() -> bool {
    MEDIA.try_lock().is_err()
}

pub(super) fn record(dir: &Path, id: &str, extension: &str, data: &[u8], authorized: impl Fn() -> bool) -> Result<()> {
    ensure!(sealed::seals_new_files() && Uuid::parse_str(id).is_ok(), "A data key and active session are required.");
    let _guard = MEDIA.lock().unwrap_or_else(|e| e.into_inner());
    // Recheck after waiting for any concurrent purge, without holding the session lock over disk I/O.
    ensure!(authorized(), "Recording ended.");
    let name = format!("{}-{}.{}", now_ms(), Uuid::new_v4(), extension);
    let mut payload = format!("MISA-ASSIST-1\n{id}\n{name}\n").into_bytes();
    payload.extend_from_slice(data);
    let size = sealed_size(payload.len());
    ensure!(size <= 4 * 1024 * 1024, "Recording chunk exceeds 4 MiB.");
    prune_locked(dir, size as u64, None)?;
    ensure!(authorized(), "Recording ended.");
    let path = checked_folder(dir, &["data", "assist", "media", id], true)?.join(name);
    sealed::write_data_file(&path, &payload)?;
    Ok(())
}
