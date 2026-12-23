//! With a data key set, chats and notes are stored sealed, and the readers
//! that agents and the window use get the plain text back. A note written
//! before the key existed stays readable until it is migrated.

use misa_engine::chat::{list_chats, read_chat, write_chat, Chat};
use misa_engine::mcp_server::read_note;

#[test]
fn chats_and_notes_are_sealed_on_disk_and_read_back() {
    assert!(misa_db::set_data_key([9u8; 32]));
    let data = tempfile::tempdir().unwrap();

    let chats = data.path().join("chats");
    std::fs::create_dir_all(&chats).unwrap();
    let chat: Chat = serde_json::from_value(serde_json::json!({
        "id": "0123abcd",
        "title": "What did I fix today",
        "created_ms": 1,
        "updated_ms": 2,
        "messages": [],
    }))
    .unwrap();
    write_chat(&chats, &chat).unwrap();
    let on_disk = std::fs::read(chats.join("0123abcd.json")).unwrap();
    assert!(misa_db::sealed::is_sealed(&on_disk), "the chat is sealed on disk");
    assert!(!on_disk.windows(14).any(|w| w == b"What did I fix"), "no plain title on disk");
    assert_eq!(read_chat(&chats, "0123abcd").unwrap(), Some(chat));
    assert_eq!(list_chats(&chats).unwrap().chats.len(), 1);

    let notes = data.path().join("notes");
    std::fs::create_dir_all(notes.join("daily")).unwrap();
    misa_db::sealed::write_data_file(&notes.join("daily/2026-12-21.md"), b"## Summary\nFixed the deploy.").unwrap();
    assert_eq!(read_note(&notes, "2026-12-21").unwrap(), "## Summary\nFixed the deploy.");

    std::fs::write(notes.join("daily/2026-12-20.md"), "Written before the key.").unwrap();
    assert_eq!(read_note(&notes, "2026-12-20").unwrap(), "Written before the key.");
}
