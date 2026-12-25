//! Saved snippets: named texts the snippet picker pastes into the app in
//! front. They live in `snippets.json` in the data folder, encrypted like the
//! other recorded files.

use std::io;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};

pub const FILE: &str = "snippets.json";
pub const MOST_SNIPPETS: usize = 200;
pub const LONGEST_NAME: usize = 60;
pub const LONGEST_TEXT: usize = 10_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snippet {
    pub name: String,
    pub text: String,
    /// Typing this in any app puts the text in its place, when the writing
    /// helper is on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger: Option<String>,
}

/// Checks a whole list before it is saved.
pub fn check(snippets: &[Snippet]) -> Result<(), String> {
    if snippets.len() > MOST_SNIPPETS {
        return Err(format!("at most {MOST_SNIPPETS} snippets"));
    }
    let mut names = std::collections::HashSet::new();
    let mut triggers = std::collections::HashSet::new();
    for snippet in snippets {
        let name = snippet.name.trim();
        if name.is_empty() || name.chars().count() > LONGEST_NAME {
            return Err(format!("a snippet name must be 1 to {LONGEST_NAME} characters"));
        }
        if name != snippet.name {
            return Err(format!("the snippet name \"{name}\" starts or ends with spaces"));
        }
        if snippet.text.trim().is_empty() || snippet.text.chars().count() > LONGEST_TEXT {
            return Err(format!("the text of \"{name}\" must be 1 to {LONGEST_TEXT} characters"));
        }
        if !names.insert(name.to_lowercase()) {
            return Err(format!("two snippets are named \"{name}\""));
        }
        if let Some(trigger) = &snippet.trigger {
            misa_writing::snippet::valid_trigger(trigger).map_err(|reason| format!("\"{name}\": {reason}"))?;
            if !triggers.insert(trigger.clone()) {
                return Err(format!("two snippets use the trigger \"{trigger}\""));
            }
        }
    }
    Ok(())
}

/// The saved snippets; none when the file does not exist yet.
pub fn load(data_dir: &Path) -> io::Result<Vec<Snippet>> {
    let text = match misa_db::sealed::read_data_text(&data_dir.join(FILE)) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    serde_json::from_str(&text).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("{FILE}: {e}")))
}

/// Replaces the saved list after checking it.
pub fn save(data_dir: &Path, snippets: &[Snippet]) -> Result<(), String> {
    check(snippets)?;
    let json = serde_json::to_vec_pretty(snippets).map_err(|e| e.to_string())?;
    static SAVING: Mutex<()> = Mutex::new(());
    let _one_at_a_time = SAVING.lock().unwrap_or_else(|e| e.into_inner());
    misa_db::sealed::write_data_file(&data_dir.join(FILE), &json).map_err(|e| format!("could not save {FILE}: {e}"))
}

/// Pastes text into the app in front. Only the menu-bar program sets it, so
/// a program without a screen (and every test) never presses keys.
type Paster = fn(&str) -> anyhow::Result<()>;
static PASTER: OnceLock<Paster> = OnceLock::new();

pub fn install_paster(paster: Paster) {
    let _ = PASTER.set(paster);
}

pub fn paster() -> Option<Paster> {
    PASTER.get().copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snippet(name: &str, text: &str) -> Snippet {
        Snippet { name: name.into(), text: text.into(), trigger: None }
    }

    #[test]
    fn a_good_list_passes_and_round_trips_through_the_file() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load(dir.path()).unwrap(), Vec::new());
        let list = vec![snippet("Sign-off", "Thanks,\nM"), snippet("Address", "1 Main St")];
        save(dir.path(), &list).unwrap();
        assert_eq!(load(dir.path()).unwrap(), list);
    }

    #[test]
    fn bad_lists_are_refused_with_the_reason() {
        let cases: Vec<(Vec<Snippet>, &str)> = vec![
            (vec![snippet("", "x")], "name must be"),
            (vec![snippet(&"n".repeat(LONGEST_NAME + 1), "x")], "name must be"),
            (vec![snippet(" padded", "x")], "starts or ends"),
            (vec![snippet("a", "  ")], "text of"),
            (vec![snippet("a", &"x".repeat(LONGEST_TEXT + 1))], "text of"),
            (vec![snippet("Same", "x"), snippet("same", "y")], "two snippets"),
            ((0..=MOST_SNIPPETS).map(|i| snippet(&format!("s{i}"), "x")).collect(), "at most"),
        ];
        for (list, reason) in cases {
            let error = check(&list).unwrap_err();
            assert!(error.contains(reason), "{error}");
        }
        let at_limits = vec![snippet(&"n".repeat(LONGEST_NAME), &"x".repeat(LONGEST_TEXT))];
        assert_eq!(check(&at_limits), Ok(()));
    }

    #[test]
    fn a_refused_list_leaves_the_saved_one_alone() {
        let dir = tempfile::tempdir().unwrap();
        save(dir.path(), &[snippet("a", "x")]).unwrap();
        assert!(save(dir.path(), &[snippet("", "x")]).is_err());
        assert_eq!(load(dir.path()).unwrap(), vec![snippet("a", "x")]);
    }

    #[test]
    fn a_trigger_is_checked_and_used_once_and_old_files_still_load() {
        let with = |name: &str, trigger: &str| Snippet { trigger: Some(trigger.into()), ..snippet(name, "text") };
        assert!(check(&[with("a", ";addr"), with("b", ";sig")]).is_ok());
        assert!(check(&[with("a", "x")]).unwrap_err().contains("2 to 32"));
        assert!(check(&[with("a", "; a")]).unwrap_err().contains("spaces"));
        assert!(check(&[with("a", ";addr"), with("b", ";addr")]).unwrap_err().contains("two snippets use the trigger"));
        let old: Vec<Snippet> = serde_json::from_str(r#"[{"name":"a","text":"t"}]"#).unwrap();
        assert_eq!(old[0].trigger, None);
        assert_eq!(serde_json::to_string(&old).unwrap(), r#"[{"name":"a","text":"t"}]"#);
    }
}
