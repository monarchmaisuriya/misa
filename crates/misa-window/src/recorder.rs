//! Asks the running Misa whether it is recording, through the control token
//! that only the window and the menu hold.

use anyhow::Result;
use serde::Deserialize;
use std::path::Path;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct RecorderState {
    pub paused: bool,
    /// The menu's status line, when the menu bar is running.
    pub status: Option<String>,
    pub login_item: Option<String>,
    pub last_note_failure: Option<String>,
    /// The running config; `None` until Misa has loaded it.
    pub settings: Option<SettingsState>,
    /// Whether Ask can answer now; `None` from a Misa without a recorder.
    pub ask: Option<AskState>,
    /// The same for chat, which can have its own runner.
    #[serde(default)]
    pub chat: Option<AskState>,
    /// Plugins turned off; the sections they provide are hidden.
    #[serde(default)]
    pub plugins_off: Vec<String>,
}

/// Whether Ask can answer, and the runner it sends text to. Misa decides
/// this with the same check Ask itself makes.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct AskState {
    pub runner: String,
    /// Misa's reason Ask would refuse now.
    pub blocked: Option<String>,
}

/// `Ok(None)` when Misa is not running.
pub async fn state(data_dir: &Path) -> Result<Option<RecorderState>> {
    read_state(data_dir).await
}

/// The running config, with the names and values `/control/settings` takes.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SettingsState {
    pub capture_mode: String,
    /// Days, or "forever".
    pub keep_media_days: serde_json::Value,
    pub keep_text_days: serde_json::Value,
    pub transcript_language: String,
    /// A built-in icon name, or the full path of an image.
    pub menu_bar_icon_active: String,
    pub menu_bar_icon_inactive: String,
    pub start_at_login: bool,
    pub notes_runner: String,
    pub spoken_languages: Vec<String>,
    /// The built-in password managers plus the user's own list.
    pub excluded_apps: Vec<String>,
    /// The part of `excluded_apps` that cannot be removed.
    pub built_in_excluded_apps: Vec<String>,
    pub continuous_interval_seconds: u32,
    pub search_by_meaning: bool,
    pub api_port: u16,
    /// The tools each agent may not use; an agent missing here may use all.
    #[serde(default)]
    pub agent_tools: std::collections::BTreeMap<String, Vec<String>>,
    /// The user's rule for each app named in `[apps]`.
    #[serde(default)]
    pub apps: std::collections::BTreeMap<String, AppRuleState>,
    /// Whether a summary note is written when a call ends.
    #[serde(default = "on")]
    pub call_summary: bool,
    #[serde(default)]
    pub notifications: NotificationsState,
    #[serde(default)]
    pub voice: VoiceState,
    #[serde(default)]
    pub shortcuts: ShortcutsState,
    #[serde(default = "on")]
    pub memory_notes: bool,
}

/// `[shortcuts]`, the way `shortcuts` takes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, serde::Serialize)]
pub struct ShortcutsState {
    pub selection_popup: bool,
    pub snippet_picker: bool,
}

impl Default for ShortcutsState {
    fn default() -> Self {
        let defaults = misa_config::Shortcuts::default();
        ShortcutsState { selection_popup: defaults.selection_popup, snippet_picker: defaults.snippet_picker }
    }
}

/// `[voice]`, with the shortcut's config name, the way `voice` takes it.
#[derive(Debug, Clone, PartialEq, Deserialize, serde::Serialize)]
pub struct VoiceState {
    pub shortcut: String,
    pub spoken_replies: bool,
}

impl Default for VoiceState {
    fn default() -> Self {
        let defaults = misa_config::Voice::default();
        VoiceState { shortcut: defaults.shortcut.name().into(), spoken_replies: defaults.spoken_replies }
    }
}

fn on() -> bool {
    true
}

/// `[notifications]`, with times as "HH:MM", the way `notifications` takes them.
#[derive(Debug, Clone, PartialEq, Deserialize, serde::Serialize)]
pub struct NotificationsState {
    pub enabled: bool,
    pub quiet_start: String,
    pub quiet_end: String,
}

impl Default for NotificationsState {
    fn default() -> Self {
        let defaults = misa_config::Notifications::default();
        NotificationsState {
            enabled: defaults.enabled,
            quiet_start: misa_config::format_time_of_day(defaults.quiet_start),
            quiet_end: misa_config::format_time_of_day(defaults.quiet_end),
        }
    }
}

/// One app's rule, with the names `app_rule` takes.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct AppRuleState {
    pub record: bool,
    pub pictures: bool,
    pub call_audio: bool,
    pub instructions: String,
}

/// `Ok(None)` when Misa is not running, or has not loaded its config yet.
pub async fn settings(data_dir: &Path) -> Result<Option<SettingsState>> {
    #[derive(Deserialize)]
    struct WithSettings {
        settings: Option<SettingsState>,
    }
    Ok(read_state::<WithSettings>(data_dir).await?.and_then(|state| state.settings))
}

/// Changes one setting, as the menu does. `kind` and `value` are the names
/// and values `/control/settings` takes.
pub async fn set_setting(data_dir: &Path, kind: &str, value: serde_json::Value) -> Result<()> {
    change(data_dir, "settings", serde_json::json!({ "kind": kind, "value": value })).await
}

/// One agent read from Misa's read log.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct AgentRead {
    /// RFC 3339, UTC.
    pub at: String,
    pub caller: String,
    pub tool: String,
    pub allowed: bool,
    pub query: String,
}

/// The newest agent reads of the last `days` days, newest first. `Ok(None)`
/// when Misa is not running.
pub async fn agent_reads(data_dir: &Path, days: u32) -> Result<Option<Vec<AgentRead>>> {
    #[derive(Deserialize)]
    struct Reads {
        reads: Vec<AgentRead>,
    }
    Ok(read::<Reads>(data_dir, &format!("agent-reads?days={days}")).await?.map(|reads| reads.reads))
}

/// Lets `agent` use `tool`, or stops it.
pub async fn allow_agent_tool(data_dir: &Path, agent: &str, tool: &str, allowed: bool) -> Result<()> {
    set_setting(data_dir, "agent_tool_allowed", serde_json::json!({ "agent": agent, "tool": tool, "allowed": allowed })).await
}

/// The menu's "Choose image..." for one state ("active" or "inactive").
pub async fn use_icon_image(data_dir: &Path, state: &str, source_path: &Path) -> Result<()> {
    change(data_dir, "menu-icon-image", serde_json::json!({ "state": state, "source_path": source_path })).await
}

/// The menu's Quit Misa.
pub async fn quit(data_dir: &Path) -> Result<()> {
    change(data_dir, "quit", serde_json::json!({})).await
}

/// Which runner and model one agent job uses, as `/control/models` says.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct JobModels {
    /// "notes", "ask" or "chat".
    pub job: String,
    /// What the job uses now.
    pub runner: String,
    pub model: Option<String>,
    /// What models.toml holds for the job.
    pub chosen_runner: Option<String>,
    pub chosen_model: Option<String>,
    /// The daily note's job.md names its runner, which wins over the choice.
    pub runner_from_job_file: bool,
}

/// Everything the Models section shows.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ModelsState {
    pub jobs: Vec<JobModels>,
    pub runners: Vec<String>,
    /// The speech engine from Misa's next start, and the choices.
    pub speech_engine: String,
    pub speech_engines: Vec<String>,
    pub meaning_model: String,
    /// Speech engines whose model file is already on this Mac. Empty from
    /// an older Misa, which did not send it.
    #[serde(default)]
    pub speech_on_mac: Vec<String>,
    /// The engine Misa suggests for this Mac's memory.
    #[serde(default)]
    pub suggested_speech: Option<String>,
    /// The models Ollama has pulled; empty when Ollama does not answer.
    #[serde(default)]
    pub ollama_models: Vec<String>,
}

/// How long each recording step takes on average, from `/control/timings`.
/// A step that has not run yet is `None`; an older Misa sends none of it.
#[derive(Debug, Clone, PartialEq, Deserialize, Default)]
pub struct Timings {
    #[serde(default)]
    pub text_reading_ms: Option<f64>,
    #[serde(default)]
    pub database_write_ms: Option<f64>,
    #[serde(default)]
    pub first_picture_ms: Option<f64>,
    #[serde(default)]
    pub speech_to_text_ms: Option<f64>,
    #[serde(default)]
    pub segments_waiting: u64,
}

/// `Ok(None)` when Misa is not running.
pub async fn timings(data_dir: &Path) -> Result<Option<Timings>> {
    read(data_dir, "timings").await
}

/// `Ok(None)` when Misa is not running.
pub async fn models(data_dir: &Path) -> Result<Option<ModelsState>> {
    read(data_dir, "models").await
}

async fn read_state<T: serde::de::DeserializeOwned>(data_dir: &Path) -> Result<Option<T>> {
    read(data_dir, "state").await
}

/// Reads `/control/<route>`. `Ok(None)` when Misa is not running.
async fn read<T: serde::de::DeserializeOwned>(data_dir: &Path, route: &str) -> Result<Option<T>> {
    let port = crate::local_api::port(data_dir)?;
    let Some(token) = crate::local_api::token(data_dir, "control-token")? else { return Ok(None) };
    let sent = crate::local_api::client(Duration::from_secs(5))?
        .get(format!("http://127.0.0.1:{port}/control/{route}"))
        .bearer_auth(token)
        .send()
        .await;
    let response = match sent {
        Err(error) if error.is_connect() => return Ok(None),
        sent => sent?.error_for_status()?,
    };
    Ok(Some(response.json().await?))
}

/// Starts (`on`) or stops recording, as the menu's Start/Stop does.
pub async fn set_recording(data_dir: &Path, on: bool) -> Result<()> {
    change(data_dir, "recording", serde_json::json!({ "on": on })).await
}

/// Asks the running Misa to start this window again with the data key
/// handed to it, so this window never reads the keychain. `replacing` is
/// this window's process id: it quits once Misa has taken the request.
pub async fn reopen_with_key(data_dir: &Path, section: Option<&str>, replacing: u32) -> Result<()> {
    change(data_dir, "window", serde_json::json!({ "section": section, "replacing": replacing })).await
}

/// One saved snippet: a name to pick it by and the text it pastes.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, serde::Serialize)]
pub struct Snippet {
    pub name: String,
    pub text: String,
}

/// The text selected when the selected-text shortcut was pressed. Misa hands
/// it out once. `Ok(None)` when Misa is not running or holds none.
pub async fn take_selection(data_dir: &Path) -> Result<Option<String>> {
    #[derive(Deserialize)]
    struct Held {
        text: Option<String>,
    }
    Ok(read::<Held>(data_dir, "selection").await?.and_then(|held| held.text))
}

/// The saved snippets; `Ok(None)` when Misa is not running.
pub async fn snippets(data_dir: &Path) -> Result<Option<Vec<Snippet>>> {
    #[derive(Deserialize)]
    struct List {
        snippets: Vec<Snippet>,
    }
    Ok(read::<List>(data_dir, "snippets").await?.map(|list| list.snippets))
}

/// Replaces every saved snippet. Misa checks the list and keeps the old one
/// when it refuses.
pub async fn set_snippets(data_dir: &Path, snippets: &[Snippet]) -> Result<()> {
    request(data_dir, reqwest::Method::PUT, "snippets", Some(serde_json::json!({ "snippets": snippets }))).await.map(|_| ())
}

/// The user's goals as saved, or `None` when Misa is not running.
pub async fn goals(data_dir: &Path) -> Result<Option<String>> {
    #[derive(Deserialize)]
    struct Goals {
        text: String,
    }
    Ok(read::<Goals>(data_dir, "goals").await?.map(|goals| goals.text))
}

/// Replaces the goals. Misa refuses goals over its length limit and keeps
/// the old ones.
pub async fn set_goals(data_dir: &Path, text: &str) -> Result<()> {
    request(data_dir, reqwest::Method::PUT, "goals", Some(serde_json::json!({ "text": text }))).await.map(|_| ())
}

/// The daily note job as its job.md holds it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
pub struct DailyNote {
    pub enabled: bool,
    /// When it runs each day, as "HH:MM".
    pub time: String,
    pub instructions: String,
    /// Why job.md could not be read; the other fields are then the defaults.
    #[serde(default)]
    pub problem: Option<String>,
}

/// The daily note job, or `None` when Misa is not running.
pub async fn daily_note(data_dir: &Path) -> Result<Option<DailyNote>> {
    read::<DailyNote>(data_dir, "daily-note").await
}

/// Saves the daily note job's switch, time and instructions. Misa keeps every
/// other line of job.md, and refuses a bad time or empty instructions.
pub async fn set_daily_note(data_dir: &Path, enabled: bool, time: &str, instructions: &str) -> Result<()> {
    let body = serde_json::json!({ "enabled": enabled, "time": time, "instructions": instructions });
    request(data_dir, reqwest::Method::PUT, "daily-note", Some(body)).await.map(|_| ())
}

/// A skill draft Misa wrote from a stretch of recording.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SkillDraft {
    pub name: String,
    pub text: String,
}

/// The saved skill drafts, by name; `Ok(None)` when Misa is not running.
pub async fn skill_drafts(data_dir: &Path) -> Result<Option<Vec<SkillDraft>>> {
    #[derive(Deserialize)]
    struct List {
        drafts: Vec<SkillDraft>,
    }
    Ok(read::<List>(data_dir, "skill-drafts").await?.map(|list| list.drafts))
}

/// Asks Misa to draft the skill `name` from what was recorded between the
/// two times, with `runner`. Misa refuses when chat's runner is no longer
/// `runner`, so the person always agreed to the runner that gets the records.
pub async fn draft_skill(data_dir: &Path, name: &str, from_ms: i64, to_ms: i64, runner: &str) -> Result<()> {
    change(data_dir, "skill-draft", serde_json::json!({ "name": name, "from_ms": from_ms, "to_ms": to_ms, "runner": runner })).await
}

/// Asks Misa to paste the named snippet into the app in front, once this
/// popup has closed.
pub async fn paste_snippet(data_dir: &Path, name: &str) -> Result<()> {
    change(data_dir, "snippets/paste", serde_json::json!({ "name": name })).await
}

/// Sends one change to `/control/<route>`. Misa's own words come back as the
/// error when it refuses.
pub async fn change(data_dir: &Path, route: &str, body: serde_json::Value) -> Result<()> {
    request(data_dir, reqwest::Method::POST, route, Some(body)).await.map(|_| ())
}

/// Sends `method` to `/control/<route>` and returns the reply's body. Misa's
/// own words come back as the error when it refuses.
async fn request(data_dir: &Path, method: reqwest::Method, route: &str, body: Option<serde_json::Value>) -> Result<String> {
    let port = crate::local_api::port(data_dir)?;
    let Some(token) = crate::local_api::token(data_dir, "control-token")? else { anyhow::bail!(NOT_RUNNING) };
    let mut sending = crate::local_api::client(Duration::from_secs(30))?
        .request(method, format!("http://127.0.0.1:{port}/control/{route}"))
        .bearer_auth(token);
    if let Some(body) = body {
        sending = sending.json(&body);
    }
    let response = match sending.send().await {
        Err(error) if error.is_connect() => anyhow::bail!(NOT_RUNNING),
        sent => sent?,
    };
    let status = response.status();
    if status.is_success() {
        return Ok(response.text().await?);
    }
    #[derive(Deserialize)]
    struct Refused {
        error: String,
    }
    match response.json::<Refused>().await {
        Ok(refused) => anyhow::bail!(refused.error),
        Err(_) => anyhow::bail!("Misa answered {status}"),
    }
}

/// One saved chat, as `/control/chats/<id>` gives it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Chat {
    pub id: String,
    pub title: String,
    pub messages: Vec<ChatMessage>,
    pub pending: Option<ChatPending>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ChatMessage {
    pub id: String,
    /// "user" or "assistant".
    pub role: String,
    pub text: String,
    #[serde(default)]
    pub tools: Vec<ToolUse>,
    /// On a question: why it got no answer.
    pub error: Option<String>,
}

/// A tool the model called, with what it looked up.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ToolUse {
    pub name: String,
    pub summary: String,
}

/// The turn being answered now.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ChatPending {
    pub message_id: String,
    pub runner: String,
    #[serde(default)]
    pub tools: Vec<ToolUse>,
}

/// One line of the chat list, newest first.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ChatSummary {
    pub id: String,
    pub title: String,
    pub messages: usize,
    pub answering: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ChatList {
    pub chats: Vec<ChatSummary>,
    /// Chat files Misa could not read.
    pub unreadable: usize,
}

/// `Ok(None)` when Misa is not running.
pub async fn chats(data_dir: &Path) -> Result<Option<ChatList>> {
    read(data_dir, "chats").await
}

/// `Ok(None)` when Misa is not running.
pub async fn chat(data_dir: &Path, id: &str) -> Result<Option<Chat>> {
    read(data_dir, &format!("chats/{id}")).await
}

pub async fn new_chat(data_dir: &Path) -> Result<Chat> {
    Ok(serde_json::from_str(&request(data_dir, reqwest::Method::POST, "chats", None).await?)?)
}

/// Sends `text` to the chat, for the runner the window showed.
pub async fn send_message(data_dir: &Path, id: &str, text: &str, runner: &str) -> Result<()> {
    let body = serde_json::json!({ "text": text, "runner": runner });
    request(data_dir, reqwest::Method::POST, &format!("chats/{id}/messages"), Some(body)).await.map(|_| ())
}

/// Asks again for chat `id`'s last, unanswered message, with `runner`.
pub async fn retry_chat(data_dir: &Path, id: &str, runner: &str) -> Result<()> {
    let body = serde_json::json!({ "runner": runner });
    request(data_dir, reqwest::Method::POST, &format!("chats/{id}/retry"), Some(body)).await.map(|_| ())
}

pub async fn stop_chat(data_dir: &Path, id: &str) -> Result<()> {
    request(data_dir, reqwest::Method::POST, &format!("chats/{id}/stop"), None).await.map(|_| ())
}

/// Starts the shared dictation recorder for the chat mic.
pub async fn start_voice(data_dir: &Path) -> Result<()> {
    request(data_dir, reqwest::Method::POST, "voice/start", None).await.map(|_| ())
}

/// Stops it; `None` when nothing was said.
pub async fn stop_voice(data_dir: &Path) -> Result<Option<String>> {
    #[derive(Deserialize)]
    struct Heard {
        text: Option<String>,
    }
    let body = request(data_dir, reqwest::Method::POST, "voice/stop", None).await?;
    Ok(serde_json::from_str::<Heard>(&body)?.text)
}

pub async fn delete_chat(data_dir: &Path, id: &str) -> Result<()> {
    request(data_dir, reqwest::Method::DELETE, &format!("chats/{id}"), None).await.map(|_| ())
}

/// One plugin, as `/control/plugins` lists it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Plugin {
    pub id: String,
    pub name: String,
    pub version: String,
    /// "built_in" or "outside".
    pub kind: String,
    #[serde(default)]
    pub requires: Vec<String>,
    /// not_started, starting, active, running, stopped, failed or disabled.
    pub state: String,
    /// Why a failed plugin stopped.
    pub error: Option<String>,
    pub restarts_last_hour: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PluginList {
    pub plugins: Vec<Plugin>,
}

/// `Ok(None)` when Misa is not running.
pub async fn plugins(data_dir: &Path) -> Result<Option<PluginList>> {
    read(data_dir, "plugins").await
}

/// Turns a plugin on or off. `Ok(true)` when the change waits for Misa's
/// next start.
pub async fn switch_plugin(data_dir: &Path, id: &str, on: bool) -> Result<bool> {
    let action = if on { "enable" } else { "disable" };
    let reply = request(data_dir, reqwest::Method::POST, &format!("plugins/{id}/{action}"), None).await?;
    #[derive(Deserialize)]
    struct Switched {
        #[serde(default)]
        after_restart: bool,
    }
    Ok(serde_json::from_str::<Switched>(&reply)?.after_restart)
}

/// One background job, newest first.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Job {
    pub id: i64,
    pub kind: String,
    /// queued, running, succeeded, failed or cancelled.
    pub state: String,
    pub attempts: i64,
    pub max_attempts: i64,
    pub last_error: Option<String>,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct JobList {
    pub jobs: Vec<Job>,
}

/// The newest jobs, only those in `state` when given. `Ok(None)` when Misa
/// is not running.
pub async fn jobs(data_dir: &Path, state: Option<&str>) -> Result<Option<JobList>> {
    match state {
        Some(state) => read(data_dir, &format!("jobs?state={state}")).await,
        None => read(data_dir, "jobs").await,
    }
}

/// `act` is "cancel" or "retry".
pub async fn act_on_job(data_dir: &Path, id: i64, act: &str) -> Result<()> {
    request(data_dir, reqwest::Method::POST, &format!("jobs/{id}/{act}"), None).await.map(|_| ())
}

const NOT_RUNNING: &str = "Misa isn't running";

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_state_is_read_with_the_control_token() {
        use std::io::{Read, Write};
        let dir = tempfile::tempdir().unwrap();
        let misa = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        std::fs::write(dir.path().join("token"), "agent\n").unwrap();
        std::fs::write(dir.path().join("control-token"), "control\n").unwrap();
        let port = misa.local_addr().unwrap().port();
        std::fs::write(dir.path().join("config.toml"), format!("api_port = {port}\n")).unwrap();
        let served = std::thread::spawn(move || {
            let (mut stream, _) = misa.accept().unwrap();
            let mut asked = Vec::new();
            while !asked.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                stream.read_exact(&mut byte).unwrap();
                asked.push(byte[0]);
            }
            let body = r#"{"paused":true,"status":"Stopped","login_item":"on","last_note_failure":null}"#;
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            String::from_utf8(asked).unwrap()
        });
        let state = state(dir.path()).await.unwrap();
        assert_eq!(
            state,
            Some(RecorderState {
                paused: true,
                status: Some("Stopped".into()),
                login_item: Some("on".into()),
                last_note_failure: None,
                settings: None,
                ask: None,
                chat: None,
                plugins_off: Vec::new(),
            })
        );
        let asked = served.join().unwrap();
        assert!(asked.starts_with("GET /control/state "), "{asked}");
        assert!(asked.contains("authorization: Bearer control\r\n"), "{asked}");
    }

    #[tokio::test]
    async fn starting_and_stopping_send_the_choice_with_the_control_token() {
        use std::io::{Read, Write};
        let dir = tempfile::tempdir().unwrap();
        let misa = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        std::fs::write(dir.path().join("control-token"), "control\n").unwrap();
        let port = misa.local_addr().unwrap().port();
        std::fs::write(dir.path().join("config.toml"), format!("api_port = {port}\n")).unwrap();
        let served = std::thread::spawn(move || {
            let mut asked = Vec::new();
            for _ in 0..2 {
                let (mut stream, _) = misa.accept().unwrap();
                let mut request = Vec::new();
                let mut byte = [0];
                while !request.ends_with(b"}") {
                    stream.read_exact(&mut byte).unwrap();
                    request.push(byte[0]);
                }
                write!(stream, "HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n").unwrap();
                asked.push(String::from_utf8(request).unwrap());
            }
            asked
        });
        set_recording(dir.path(), false).await.unwrap();
        set_recording(dir.path(), true).await.unwrap();
        let asked = served.join().unwrap();
        for (request, body) in asked.iter().zip([r#"{"on":false}"#, r#"{"on":true}"#]) {
            assert!(request.starts_with("POST /control/recording "), "{request}");
            assert!(request.contains("authorization: Bearer control\r\n"), "{request}");
            assert!(request.ends_with(body), "{request}");
        }
    }

    #[tokio::test]
    async fn reopening_asks_misa_with_this_window_s_process_id() {
        use std::io::{Read, Write};
        let dir = tempfile::tempdir().unwrap();
        let misa = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        std::fs::write(dir.path().join("control-token"), "control\n").unwrap();
        let port = misa.local_addr().unwrap().port();
        std::fs::write(dir.path().join("config.toml"), format!("api_port = {port}\n")).unwrap();
        let served = std::thread::spawn(move || {
            let (mut stream, _) = misa.accept().unwrap();
            let mut request = Vec::new();
            let mut byte = [0];
            while !request.ends_with(b"}") {
                stream.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
            }
            write!(stream, "HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n").unwrap();
            String::from_utf8(request).unwrap()
        });
        reopen_with_key(dir.path(), Some("notes"), 41).await.unwrap();
        let request = served.join().unwrap();
        assert!(request.starts_with("POST /control/window "), "{request}");
        assert!(request.contains("authorization: Bearer control\r\n"), "{request}");
        let body: serde_json::Value = serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(body, serde_json::json!({ "section": "notes", "replacing": 41 }));
    }

    #[tokio::test]
    async fn reopening_without_misa_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(reopen_with_key(dir.path(), None, 41).await.unwrap_err().to_string(), "Misa isn't running");
    }

    #[tokio::test]
    async fn starting_without_misa_says_misa_is_not_running() {
        let dir = tempfile::tempdir().unwrap();
        let error = set_recording(dir.path(), true).await.unwrap_err();
        assert_eq!(error.to_string(), "Misa isn't running");
    }

    #[tokio::test]
    async fn a_stopped_misa_is_not_an_error() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(state(dir.path()).await.unwrap(), None);
        std::fs::write(dir.path().join("control-token"), "t").unwrap();
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        std::fs::write(dir.path().join("config.toml"), format!("api_port = {port}\n")).unwrap();
        assert_eq!(state(dir.path()).await.unwrap(), None);
    }
}
