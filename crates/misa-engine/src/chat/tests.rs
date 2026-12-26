use super::*;
use misa_plugin::ToolSpec;
use std::os::unix::fs::PermissionsExt;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::watch;

fn chat_with_pending(id: &str, message_id: &str, runner: &str) -> Chat {
    Chat {
        id: id.to_string(),
        title: "Where was the invoice".to_string(),
        created_ms: 1,
        updated_ms: 1,
        messages: vec![Message {
            id: message_id.to_string(),
            role: Role::User,
            text: "Where was the invoice?".to_string(),
            at_ms: 1,
            answers: None,
            recalled: None,
            tools: Vec::new(),
            error: None,
        }],
        pending: Some(Pending {
            message_id: message_id.to_string(),
            job_id: None,
            runner: runner.to_string(),
            since_ms: now_ms(),
            tools: Vec::new(),
        }),
    }
}

fn save(data_dir: &Path, chat: &Chat) {
    with_chats(data_dir, |dir| write_chat(dir, chat)).unwrap();
}

fn load(data_dir: &Path, id: &str) -> Option<Chat> {
    with_chats(data_dir, |dir| read_chat(dir, id)).unwrap()
}

fn turn(chat_id: &str, message_id: &str, runner: &str) -> TurnPayload {
    TurnPayload { chat_id: chat_id.to_string(), message_id: message_id.to_string(), runner: runner.to_string() }
}

const CHAT_ID: &str = "0f6c3a52-8d41-4c3e-9a77-2b1d6e5f9c01";
const QUESTION_ID: &str = "7a1e9b3c-55d2-4f60-8e14-c93a0b2d7e48";

#[test]
fn chats_are_saved_owner_only_in_an_owner_only_folder() {
    let data = tempfile::tempdir().unwrap();
    save(data.path(), &chat_with_pending(CHAT_ID, QUESTION_ID, "claude"));
    let dir = data.path().join(CHATS_DIR);
    let folder = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
    let file = std::fs::metadata(dir.join(file_name(CHAT_ID))).unwrap().permissions().mode() & 0o777;
    assert_eq!((folder, file), (0o700, 0o600));
}

#[test]
fn an_id_that_is_not_uuid_shaped_never_names_a_file() {
    let data = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(data.path().join(CHATS_DIR)).unwrap();
    std::fs::write(data.path().join("secret.json"), "{}").unwrap();
    for id in ["../secret", "", "a/b", "chat.json"] {
        assert!(load(data.path(), id).is_none(), "{id:?}");
    }
}

#[tokio::test]
async fn a_turn_that_runs_twice_is_answered_once() {
    let data = tempfile::tempdir().unwrap();
    save(data.path(), &chat_with_pending(CHAT_ID, QUESTION_ID, "claude"));
    let turn = turn(CHAT_ID, QUESTION_ID, "claude");
    for text in ["first run", "second run"] {
        finish(data.path(), &turn, Ok(Answer { recalled: memory::recall(data.path(), CHAT_ID).unwrap(), text: text.to_string(), tools: Vec::new() })).await.unwrap();
    }
    let chat = load(data.path(), CHAT_ID).unwrap();
    let answers: Vec<&str> = chat.messages.iter().filter(|m| m.role == Role::Assistant).map(|m| m.text.as_str()).collect();
    assert_eq!(answers, ["first run"]);
    assert!(chat.pending.is_none());
    assert!(current_turn(data.path(), &turn).await.unwrap().is_none());
}

#[tokio::test]
async fn a_finished_turn_for_a_deleted_chat_writes_nothing() {
    let data = tempfile::tempdir().unwrap();
    let turn = turn(CHAT_ID, QUESTION_ID, "claude");
    finish(data.path(), &turn, Ok(Answer { recalled: memory::recall(data.path(), CHAT_ID).unwrap(), text: "late".to_string(), tools: Vec::new() })).await.unwrap();
    assert!(load(data.path(), CHAT_ID).is_none());
}

fn stub_env(data_dir: &Path, programs: RunnerPrograms, tools: Vec<Tool>) -> TurnEnv {
    let tools = Arc::new(tools);
    TurnEnv {
        data_dir: data_dir.to_path_buf(),
        programs,
        api_port: 0,
        tools: Arc::new(move || tools.as_ref().clone()),
        misa_program: PathBuf::from("/nonexistent/misa"),
    }
}

fn context(attempt: u32) -> (JobContext, watch::Sender<bool>) {
    let (tx, rx) = watch::channel(false);
    (JobContext { id: 1, attempt, stop: rx }, tx)
}

fn use_chat_runner(data_dir: &Path, runner: &str, model: Option<&str>) {
    let model = model.map(|m| format!("model = \"{m}\"\n")).unwrap_or_default();
    std::fs::write(data_dir.join(misa_config::MODELS_FILE_NAME), format!("[chat]\nrunner = \"{runner}\"\n{model}")).unwrap();
}

#[tokio::test]
async fn a_turn_queued_for_another_runner_is_refused_and_says_so() {
    let data = tempfile::tempdir().unwrap();
    use_chat_runner(data.path(), "codex", None);
    save(data.path(), &chat_with_pending(CHAT_ID, QUESTION_ID, "claude"));
    let payload = json!({ "chat_id": CHAT_ID, "message_id": QUESTION_ID, "runner": "claude" });
    let (ctx, _stop) = context(1);
    let result = run_turn(stub_env(data.path(), RunnerPrograms::default(), Vec::new()), ctx, payload).await;
    let error = result.expect_err("a turn for another runner must not run");
    assert!(error.permanent);
    let chat = load(data.path(), CHAT_ID).unwrap();
    assert!(chat.pending.is_none());
    let question = &chat.messages[0];
    assert!(question.error.as_deref().unwrap().contains("runner changed to codex"), "{:?}", question.error);
}

fn search_tool(calls: Arc<std::sync::Mutex<Vec<Value>>>) -> Tool {
    Tool {
        plugin: "search".to_string(),
        spec: ToolSpec {
            name: "search".to_string(),
            description: "Search what was on screen".to_string(),
            input_schema: json!({ "type": "object" }),
            annotations: Value::Null,
        },
        handler: Arc::new(move |input: Value| {
            calls.lock().unwrap().push(input);
            Box::pin(async { Ok(json!({ "results": ["invoice.pdf in Mail at 10:02"] })) })
        }),
    }
}

/// Answers each `/api/chat` request in turn with the next body, and keeps
/// the requests it got.
async fn fake_ollama(replies: Vec<Value>) -> (u16, tokio::task::JoinHandle<Vec<Value>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = tokio::spawn(async move {
        let mut requests = Vec::new();
        for reply in replies {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut raw = Vec::new();
            let mut buf = [0u8; 8192];
            let body = loop {
                let n = socket.read(&mut buf).await.unwrap();
                raw.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&raw).into_owned();
                if let Some((head, body)) = text.split_once("\r\n\r\n") {
                    let length = head
                        .lines()
                        .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap()))
                        .unwrap_or(0);
                    if body.len() >= length {
                        break body.to_string();
                    }
                }
                assert!(n > 0, "the request ended early");
            };
            requests.push(serde_json::from_str::<Value>(&body).unwrap());
            let reply = reply.to_string();
            let answer = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}",
                reply.len()
            );
            socket.write_all(answer.as_bytes()).await.unwrap();
        }
        requests
    });
    (port, handle)
}

#[tokio::test]
async fn ollama_calls_a_misa_tool_then_answers_with_its_result() {
    let data = tempfile::tempdir().unwrap();
    use_chat_runner(data.path(), "ollama", Some("gemma4:12b"));
    save(data.path(), &chat_with_pending(CHAT_ID, QUESTION_ID, "ollama"));
    let memory = data.path().join(CHATS_DIR).join("memory.txt");
    std::fs::write(&memory, "shared context").unwrap();
    crate::goals::save(data.path(), "shared goal").unwrap();
    let (port, server) = fake_ollama(vec![
        json!({ "message": { "role": "assistant", "content": "",
            "tool_calls": [{ "function": { "name": "search", "arguments": { "query": "invoice" } } }] },
            "done_reason": "stop" }),
        json!({ "message": { "role": "assistant", "content": "It was in Mail at 10:02." }, "done_reason": "stop" }),
    ])
    .await;
    let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
    let programs = RunnerPrograms { ollama_port: port, ..RunnerPrograms::default() };
    let env = stub_env(data.path(), programs, vec![search_tool(calls.clone())]);
    let payload = json!({ "chat_id": CHAT_ID, "message_id": QUESTION_ID, "runner": "ollama" });
    let (ctx, _stop) = context(1);
    run_turn(env, ctx, payload).await.unwrap();

    assert_eq!(*calls.lock().unwrap(), vec![json!({ "query": "invoice" })]);
    let requests = server.await.unwrap();
    let system = requests[0]["messages"][0]["content"].as_str().unwrap();
    std::fs::write(&memory, "edited").unwrap();
    let saved = load(data.path(), CHAT_ID).unwrap();
    let snapshot = saved.messages.last().unwrap().recalled.as_ref().unwrap();
    assert_eq!(snapshot.scope, "shared");
    assert_eq!(snapshot.memory, "shared context");
    assert_eq!(snapshot.goals, "shared goal");
    assert!(system.contains(&snapshot.memory) && system.contains(&snapshot.goals));
    assert_eq!(memory::recall(data.path(), CHAT_ID).unwrap().memory, "edited");
    assert_eq!(requests[0]["model"], "gemma4:12b");
    assert_eq!(requests[0]["tools"][0]["function"]["name"], "search");
    let second = requests[1]["messages"].as_array().unwrap();
    let tool_reply = second.iter().find(|m| m["role"] == "tool").expect("the tool result goes back to the model");
    assert_eq!(tool_reply["tool_name"], "search");
    assert!(tool_reply["content"].as_str().unwrap().contains("invoice.pdf"));

    let chat = load(data.path(), CHAT_ID).unwrap();
    let answer = chat.messages.last().unwrap();
    assert_eq!((answer.role.clone(), answer.text.as_str()), (Role::Assistant, "It was in Mail at 10:02."));
    assert_eq!(answer.answers.as_deref(), Some(QUESTION_ID));
    assert_eq!(answer.tools.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["search"]);
}

#[tokio::test]
async fn the_last_round_offers_no_tools_so_the_model_must_answer() {
    let data = tempfile::tempdir().unwrap();
    use_chat_runner(data.path(), "ollama", Some("gemma4:12b"));
    save(data.path(), &chat_with_pending(CHAT_ID, QUESTION_ID, "ollama"));
    let call = json!({ "message": { "role": "assistant", "content": "",
        "tool_calls": [{ "function": { "name": "search", "arguments": {} } }] }, "done_reason": "stop" });
    let mut replies = vec![call; MAX_TOOL_ROUNDS];
    replies.push(json!({ "message": { "role": "assistant", "content": "Nothing found." }, "done_reason": "stop" }));
    let (port, server) = fake_ollama(replies).await;
    let programs = RunnerPrograms { ollama_port: port, ..RunnerPrograms::default() };
    let env = stub_env(data.path(), programs, vec![search_tool(Default::default())]);
    let payload = json!({ "chat_id": CHAT_ID, "message_id": QUESTION_ID, "runner": "ollama" });
    let (ctx, _stop) = context(1);
    run_turn(env, ctx, payload).await.unwrap();
    let requests = server.await.unwrap();
    assert_eq!(requests.len(), MAX_TOOL_ROUNDS + 1);
    assert!(requests[MAX_TOOL_ROUNDS - 1]["tools"].as_array().is_some_and(|t| !t.is_empty()));
    assert!(requests[MAX_TOOL_ROUNDS]["tools"].as_array().is_none_or(|t| t.is_empty()));
    assert_eq!(load(data.path(), CHAT_ID).unwrap().messages.last().unwrap().text, "Nothing found.");
}

#[tokio::test]
async fn a_failed_turn_keeps_its_reason_in_the_chat_and_only_a_fixed_text_in_the_job() {
    let data = tempfile::tempdir().unwrap();
    use_chat_runner(data.path(), "ollama", Some("gemma4:12b"));
    save(data.path(), &chat_with_pending(CHAT_ID, QUESTION_ID, "ollama"));
    let (port, _server) =
        fake_ollama(vec![json!({ "message": { "role": "assistant", "content": "" }, "done_reason": "stop" })]).await;
    let programs = RunnerPrograms { ollama_port: port, ..RunnerPrograms::default() };
    let env = stub_env(data.path(), programs, Vec::new());
    let payload = json!({ "chat_id": CHAT_ID, "message_id": QUESTION_ID, "runner": "ollama" });
    let (ctx, _stop) = context(1);
    let error = run_turn(env, ctx, payload).await.expect_err("an empty answer is a failure");
    assert!(error.permanent);
    assert_eq!(error.message, RUNNER_FAILED);
    let chat = load(data.path(), CHAT_ID).unwrap();
    assert!(chat.messages[0].error.as_deref().unwrap().contains("empty answer"), "{:?}", chat.messages[0].error);
}

/// Runs a first-attempt Codex turn with `codex` as the program.
async fn first_codex_turn(data: &Path, codex: PathBuf) -> JobError {
    use_chat_runner(data, "codex", None);
    save(data, &chat_with_pending(CHAT_ID, QUESTION_ID, "codex"));
    let programs = RunnerPrograms { codex, ..RunnerPrograms::default() };
    let payload = json!({ "chat_id": CHAT_ID, "message_id": QUESTION_ID, "runner": "codex" });
    let (ctx, _stop) = context(1);
    run_turn(stub_env(data, programs, Vec::new()), ctx, payload).await.expect_err("the runner must fail")
}

#[tokio::test]
async fn a_missing_agent_program_fails_the_turn_at_once_and_names_the_settings_page() {
    let data = tempfile::tempdir().unwrap();
    let error = first_codex_turn(data.path(), PathBuf::from("/nonexistent/misa-test-codex")).await;
    assert!(error.permanent, "a missing program was asked to run again");
    let chat = load(data.path(), CHAT_ID).unwrap();
    assert!(chat.pending.is_none());
    assert!(chat.messages[0].error.as_deref().unwrap().contains("Settings, AI models"), "{:?}", chat.messages[0].error);
}

#[tokio::test]
async fn an_agent_program_that_exits_with_an_error_gets_one_more_run() {
    let data = tempfile::tempdir().unwrap();
    let bin = tempfile::tempdir().unwrap();
    let failing = bin.path().join("failing-codex");
    std::fs::write(&failing, "#!/bin/sh\ncat > /dev/null\nexit 3\n").unwrap();
    std::fs::set_permissions(&failing, std::fs::Permissions::from_mode(0o755)).unwrap();
    let error = first_codex_turn(data.path(), failing).await;
    assert!(!error.permanent, "a passing fault was not tried again");
    assert!(load(data.path(), CHAT_ID).unwrap().pending.is_some());
}

#[test]
fn the_model_sees_the_latest_messages_without_unanswered_questions() {
    let mut chat = chat_with_pending(CHAT_ID, QUESTION_ID, "claude");
    let earlier = Message {
        id: "1".to_string(),
        role: Role::User,
        text: "failed question".to_string(),
        at_ms: 0,
        answers: None,
        recalled: None,
        tools: Vec::new(),
        error: Some(STOPPED.to_string()),
    };
    for i in 0..CONTEXT_MESSAGES {
        chat.messages.insert(0, Message { id: format!("old{i}"), error: None, text: format!("old {i}"), ..earlier.clone() });
    }
    // Just before the question being answered, so only the filter can keep it out.
    let question_at = chat.messages.len() - 1;
    chat.messages.insert(question_at, earlier);
    let seen = history(&chat, QUESTION_ID);
    assert_eq!(seen.len(), CONTEXT_MESSAGES);
    assert!(seen.iter().all(|(_, text)| text != "failed question"));
    assert_eq!(seen.last().unwrap().1, "Where was the invoice?");
}

async fn memory_queue() -> Queue {
    let db = misa_db::DatabaseManager::new("sqlite::memory:", Default::default()).await.unwrap();
    Queue::new(Arc::new(db))
}

#[tokio::test]
async fn opening_a_chat_whose_job_ended_without_an_answer_clears_the_wait() {
    let data = tempfile::tempdir().unwrap();
    let mut chat = chat_with_pending(CHAT_ID, QUESTION_ID, "claude");
    chat.pending.as_mut().unwrap().job_id = Some(424_242);
    save(data.path(), &chat);
    let settled = load_settled(data.path(), &memory_queue().await, CHAT_ID.to_string()).await.unwrap().unwrap();
    assert!(settled.pending.is_none());
    assert_eq!(settled.messages[0].error.as_deref(), Some(NOT_FINISHED));
}

#[tokio::test]
async fn opening_a_chat_whose_job_is_queued_keeps_the_wait() {
    let data = tempfile::tempdir().unwrap();
    let queue = memory_queue().await;
    let job = misa_jobs::queue::NewJob {
        kind: CHAT_TURN_KIND.to_string(),
        payload: json!({}),
        max_attempts: 2,
        dedupe_key: None,
        run_after_ms: 0,
    };
    let id = queue.enqueue(&job, now_ms()).await.unwrap().id();
    let mut chat = chat_with_pending(CHAT_ID, QUESTION_ID, "claude");
    chat.pending.as_mut().unwrap().job_id = Some(id);
    save(data.path(), &chat);
    let settled = load_settled(data.path(), &queue, CHAT_ID.to_string()).await.unwrap().unwrap();
    assert!(settled.pending.is_some());
}

#[test]
fn goals_reach_the_chat_prompt_only_when_set() {
    let plain = system_prompt(&[], &[], " \n ");
    assert!(!plain.contains("goals"), "{plain}");
    let with = system_prompt(&[], &[], "Ship billing by Friday\n");
    assert!(with.ends_with("keep them in mind when it helps:\nShip billing by Friday"), "{with}");
}

#[test]
fn app_instructions_reach_the_chat_prompt() {
    let plain = system_prompt(&["search".to_string()], &[], "");
    assert!(!plain.contains("When records come from"));
    let with = system_prompt(&["search".to_string()], &[("Slack".to_string(), "Work chat; names are coworkers".to_string())], "");
    assert!(with.contains("When records come from Slack: Work chat; names are coworkers"), "{with}");
}

#[tokio::test]
async fn command_runner_saves_only_the_linked_context_and_never_reconstructs_it_on_reopen() {
    let data = tempfile::tempdir().unwrap();
    let dir = data.path();
    use_chat_runner(dir, "claude", None);
    let id = format!("goal-{CHAT_ID}");
    let chats = dir.join(CHATS_DIR);
    save(dir, &chat_with_pending(&id, QUESTION_ID, "claude"));
    let mut goals = json!([{
        "id":CHAT_ID,"chat_id":id,"request_id":uuid::Uuid::new_v4().to_string(),"revision":1,"title":"Friday","constraints":"local",
        "criteria":"ready","status":"active","tasks":[],"updates":[]
    }]);
    std::fs::write(chats.join("objectives.json"), goals.to_string()).unwrap();
    crate::goals::save(dir, "outside goals").unwrap();
    std::fs::write(chats.join("memory.txt"), "outside memory").unwrap();
    let path = chats.join(format!("memory-{CHAT_ID}.txt"));
    std::fs::write(&path, "private context").unwrap();
    let claude = dir.join("fake-claude");
    let prompt = dir.join("prompt");
    std::fs::write(&claude, format!("#!/bin/sh\ncat > '{}'\nprintf 'answer'\n", prompt.display())).unwrap();
    std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
    let env = stub_env(dir, RunnerPrograms { claude, ..RunnerPrograms::default() }, Vec::new());
    let payload = json!({"chat_id":id,"message_id":QUESTION_ID,"runner":"claude"});
    let (ctx, _stop) = context(1);
    run_turn(env.clone(), ctx, payload.clone()).await.unwrap();
    let sent = std::fs::read_to_string(&prompt).unwrap();
    assert!(!sent.contains("outside"));
    std::fs::write(&path, "changed").unwrap();
    goals[0]["title"] = json!("Monday");
    goals[0]["status"] = json!("paused");
    std::fs::write(chats.join("objectives.json"), goals.to_string()).unwrap();
    let chat = load(dir, &id).unwrap();
    let recalled = chat.messages.last().unwrap().recalled.as_ref().unwrap();
    assert_eq!(recalled.scope, "goal");
    assert_eq!(recalled.memory, "private context");
    assert!(recalled.goals.contains("Friday"));
    assert!(sent.contains(&recalled.goals) && sent.contains(&recalled.memory));
    for collection in [goals, json!([])] {
        std::fs::write(chats.join("objectives.json"), collection.to_string()).unwrap();
        save(dir, &chat_with_pending(&id, QUESTION_ID, "claude"));
        std::fs::write(&prompt, "not dispatched").unwrap();
        let (ctx, _stop) = context(1);
        assert!(run_turn(env.clone(), ctx, payload.clone()).await.unwrap_err().permanent);
        assert_eq!(std::fs::read_to_string(&prompt).unwrap(), "not dispatched");
    }
}

#[test]
fn reserved_chat_ids_require_canonical_uuid_and_exact_stored_identity() {
    let data = tempfile::tempdir().unwrap();
    let id = format!("goal-{CHAT_ID}");
    assert!(valid_id(&id));
    for invalid in ["goal-abc", "goal-../", &format!("goal-{}", CHAT_ID.to_uppercase()), "objectives"] {
        assert!(!valid_id(invalid));
    }
    save(data.path(), &chat_with_pending(CHAT_ID, QUESTION_ID, "claude"));
    let dir = data.path().join(CHATS_DIR);
    std::fs::copy(dir.join(file_name(CHAT_ID)), dir.join(file_name(&id))).unwrap();
    assert!(read_chat(&dir, &id).is_err());
    ensure_chat(data.path(), &id, "test").unwrap();
    assert!(read_chat(&dir, &id).is_err());
    let broken = format!("goal-{QUESTION_ID}");
    let path = dir.join(file_name(&broken));
    std::os::unix::fs::symlink("missing", &path).unwrap();
    ensure_chat(data.path(), &broken, "test").unwrap();
    assert!(path.is_symlink());
}
