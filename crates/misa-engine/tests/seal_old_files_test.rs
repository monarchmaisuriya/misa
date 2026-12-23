//! Files recorded before encryption are sealed in place, and the files that
//! must stay plain are left alone.
#![cfg(target_os = "macos")]

use std::path::Path;
use std::time::Duration;

use misa_db::sealed::{is_sealed, read_data_file};
use misa_engine::data_unlock::{encrypted_data_exists, key_opens_data};
use misa_engine::seal_old_files::{count_unsealed_files, first_sealed_file, seal_old_files, unseal_all_files, SealReport};

fn put(base: &Path, relative: &str, content: &[u8]) {
    let path = base.join(relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
}

fn on_disk(base: &Path, relative: &str) -> Vec<u8> {
    std::fs::read(base.join(relative)).unwrap()
}

#[test]
fn older_recordings_are_sealed_and_plain_files_are_left_alone() {
    assert!(misa_db::set_data_key([8u8; 32]));
    let data = tempfile::tempdir().unwrap();
    let base = data.path();
    let outside = tempfile::tempdir().unwrap();
    put(outside.path(), "elsewhere.txt", b"not Misa's");

    let to_seal = [
        "data/data/2026-12-21/screen.mp4",
        "data/pending-transcriptions/chunk-4.json",
        "notes/daily/2026-12-21.md",
        "chats/abc.json",
    ];
    for name in to_seal {
        put(base, name, format!("plain {name}").as_bytes());
    }
    let left_plain = [
        "config.toml",
        "token",
        "misa.2026-12-21.0.log",
        "exports/meeting.mp4",
        "tmp/work",
        "jobs/daily-note/job.md",
        "plugins/word-count/manifest.toml",
        "plugins/word-count/plugin.wasm",
        "backups/db-copy.sqlite",
        "data/data/2026-12-21/a.merged-1.tmp.mp4",
    ];
    for name in left_plain {
        put(base, name, format!("plain {name}").as_bytes());
    }
    put(base, "data/empty.mp4", b"");
    std::os::unix::fs::symlink(outside.path().join("elsewhere.txt"), base.join("data/link.txt")).unwrap();

    assert!(!encrypted_data_exists(base), "plain files are not encrypted data");
    assert_eq!(first_sealed_file(base), None);
    assert_eq!(count_unsealed_files(base), SealReport { changed: 4, failed: 0 }, "counting changes nothing");
    assert_eq!(count_unsealed_files(base), SealReport { changed: 4, failed: 0 });
    assert_eq!(seal_old_files(base, Duration::ZERO), SealReport { changed: 4, failed: 0 });
    assert_eq!(count_unsealed_files(base), SealReport::default(), "every file is sealed");
    assert!(encrypted_data_exists(base), "sealed files are encrypted data, with no database at all");

    for name in to_seal {
        assert!(is_sealed(&on_disk(base, name)), "{name} is sealed");
        assert_eq!(read_data_file(&base.join(name)).unwrap(), format!("plain {name}").as_bytes(), "{name} reads back");
    }
    for name in left_plain {
        assert_eq!(on_disk(base, name), format!("plain {name}").as_bytes(), "{name} stays plain");
    }
    assert_eq!(on_disk(base, "data/empty.mp4"), b"");
    assert_eq!(on_disk(outside.path(), "elsewhere.txt"), b"not Misa's", "a link is not followed");

    assert_eq!(seal_old_files(base, Duration::ZERO), SealReport::default(), "a second pass finds nothing");

    assert_eq!(unseal_all_files(base), SealReport { changed: 4, failed: 0 });
    for name in to_seal.iter().chain(left_plain.iter()) {
        assert_eq!(on_disk(base, name), format!("plain {name}").as_bytes(), "{name} is plain again");
    }
    assert_eq!(on_disk(outside.path(), "elsewhere.txt"), b"not Misa's");
    assert_eq!(unseal_all_files(base), SealReport::default(), "nothing is left to unseal");
    assert!(!encrypted_data_exists(base));
}

#[tokio::test]
async fn a_key_is_checked_against_a_sealed_file_when_there_is_no_encrypted_database() {
    assert!(misa_db::set_data_key([8u8; 32]));
    let data = tempfile::tempdir().unwrap();
    let base = data.path();
    assert!(!key_opens_data(base, &[8u8; 32]).await, "nothing to check against");

    put(base, "notes/daily/2026-12-21.md", b"a note");
    put(base, "db.sqlite", b"");
    assert_eq!(seal_old_files(base, Duration::ZERO), SealReport { changed: 1, failed: 0 });
    assert!(key_opens_data(base, &[8u8; 32]).await, "the right key opens the sealed note");
    assert!(!key_opens_data(base, &[9u8; 32]).await, "a wrong key does not");
}
