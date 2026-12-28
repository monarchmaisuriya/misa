//! The inline writing helper and the actions on selected text: the settings
//! and saved words every part shares, the add-ons, the action runner, and on
//! macOS the service that watches typing and the panel it shows.

pub mod actions;
pub mod extensions;
pub mod overlay;
#[cfg(target_os = "macos")]
pub mod service;
pub mod store;
pub mod tap;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use misa_writing::learn::Learned;
use misa_writing::settings::WritingSettings;
use misa_writing::stats::{Event, Stats};

/// Whether the typing service runs, and why not when it does not.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub running: bool,
    pub reason: String,
}

/// What the routes and the typing service share for one data folder.
pub struct Hub {
    pub data_dir: PathBuf,
    settings: RwLock<Arc<WritingSettings>>,
    status: Mutex<Status>,
    /// Suggestions are paused everywhere until this time; 0 when not paused.
    paused_until_ms: AtomicU64,
    learned: Mutex<Learned>,
    stats: Mutex<Stats>,
    recent_emoji: Mutex<Vec<String>>,
    /// Why a saved file could not be read, by file name. A file listed here
    /// is never written, so what it holds is not lost.
    faults: Mutex<BTreeMap<&'static str, String>>,
    /// Held while the settings are read, changed and saved, so two changes
    /// at once cannot lose one.
    saving: Mutex<()>,
    /// True while the Writing help plugin is switched on.
    plugin_on: AtomicBool,
}

/// Keeps the hub's plugin switch on until dropped.
pub struct PluginOn(Arc<Hub>);

impl Drop for PluginOn {
    fn drop(&mut self) {
        self.0.plugin_on.store(false, Ordering::Release);
    }
}

fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn today() -> String {
    misa_time::Local::now().format("%Y-%m-%d").to_string()
}

/// The hub for a data folder, made on first use. A file that cannot be read
/// leaves the helper off with the reason in its status; nothing is reset.
pub fn hub(data_dir: &Path) -> Arc<Hub> {
    static HUBS: OnceLock<Mutex<HashMap<PathBuf, Arc<Hub>>>> = OnceLock::new();
    let mut hubs = locked(HUBS.get_or_init(Default::default));
    hubs.entry(data_dir.to_path_buf()).or_insert_with(|| Arc::new(Hub::open(data_dir))).clone()
}

impl Hub {
    pub(crate) fn open(data_dir: &Path) -> Hub {
        let mut faults = BTreeMap::new();
        let mut note = |file: &'static str, result: Result<(), String>| {
            if let Err(e) = result {
                tracing::warn!("writing: {e}");
                faults.insert(file, e);
            }
        };
        let mut settings = WritingSettings::default();
        note(store::SETTINGS_FILE, store::load_settings(data_dir).map(|saved| settings = saved));
        let mut learned = Learned::default();
        note(store::LEARNED_FILE, store::load_json(data_dir, store::LEARNED_FILE).map(|saved| learned = saved));
        let mut stats = Stats::default();
        note(store::STATS_FILE, store::load_json(data_dir, store::STATS_FILE).map(|saved| stats = saved));
        let mut recent = Vec::new();
        note(store::EMOJI_FILE, store::load_json(data_dir, store::EMOJI_FILE).map(|saved| recent = saved));
        Hub {
            data_dir: data_dir.to_path_buf(),
            settings: RwLock::new(Arc::new(settings)),
            status: Mutex::new(Status::default()),
            paused_until_ms: AtomicU64::new(0),
            learned: Mutex::new(learned),
            stats: Mutex::new(stats),
            recent_emoji: Mutex::new(recent),
            faults: Mutex::new(faults),
            saving: Mutex::new(()),
            plugin_on: AtomicBool::new(false),
        }
    }

    pub fn settings(&self) -> Arc<WritingSettings> {
        self.settings.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Changes the settings in use, saves them, then puts them in use, as
    /// one step. A refused value changes neither the file nor the settings
    /// in use.
    pub fn update(&self, change: impl FnOnce(&mut WritingSettings)) -> Result<Arc<WritingSettings>, String> {
        let _one_at_a_time = locked(&self.saving);
        self.read_settings_again_after_a_fault()?;
        let mut next = (*self.settings()).clone();
        change(&mut next);
        store::save_settings(&self.data_dir, &next)?;
        let next = Arc::new(next);
        *self.settings.write().unwrap_or_else(|e| e.into_inner()) = next.clone();
        Ok(next)
    }

    pub fn replace_settings(&self, settings: WritingSettings) -> Result<(), String> {
        self.update(|current| *current = settings).map(|_| ())
    }

    /// A settings file that could not be read at start is read again before
    /// a save. Once it reads, its values come into use; until then nothing
    /// is saved over it.
    fn read_settings_again_after_a_fault(&self) -> Result<(), String> {
        let mut faults = locked(&self.faults);
        if !faults.contains_key(store::SETTINGS_FILE) {
            return Ok(());
        }
        match store::load_settings(&self.data_dir) {
            Ok(saved) => {
                *self.settings.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(saved);
                faults.remove(store::SETTINGS_FILE);
                Ok(())
            }
            Err(e) => Err(format!(
                "{e}. Nothing was saved, so the file is kept as it is. Fix or remove {} in Misa's data folder, then save again.",
                store::SETTINGS_FILE
            )),
        }
    }

    /// Reads `file` again when it could not be read before, and says whether
    /// it may be written now. Misa opens these files at start, which can be
    /// before the keychain hands over the key they are encrypted with.
    fn readable<T: serde::de::DeserializeOwned + Default>(&self, file: &'static str, held: &Mutex<T>) -> bool {
        let mut faults = locked(&self.faults);
        if !faults.contains_key(file) {
            return true;
        }
        match store::load_json(&self.data_dir, file) {
            Ok(saved) => {
                *locked(held) = saved;
                faults.remove(file);
                true
            }
            Err(e) => {
                faults.insert(file, e);
                false
            }
        }
    }

    /// While the helper is not running, a file that could not be read is
    /// the reason shown when no other is known.
    pub fn status(&self) -> Status {
        let mut status = locked(&self.status).clone();
        if !status.running && status.reason.is_empty() {
            status.reason = locked(&self.faults).values().cloned().collect::<Vec<_>>().join("; ");
        }
        status
    }

    /// Marks the Writing help plugin as on until the value returned is
    /// dropped.
    pub fn plugin_on(self: &Arc<Self>) -> PluginOn {
        self.plugin_on.store(true, Ordering::Release);
        PluginOn(self.clone())
    }

    pub fn is_plugin_on(&self) -> bool {
        self.plugin_on.load(Ordering::Acquire)
    }

    /// Whether the typing service may read keys: the plugin is on and
    /// writing help is on in the settings.
    pub fn wanted(&self) -> bool {
        self.is_plugin_on() && self.settings().enabled
    }

    pub fn set_status(&self, running: bool, reason: &str) {
        *locked(&self.status) = Status { running, reason: reason.to_string() };
    }

    /// 0 when suggestions are not paused everywhere.
    pub fn paused_until_ms(&self) -> u64 {
        let until = self.paused_until_ms.load(Ordering::Acquire);
        if until > now_ms() {
            until
        } else {
            0
        }
    }

    /// Pauses suggestions everywhere for the minutes given; 0 resumes.
    pub fn pause(&self, minutes: u64) -> u64 {
        let until = if minutes == 0 { 0 } else { now_ms() + minutes * 60_000 };
        self.paused_until_ms.store(until, Ordering::Release);
        until
    }

    /// Counts one event when counting is on. Only numbers are kept.
    pub fn count(&self, event: Event) {
        if !self.settings().stats.enabled || !self.readable(store::STATS_FILE, &self.stats) {
            return;
        }
        let mut stats = locked(&self.stats);
        stats.record(&today(), event);
        if let Err(e) = store::save_json(&self.data_dir, store::STATS_FILE, &*stats) {
            tracing::warn!("writing: {e}");
        }
    }

    pub fn stats(&self) -> Stats {
        self.readable(store::STATS_FILE, &self.stats);
        locked(&self.stats).clone()
    }

    pub fn clear_stats(&self) -> Result<(), String> {
        // Clearing is the person's choice to replace whatever the file held.
        locked(&self.faults).remove(store::STATS_FILE);
        let mut stats = locked(&self.stats);
        stats.clear();
        store::save_json(&self.data_dir, store::STATS_FILE, &*stats)
    }

    pub fn learned(&self) -> Learned {
        self.readable(store::LEARNED_FILE, &self.learned);
        locked(&self.learned).clone()
    }

    /// Learns phrases and name spellings from text the person typed.
    pub fn learn(&self, text: &str) {
        if !self.readable(store::LEARNED_FILE, &self.learned) {
            return;
        }
        let mut learned = locked(&self.learned);
        let before = learned.clone();
        learned.observe(text);
        if *learned != before {
            if let Err(e) = store::save_json(&self.data_dir, store::LEARNED_FILE, &*learned) {
                tracing::warn!("writing: {e}");
            }
        }
    }

    pub fn clear_learned(&self) -> Result<(), String> {
        locked(&self.faults).remove(store::LEARNED_FILE);
        let mut learned = locked(&self.learned);
        learned.clear();
        store::save_json(&self.data_dir, store::LEARNED_FILE, &*learned)
    }

    pub fn recent_emoji(&self) -> Vec<String> {
        self.readable(store::EMOJI_FILE, &self.recent_emoji);
        locked(&self.recent_emoji).clone()
    }

    pub fn remember_emoji(&self, glyph: &str) {
        if !self.readable(store::EMOJI_FILE, &self.recent_emoji) {
            return;
        }
        let mut recent = locked(&self.recent_emoji);
        misa_writing::emoji::remember(&mut recent, glyph, 24);
        if let Err(e) = store::save_json(&self.data_dir, store::EMOJI_FILE, &*recent) {
            tracing::warn!("writing: {e}");
        }
    }
}

/// Whether macOS lets Misa read keys and act in other apps, in that order.
#[cfg(target_os = "macos")]
pub fn permissions() -> (bool, bool) {
    (misa_a11y::platform::check_input_monitoring(), cidre::ax::is_process_trusted())
}

#[cfg(not(target_os = "macos"))]
pub fn permissions() -> (bool, bool) {
    (false, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refused_setting_keeps_the_settings_in_use() {
        let dir = tempfile::tempdir().unwrap();
        let hub = Hub::open(dir.path());
        let mut settings = (*hub.settings()).clone();
        settings.enabled = true;
        hub.replace_settings(settings.clone()).unwrap();
        settings.suggestions.max_words = 0;
        assert!(hub.replace_settings(settings).is_err());
        assert!(hub.settings().enabled);
        assert!(hub.settings().suggestions.max_words > 0);
        assert!(Hub::open(dir.path()).settings().enabled, "the saved file holds the last good settings");
    }

    #[test]
    fn a_broken_settings_file_leaves_the_helper_off_and_says_why() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(store::SETTINGS_FILE), "enabled = \"maybe\"\n").unwrap();
        let hub = Hub::open(dir.path());
        assert!(!hub.settings().enabled);
        assert!(hub.status().reason.contains(store::SETTINGS_FILE), "{:?}", hub.status());
    }

    #[test]
    fn a_file_that_could_not_be_read_is_never_written_over() {
        let dir = tempfile::tempdir().unwrap();
        let emoji = dir.path().join(store::EMOJI_FILE);
        std::fs::write(&emoji, b"not what Misa saved").unwrap();
        let settings = dir.path().join(store::SETTINGS_FILE);
        std::fs::write(&settings, "enabled = \"maybe\"\n").unwrap();
        let hub = Hub::open(dir.path());

        hub.remember_emoji("x");
        assert_eq!(std::fs::read(&emoji).unwrap(), b"not what Misa saved");
        let refused = hub.replace_settings(WritingSettings::default()).unwrap_err();
        assert!(refused.contains(store::SETTINGS_FILE), "{refused}");
        assert_eq!(std::fs::read_to_string(&settings).unwrap(), "enabled = \"maybe\"\n");

        hub.set_status(false, "");
        assert!(hub.status().reason.contains(store::SETTINGS_FILE), "the reason outlives a stop: {:?}", hub.status());
    }

    #[test]
    fn a_settings_file_fixed_by_hand_is_read_before_the_next_save() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(store::SETTINGS_FILE);
        std::fs::write(&file, "enabled = \"maybe\"\n").unwrap();
        let hub = Hub::open(dir.path());
        let mut good = WritingSettings::default();
        good.enabled = true;
        std::fs::write(&file, good.to_toml().unwrap()).unwrap();
        let saved = hub.update(|settings| settings.stats.enabled = false).unwrap();
        assert!(saved.enabled, "the fixed file's values are kept");
        assert!(!saved.stats.enabled);
        assert!(hub.status().reason.is_empty());
    }

    #[test]
    fn changes_made_at_the_same_time_are_all_kept() {
        let dir = tempfile::tempdir().unwrap();
        let hub = Arc::new(Hub::open(dir.path()));
        let before = hub.settings().privacy.excluded_apps.len();
        let threads: Vec<_> = (0..8)
            .map(|n| {
                let hub = hub.clone();
                std::thread::spawn(move || {
                    hub.update(|settings| settings.privacy.excluded_apps.push(format!("app.number.{n}"))).unwrap();
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
        assert_eq!(hub.settings().privacy.excluded_apps.len(), before + 8);
        assert_eq!(Hub::open(dir.path()).settings().privacy.excluded_apps.len(), before + 8);
    }

    #[test]
    fn keys_are_read_only_while_the_plugin_and_the_setting_are_both_on() {
        let dir = tempfile::tempdir().unwrap();
        let hub = Arc::new(Hub::open(dir.path()));
        hub.update(|settings| settings.enabled = true).unwrap();
        assert!(!hub.wanted(), "the plugin is off");
        let on = hub.plugin_on();
        assert!(hub.wanted());
        hub.update(|settings| settings.enabled = false).unwrap();
        assert!(!hub.wanted(), "the setting is off");
        hub.update(|settings| settings.enabled = true).unwrap();
        drop(on);
        assert!(!hub.wanted(), "the plugin was switched off");
    }

    #[test]
    fn counts_are_kept_only_while_counting_is_on() {
        let dir = tempfile::tempdir().unwrap();
        let hub = Hub::open(dir.path());
        let mut settings = (*hub.settings()).clone();
        settings.stats.enabled = false;
        hub.replace_settings(settings.clone()).unwrap();
        hub.count(Event::ActionRun);
        assert_eq!(hub.stats().total().actions_run, 0);
        settings.stats.enabled = true;
        hub.replace_settings(settings).unwrap();
        hub.count(Event::ActionRun);
        assert_eq!(Hub::open(dir.path()).stats().total().actions_run, 1);
        hub.clear_stats().unwrap();
        assert_eq!(Hub::open(dir.path()).stats().total().actions_run, 0);
    }

    #[test]
    fn a_pause_ends_and_zero_minutes_resumes() {
        let dir = tempfile::tempdir().unwrap();
        let hub = Hub::open(dir.path());
        assert_eq!(hub.paused_until_ms(), 0);
        assert!(hub.pause(15) > now_ms());
        assert!(hub.paused_until_ms() > 0);
        assert_eq!(hub.pause(0), 0);
        assert_eq!(hub.paused_until_ms(), 0);
    }

    #[test]
    fn a_file_that_could_not_be_read_at_start_is_used_once_it_reads() {
        // At start Misa opens these files before the keychain hands over the key.
        let dir = tempfile::tempdir().unwrap();
        let mut stats = Stats::default();
        stats.record("2026-12-25", Event::ActionRun);
        let mut learned = Learned::default();
        for _ in 0..5 {
            learned.observe("Thanks for the quick reply, Priyanka. Thanks for the quick reply, Priyanka.");
        }
        let files = [store::STATS_FILE, store::LEARNED_FILE, store::EMOJI_FILE];
        for file in files {
            std::fs::write(dir.path().join(file), "not readable yet").unwrap();
        }
        let hub = Hub::open(dir.path());
        hub.count(Event::ActionRun);
        hub.learn("Something else entirely.");
        hub.remember_emoji("A");
        for file in files {
            assert_eq!(std::fs::read_to_string(dir.path().join(file)).unwrap(), "not readable yet", "{file} was written over");
        }
        store::save_json(dir.path(), store::STATS_FILE, &stats).unwrap();
        store::save_json(dir.path(), store::LEARNED_FILE, &learned).unwrap();
        store::save_json(dir.path(), store::EMOJI_FILE, &vec!["B"]).unwrap();
        assert_eq!(hub.stats().total().actions_run, 1);
        assert_eq!(hub.learned(), learned);
        assert_eq!(hub.recent_emoji(), ["B"]);
        hub.count(Event::ActionRun);
        assert_eq!(Hub::open(dir.path()).stats().total().actions_run, 2, "earlier counts are kept");
    }
}
