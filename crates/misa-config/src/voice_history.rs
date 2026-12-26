//! The window and recorder share the local dictation archive contract.
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const MAX_SAMPLES: usize = 30 * 60 * 16_000;

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub enum Retention {
    #[default]
    Five,
    Twenty,
    Fifty,
    ThreeDays,
    TwoWeeks,
    NinetyDays,
    Forever,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct History {
    pub enabled: bool,
    #[serde(default)]
    pub generation: u64,
    pub keep: Retention,
    pub entries: Vec<Entry>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Rewrite {
    pub original: String,
    pub prompt: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Entry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rewrite: Option<Rewrite>,
    pub id: u64,
    pub timestamp: i64,
    pub text: String,
    pub favorite: bool,
    pub imported: bool,
    pub seconds: usize,
}

pub fn folder(data_dir: &Path) -> PathBuf {
    data_dir.join("data").join("dictation")
}

pub fn audio_path(data_dir: &Path, id: u64) -> PathBuf {
    folder(data_dir).join(format!("{id}.wav"))
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
pub enum Action {
    List,
    Enable(bool),
    Keep(Retention),
    Favorite(u64, bool),
    UnfavoriteAndPrune(u64),
    Delete(u64),
    Retry(u64, u64),
    Cancel(u64),
}

impl History {
    /// Entries are newest first. Saved and imported audio stays until deleted.
    pub fn prune(&mut self, now: i64) {
        let mut ordinary = 0;
        let keep = self.keep;
        self.entries.retain(|entry| {
            if entry.favorite || entry.imported {
                return true;
            }
            ordinary += 1;
            let age = now.saturating_sub(entry.timestamp);
            match keep {
                Retention::Five => ordinary <= 5,
                Retention::Twenty => ordinary <= 20,
                Retention::Fifty => ordinary <= 50,
                Retention::ThreeDays => age < 3 * 86400,
                Retention::TwoWeeks => age < 14 * 86400,
                Retention::NinetyDays => age < 90 * 86400,
                Retention::Forever => true,
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recording(id: u64) -> Entry {
        Entry { rewrite: None, id, timestamp: 0, text: "a".into(), favorite: false, imported: false, seconds: 1 }
    }

    #[test]
    fn legacy_transcripts_load_without_an_edit() {
        let old = r#"{"id":3,"timestamp":12,"text":"word","favorite":false,"imported":false,"seconds":1}"#;
        let entry: Entry = serde_json::from_str(old).unwrap();
        assert!(entry.rewrite.is_none());
    }

    #[test]
    fn default_cap_counts_only_ordinary_dictations() {
        let mut history = History {
            entries: vec![recording(8), Entry { favorite: true, ..recording(7) }, recording(6),
                recording(5), recording(4), recording(3), recording(2), Entry { imported: true, ..recording(1) }],
            ..History::default()
        };
        history.prune(0);
        assert_eq!(history.entries.iter().map(|e| e.id).collect::<Vec<_>>(), [8, 7, 6, 5, 4, 3, 1]);
    }
}
