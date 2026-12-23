//! With a data key set, recorded files are written sealed and read back whole,
//! and a sealed file reaches a tool only through a file with no name.

use misa_db::sealed::{self, ToolInput};
use std::io::Read;

#[test]
fn files_are_sealed_on_disk_and_read_back_whole() {
    assert!(misa_db::set_data_key([7u8; 32]));
    let work = tempfile::tempdir().unwrap();
    sealed::set_work_dir(work.path().join("tmp"));
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("frame.jpg");
    let content: Vec<u8> = (0..200_000u32).map(|n| (n % 251) as u8).collect();

    assert!(sealed::seals_new_files());
    sealed::write_data_file(&path, &content).unwrap();

    let on_disk = std::fs::read(&path).unwrap();
    assert!(on_disk.starts_with(b"MISASEAL"), "the file on disk is sealed");
    assert!(!on_disk.windows(64).any(|w| w == &content[1000..1064]), "no plain content on disk");
    assert_eq!(sealed::read_data_file(&path).unwrap(), content);

    match sealed::tool_input(&path).unwrap() {
        ToolInput::Unnamed(mut file) => {
            let mut given = Vec::new();
            file.read_to_end(&mut given).unwrap();
            assert_eq!(given, content, "the tool gets the plain content");
        }
        ToolInput::Path(_) => panic!("a sealed file must not reach a tool by its path"),
    }
    let names: Vec<_> = std::fs::read_dir(work.path().join("tmp")).unwrap().collect();
    assert!(names.is_empty(), "the plain copy has no name in the work folder");
}

#[test]
fn text_files_are_sealed_and_read_back_as_text() {
    assert!(misa_db::set_data_key([7u8; 32]));
    let folder = tempfile::tempdir().unwrap();
    let note = folder.path().join("note.md");
    sealed::write_data_file(&note, "## Summary\nFixed the deploy.".as_bytes()).unwrap();
    assert!(sealed::is_sealed(&std::fs::read(&note).unwrap()), "the note is sealed on disk");
    assert_eq!(sealed::read_data_text(&note).unwrap(), "## Summary\nFixed the deploy.");

    let not_text = folder.path().join("bytes.md");
    sealed::write_data_file(&not_text, &[0xff, 0xfe, 0x00]).unwrap();
    assert_eq!(sealed::read_data_text(&not_text).unwrap_err().kind(), std::io::ErrorKind::InvalidData);
}

#[test]
fn a_file_deleted_while_its_lock_is_held_is_not_written_back() {
    assert!(misa_db::set_data_key([7u8; 32]));
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("old.mp4");
    std::fs::write(&path, b"recorded before encryption").unwrap();

    let held = sealed::lock_path(&path);
    let sealing = {
        let path = path.clone();
        std::thread::spawn(move || sealed::seal_in_place(&path))
    };
    std::thread::sleep(std::time::Duration::from_millis(150));
    assert!(!sealing.is_finished(), "sealing waits for the lock");
    std::fs::remove_file(&path).unwrap();
    drop(held);

    assert!(!sealing.join().unwrap().unwrap(), "nothing is sealed");
    assert!(!path.exists(), "the deleted file stays deleted");
}

#[test]
fn deleting_waits_while_a_file_is_being_sealed() {
    assert!(misa_db::set_data_key([7u8; 32]));
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("old.jpg");
    std::fs::write(&path, b"a picture").unwrap();

    let held = sealed::lock_path(&path);
    let deleting = {
        let path = path.clone();
        std::thread::spawn(move || sealed::remove_data_file(&path))
    };
    std::thread::sleep(std::time::Duration::from_millis(150));
    assert!(path.exists(), "the delete waits for the lock");
    drop(held);
    deleting.join().unwrap().unwrap();
    assert!(!path.exists());
}

#[test]
fn writing_waits_while_a_file_is_being_sealed() {
    assert!(misa_db::set_data_key([7u8; 32]));
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("chat.json");
    std::fs::write(&path, b"older").unwrap();

    let held = sealed::lock_path(&path);
    let writing = {
        let path = path.clone();
        std::thread::spawn(move || sealed::write_data_file(&path, b"newer"))
    };
    std::thread::sleep(std::time::Duration::from_millis(150));
    assert_eq!(std::fs::read(&path).unwrap(), b"older", "the write waits for the lock");
    drop(held);
    writing.join().unwrap().unwrap();
    assert_eq!(sealed::read_data_file(&path).unwrap(), b"newer");
}

#[test]
fn a_plain_file_is_sealed_in_place_once() {
    assert!(misa_db::set_data_key([7u8; 32]));
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("chunk.json");
    std::fs::write(&path, b"{\"text\":\"hello\"}").unwrap();

    assert!(sealed::seal_in_place(&path).unwrap());
    assert!(sealed::is_sealed(&std::fs::read(&path).unwrap()));
    assert_eq!(sealed::read_data_file(&path).unwrap(), b"{\"text\":\"hello\"}");
    assert!(!sealed::seal_in_place(&path).unwrap(), "a sealed file is left as it is");
    assert!(!folder.path().join("chunk.json.tmp").exists());
}

#[test]
fn only_work_folders_whose_task_ended_are_removed() {
    let folder = tempfile::tempdir().unwrap();
    let work = folder.path().join("tmp");

    let running = sealed::new_work_folder(&work).unwrap();
    std::fs::write(running.as_ref().join("frame.png"), b"plain").unwrap();
    // What a crashed export leaves: its folder and lock file, with no
    // process holding the lock, because the kernel drops it at exit.
    let crashed = work.join("work-crashed");
    std::fs::create_dir(&crashed).unwrap();
    std::fs::write(crashed.join(".held"), b"").unwrap();
    std::fs::write(crashed.join("frame.png"), b"plain").unwrap();
    let being_made = work.join("work-new");
    std::fs::create_dir(&being_made).unwrap();
    std::fs::write(work.join("other-file"), b"kept").unwrap();

    assert_eq!(sealed::remove_abandoned_work(&work), 1);
    assert!(!crashed.exists(), "the abandoned folder is gone");
    assert!(running.as_ref().join("frame.png").exists(), "a running task's folder is kept");
    assert!(being_made.exists(), "a folder without its lock file yet is kept");
    assert!(work.join("other-file").exists(), "only work folders are touched");

    let running_path = running.as_ref().to_path_buf();
    drop(running);
    assert!(!running_path.exists(), "a task that ends removes its own folder");
}
