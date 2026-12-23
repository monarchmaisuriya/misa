//! Path resolution for Misa data directory.

use std::path::Path;
use std::{env, path::PathBuf};

/// Default Misa data directory. When `MISA_DATA_DIR` is set (e.g. for E2E tests),
/// that path is used; otherwise `~/.misa`.
pub fn default_misa_data_dir() -> PathBuf {
    env::var("MISA_DATA_DIR")
        .ok()
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            dirs::home_dir()
                .unwrap_or_else(|| PathBuf::from("/tmp"))
                .join(".misa")
        })
}

/// The data folder from a `--data-dir` option, or the default one. A relative
/// path is made absolute against the current folder once, here, so programs
/// Misa starts in another folder (note runners) get a path that still works.
pub fn data_dir_from(custom_path: Option<&str>) -> std::io::Result<PathBuf> {
    match custom_path {
        Some(path) => std::path::absolute(path),
        None => Ok(default_misa_data_dir()),
    }
}

/// Recursively copy the directory tree at `src` into `dst`, creating `dst`
/// (and parents) if missing and overwriting any existing files. Symlinks are
/// skipped to avoid cycles and surprising escapes outside the tree. Used to
/// copy a skill folder into the misa skills store and to mirror that
/// store into each pi session's `.pi/skills/`.
pub fn copy_dir_all(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if file_type.is_dir() {
            copy_dir_all(&from, &to)?;
        } else if file_type.is_file() {
            std::fs::copy(&from, &to)?;
        }
        // symlinks intentionally skipped
    }
    Ok(())
}

/// Tell macOS Spotlight to skip this directory. The dir holds a multi-GB
/// SQLite DB plus video chunks that get rewritten constantly; letting
/// `mds_stores` re-index every write wastes CPU and produces no useful
/// search results. `.metadata_never_index` is Apple's documented opt-out.
/// No-op on non-macOS. Best-effort: failure is silently ignored.
pub fn ensure_spotlight_excluded(dir: &Path) {
    #[cfg(target_os = "macos")]
    {
        let marker = dir.join(".metadata_never_index");
        if !marker.exists() {
            let _ = std::fs::File::create(&marker);
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = dir;
    }
}

#[cfg(test)]
mod data_dir_tests {
    use super::*;

    #[test]
    fn a_relative_data_dir_becomes_absolute_against_the_current_folder() {
        let dir = data_dir_from(Some("mydata")).unwrap();
        assert!(dir.is_absolute(), "{}", dir.display());
        assert_eq!(dir, env::current_dir().unwrap().join("mydata"));
        assert_eq!(data_dir_from(Some("/a/b")).unwrap(), PathBuf::from("/a/b"));
    }
}
