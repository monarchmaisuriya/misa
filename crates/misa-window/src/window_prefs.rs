//! How the window was left: kept in `window.json` in Misa's data folder, so
//! a reopened window looks the same. A missing or unreadable file means the
//! defaults; the window never refuses to open over it.

use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowPrefs {
    pub sidebar_collapsed: bool,
}

fn file(data_dir: &Path) -> PathBuf {
    data_dir.join("window.json")
}

impl WindowPrefs {
    pub fn load(data_dir: &Path) -> Self {
        let Ok(text) = std::fs::read_to_string(file(data_dir)) else { return Self::default() };
        serde_json::from_str(&text).unwrap_or_else(|e| {
            eprintln!("window.json could not be read, using the defaults: {e}");
            Self::default()
        })
    }

    /// Writes a temporary file, flushes it to disk, then renames it over the
    /// old one, so a crash leaves either the old or the new file, never half.
    pub fn save(&self, data_dir: &Path) -> std::io::Result<()> {
        use std::os::unix::fs::OpenOptionsExt;
        let target = file(data_dir);
        let temporary = data_dir.join(format!(".window.json.{}", std::process::id()));
        let mut out = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&temporary)?;
        out.write_all(serde_json::to_string(self).map_err(std::io::Error::other)?.as_bytes())?;
        out.sync_all()?;
        std::fs::rename(&temporary, &target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn a_saved_choice_is_read_back() {
        let folder = tempfile::tempdir().unwrap();
        WindowPrefs { sidebar_collapsed: true }.save(folder.path()).unwrap();
        assert_eq!(WindowPrefs::load(folder.path()), WindowPrefs { sidebar_collapsed: true });
    }

    #[test]
    fn a_missing_or_broken_file_gives_the_defaults() {
        let folder = tempfile::tempdir().unwrap();
        assert_eq!(WindowPrefs::load(folder.path()), WindowPrefs::default());
        std::fs::write(folder.path().join("window.json"), "{not json").unwrap();
        assert_eq!(WindowPrefs::load(folder.path()), WindowPrefs::default());
    }

    #[test]
    fn the_file_is_owner_only_and_leaves_no_temporary_file() {
        let folder = tempfile::tempdir().unwrap();
        WindowPrefs { sidebar_collapsed: true }.save(folder.path()).unwrap();
        let mode = std::fs::metadata(folder.path().join("window.json")).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let names: Vec<_> = std::fs::read_dir(folder.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, vec![std::ffi::OsString::from("window.json")]);
    }
}
