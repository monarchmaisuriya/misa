//! Misa's database is encrypted, so every open must go through the keyed
//! options in `data_file.rs`. An open built any other way would create or
//! read the file without the key, and a new database would be written in
//! plain form. This test reads the production source of every crate and
//! refuses those other ways in. Test modules are skipped: tests open plain
//! scratch databases on purpose.

use std::fs;
use std::path::{Path, PathBuf};

/// Ways to build a SQLite open that bypass the data key.
const UNKEYED_OPENS: &[&str] = &[
    "SqliteConnectOptions::new(",
    "create_database(",
    "SqlitePool::connect(",
];

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// The file's text up to its first test module.
fn production_part(text: &str) -> &str {
    let mut cut = text.len();
    let mut offset = 0;
    let mut previous_was_cfg_test = false;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim();
        if previous_was_cfg_test && trimmed.starts_with("mod ") {
            cut = offset;
            break;
        }
        previous_was_cfg_test = trimmed == "#[cfg(test)]";
        offset += line.len();
    }
    &text[..cut]
}

fn workspace_crates() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf()
}

#[test]
fn production_code_opens_the_database_only_through_the_keyed_options() {
    let mut files = Vec::new();
    for krate in fs::read_dir(workspace_crates()).unwrap() {
        let src = krate.unwrap().path().join("src");
        if src.is_dir() {
            rust_files(&src, &mut files);
        }
    }
    assert!(files.len() > 100, "scan found only {} files", files.len());

    let mut found = Vec::new();
    for file in &files {
        if file.ends_with("misa-db/src/data_file.rs") {
            continue;
        }
        let text = fs::read_to_string(file).unwrap();
        for pattern in UNKEYED_OPENS {
            if production_part(&text).contains(pattern) {
                found.push(format!("{} uses {pattern}", file.display()));
            }
        }
    }
    assert!(found.is_empty(), "unkeyed database opens:\n{}", found.join("\n"));
}

#[test]
fn the_database_manager_wraps_its_parsed_options_with_the_key() {
    let db = fs::read_to_string(workspace_crates().join("misa-db/src/db.rs")).unwrap();
    let db = production_part(&db);
    let parsed = db.find(".parse::<SqliteConnectOptions>()").expect("DatabaseManager parses its options");
    let keyed = db[parsed..].find("with_data_key(").expect("parsed options are keyed");
    let pooled = db[parsed..].find(".connect_with(").expect("pools connect with the options");
    assert!(keyed < pooled, "the key must be added before any pool connects");
}

#[test]
fn every_program_that_opens_the_database_loads_the_key_first() {
    let crates = workspace_crates();
    let recorder = fs::read_to_string(crates.join("misa-engine/src/bin/misa-engine.rs")).unwrap();
    let unlock = recorder.find("unlock_for_recording(").expect("the recorder loads the key");
    let open = recorder.find("DatabaseManager::new(").expect("the recorder opens the database");
    assert!(unlock < open, "the recorder must load the key before it opens the database");

    let window = fs::read_to_string(crates.join("misa-window/src/main.rs")).unwrap();
    let main_body = &window[window.find("fn main(").expect("window main")..];
    assert!(main_body.contains("unlock_data("), "the window must load the key");
}
