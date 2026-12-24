//! The owner's goals: one short text that every chat turn reads, so answers
//! keep what the owner is working toward in mind. It lives in `goals.md` in
//! the data folder, encrypted like the other recorded files.

use std::io;
use std::path::Path;
use std::sync::Mutex;

pub const FILE: &str = "goals.md";
/// Goals go into every chat turn, so they stay short.
pub const LONGEST: usize = 4_000;

/// Checks a text before it is saved.
pub fn check(text: &str) -> Result<(), String> {
    if text.chars().count() > LONGEST {
        return Err(format!("goals must be at most {LONGEST} characters"));
    }
    Ok(())
}

/// The saved goals; empty when none were saved.
pub fn load(data_dir: &Path) -> io::Result<String> {
    match misa_db::sealed::read_data_text(&data_dir.join(FILE)) {
        Ok(text) => Ok(text),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(e),
    }
}

/// Replaces the goals after checking them. Saving an empty text keeps an
/// empty file, which reads the same as none.
pub fn save(data_dir: &Path, text: &str) -> Result<(), String> {
    check(text)?;
    static SAVING: Mutex<()> = Mutex::new(());
    let _one_at_a_time = SAVING.lock().unwrap_or_else(|e| e.into_inner());
    misa_db::sealed::write_data_file(&data_dir.join(FILE), text.as_bytes())
        .map_err(|e| format!("could not save {FILE}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn goals_are_empty_until_saved_and_read_back_as_saved() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load(dir.path()).unwrap(), "");
        save(dir.path(), "Ship billing by Friday\nLearn Rust async").unwrap();
        assert_eq!(load(dir.path()).unwrap(), "Ship billing by Friday\nLearn Rust async");
        save(dir.path(), "").unwrap();
        assert_eq!(load(dir.path()).unwrap(), "");
    }

    #[test]
    fn goals_over_the_limit_are_refused_and_the_old_ones_kept() {
        let dir = tempfile::tempdir().unwrap();
        save(dir.path(), "Old").unwrap();
        let error = save(dir.path(), &"é".repeat(LONGEST + 1)).unwrap_err();
        assert!(error.contains("4000"), "{error}");
        assert_eq!(load(dir.path()).unwrap(), "Old");
        assert!(check(&"é".repeat(LONGEST)).is_ok());
    }
}
