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

#[tokio::test]
async fn restored_context_files_validate_the_same_key_and_only_ordinary_chats_match_the_old_reader() {
    use misa_db::sealed;
    use misa_engine::{data_unlock, objectives, seal_old_files};
    use serde_json::json;

    let key = [9u8; 32];
    assert!(misa_db::set_data_key(key));
    let data = tempfile::tempdir().unwrap();
    let chats = data.path().join("chats");
    std::fs::create_dir(&chats).unwrap();
    let uuid = "f6a52363-f363-42be-9be7-fb30cda88ee5";
    let id = format!("goal-{uuid}");
    let goals = json!([{
        "id":uuid,"chat_id":id,"request_id":uuid::Uuid::new_v4().to_string(),"revision":1,"title":"private goal","status":"active",
        "criteria":"test","constraints":"","tasks":[],"updates":[]
    }]);
    let records = [
        ("objectives.json".to_string(), goals.to_string()),
        ("memory.txt".into(), "shared".into()),
        (format!("memory-{uuid}.txt"), "private".into()),
    ];
    for (name, text) in &records {
        sealed::write_data_file(&chats.join(name), text.as_bytes()).unwrap();
    }
    for (chat_id, scope) in [("0123abcd", "shared"), (id.as_str(), "goal")] {
        let chat: Chat = serde_json::from_value(json!({
            "id":chat_id,"title":"saved","created_ms":1,"updated_ms":2,
            "messages":[{"role":"assistant","id":"1","at_ms":1,"text":"answer"},
                        {"role":"assistant","id":"2","at_ms":2,"text":"later",
                         "recalled":{"scope":scope,"memory":"historical","goals":"yesterday"}}]
        })).unwrap();
        write_chat(&chats, &chat).unwrap();
    }

    let restored = tempfile::tempdir().unwrap();
    let copy = restored.path().join("chats");
    std::fs::create_dir(&copy).unwrap();
    let mut legacy = Vec::new();
    for entry in std::fs::read_dir(&chats).unwrap() {
        let file = entry.unwrap();
        let name = file.file_name().into_string().unwrap();
        assert!(sealed::is_sealed(&std::fs::read(file.path()).unwrap()));
        std::fs::copy(file.path(), copy.join(&name)).unwrap();
        let single = tempfile::tempdir().unwrap();
        let folder = single.path().join("chats");
        std::fs::create_dir(&folder).unwrap();
        std::fs::copy(file.path(), folder.join(&name)).unwrap();
        assert!(data_unlock::encrypted_data_exists(single.path()));
        assert!(data_unlock::key_opens_data(single.path(), &key).await);
        assert!(!data_unlock::key_opens_data(single.path(), &[1u8; 32]).await);
        // v0.7.10 filters filenames before attempting to parse a chat.
        if let Some(old_id) = name.strip_suffix(".json") {
            if !old_id.is_empty() && old_id.len() <= 64 && old_id.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
                legacy.push(old_id.to_string());
            }
        }
    }
    assert_eq!(legacy, ["0123abcd"]);
    // Decode the new ordinary file as v0.7.10 did, before Message had recalled.
    #[derive(serde::Deserialize, serde::Serialize)]
    struct LegacyMessage {
        id: String,
        role: misa_engine::chat::Role,
        text: String,
        at_ms: i64,
        #[serde(default)]
        answers: Option<String>,
        #[serde(default)]
        tools: Vec<misa_engine::chat::ToolUse>,
        #[serde(default)]
        error: Option<String>,
    }
    #[derive(serde::Deserialize, serde::Serialize)]
    struct LegacyChat {
        id: String,
        title: String,
        created_ms: i64,
        updated_ms: i64,
        messages: Vec<LegacyMessage>,
        #[serde(default)]
        pending: Option<misa_engine::chat::Pending>,
    }
    let ordinary = sealed::read_data_text(&copy.join(format!("{}.json", legacy[0]))).unwrap();
    let old: LegacyChat = serde_json::from_str(&ordinary).unwrap();
    assert_eq!(old.messages[0].text, "answer");
    assert_eq!(old.messages[1].text, "later");
    assert!(serde_json::to_value(old).unwrap()["messages"][1].get("recalled").is_none());
    let list = list_chats(&copy).unwrap();
    assert_eq!((list.chats.len(), list.unreadable), (2, 0));
    for chat_id in [legacy[0].as_str(), &id] {
        let chat = read_chat(&copy, chat_id).unwrap().unwrap();
        assert!(chat.messages[0].recalled.is_none());
        assert_eq!(chat.messages[1].recalled.as_ref().unwrap().memory, "historical");
    }
    assert_eq!(objectives::for_chat(restored.path(), &id).unwrap().unwrap().title, "private goal");
    for (name, text) in &records {
        assert_eq!(sealed::read_data_text(&copy.join(name)).unwrap(), *text);
    }
    assert_eq!(seal_old_files::unseal_all_files(restored.path()).changed, 5);
    assert_eq!(seal_old_files::seal_old_files(restored.path(), std::time::Duration::ZERO).changed, 5);
}
