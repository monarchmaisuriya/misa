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
    #[serde(default)]
    pub shortcut_status: ShortcutStatusesState,
    #[serde(default = "on")]
    pub memory_notes: bool,
}

/// `[shortcuts]`, the way `shortcuts` takes it. The palette and the three
/// keys are filled with their starting values when Misa sends none.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, serde::Serialize)]
pub struct ShortcutsState {
    pub selection_popup: bool,
    pub snippet_picker: bool,
    #[serde(default = "on")]
    pub palette: bool,
    #[serde(default = "selection_popup_key")]
    pub selection_popup_key: String,
    #[serde(default = "snippet_picker_key")]
    pub snippet_picker_key: String,
    #[serde(default = "palette_key")]
    pub palette_key: String,
}

fn selection_popup_key() -> String {
    "Control+Option+S".into()
}

fn snippet_picker_key() -> String {
    "Control+Option+V".into()
}

fn palette_key() -> String {
    "Option+Command+C".into()
}

impl Default for ShortcutsState {
    fn default() -> Self {
        let defaults = misa_config::Shortcuts::default();
        ShortcutsState {
            selection_popup: defaults.selection_popup,
            snippet_picker: defaults.snippet_picker,
            palette: true,
            selection_popup_key: selection_popup_key(),
            snippet_picker_key: snippet_picker_key(),
            palette_key: palette_key(),
        }
    }
}

/// What each global shortcut is doing, the way Misa sends it as
/// `shortcut_status` in the settings.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
pub struct ShortcutStatusesState {
    pub dictation: ShortcutStatusState,
    pub selection_popup: ShortcutStatusState,
    pub snippet_picker: ShortcutStatusState,
    pub palette: ShortcutStatusState,
}

/// One global shortcut's key and whether it works.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
pub struct ShortcutStatusState {
    /// The key in the settings; `off` for dictation switched off.
    pub key: String,
    /// `ok`, `off`, `taken`, `owned_by_macos`, `invalid` or `failed`.
    pub state: String,
    /// Why the shortcut does not work; empty for `ok` and `off`.
    pub message: String,
}

/// `[voice]`, with the shortcut's config name, the way `voice` takes it.
#[derive(Debug, Clone, PartialEq, Deserialize, serde::Serialize)]
pub struct VoiceState {
    #[serde(default)]
    pub mode: misa_config::DictationMode,
    pub shortcut: String,
    pub spoken_replies: bool,
}

impl Default for VoiceState {
    fn default() -> Self {
        let defaults = misa_config::Voice::default();
        VoiceState { mode: defaults.mode, shortcut: defaults.shortcut.name().into(), spoken_replies: defaults.spoken_replies }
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
    /// "notes", "ask", "chat" or "writing".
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
pub(crate) async fn read<T: serde::de::DeserializeOwned>(data_dir: &Path, route: &str) -> Result<Option<T>> {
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

/// One saved snippet: a name to pick it by, the text it pastes, and the
/// short text that pastes it when typed, if it has one.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, serde::Serialize)]
pub struct Snippet {
    pub name: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger: Option<String>,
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

pub(crate) async fn post<T: serde::de::DeserializeOwned>(data_dir: &Path, route: &str, body: serde_json::Value) -> Result<T> {
    let reply = request(data_dir, reqwest::Method::POST, route, Some(body)).await?;
    Ok(serde_json::from_str(&reply)?)
}

/// Sends `method` to `/control/<route>` and returns the reply's body. Misa's
/// own words come back as the error when it refuses.
///
/// The request runs apart from its caller: a page that closes while its
/// change is on the way does not cut the change off.
async fn request(data_dir: &Path, method: reqwest::Method, route: &str, body: Option<serde_json::Value>) -> Result<String> {
    let data_dir = data_dir.to_path_buf();
    let route = route.to_string();
    tokio::spawn(async move {
        let action = method != reqwest::Method::GET;
        let result = send(data_dir, method, route, body).await;
        if let Err(error) = &result {
            if action { crate::app::action_failed(error.to_string()); }
        }
        result
    }).await?
}

async fn send(data_dir: std::path::PathBuf, method: reqwest::Method, route: String, body: Option<serde_json::Value>) -> Result<String> {
    let data_dir = data_dir.as_path();
    let port = crate::local_api::port(data_dir)?;
    let Some(token) = crate::local_api::token(data_dir, "control-token")? else { anyhow::bail!(NOT_RUNNING) };
    // Chat can wait up to 90 seconds for local recognition after the mic closes.
    let timeout = if route == STOP_VOICE { 100 } else { 30 };
    let mut sending = crate::local_api::client(Duration::from_secs(timeout))?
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
    pub recalled: Option<Recalled>,
    /// On a question: why it got no answer.
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Recalled {
    pub scope: String,
    pub memory: String,
    pub goals: String,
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
    pub objective_status: Option<String>,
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

const STOP_VOICE: &str = "voice/stop";

/// Stops the chat mic and returns `None` when nothing was said.
pub async fn stop_voice(data_dir: &Path) -> Result<Option<String>> {
    #[derive(Deserialize)]
    struct Heard {
        text: Option<String>,
    }
    let body = request(data_dir, reqwest::Method::POST, STOP_VOICE, None).await?;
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

/// The writing help settings, whether it is working, and the key names a
/// key text may use.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct WritingState {
    pub settings: misa_writing::settings::WritingSettings,
    pub status: WritingStatus,
    #[serde(default)]
    pub key_names: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct WritingStatus {
    pub running: bool,
    /// Why it is not running, in plain words.
    pub reason: Option<String>,
    /// The two macOS grants writing help needs.
    pub input_monitoring: bool,
    pub accessibility: bool,
    pub paused_until_ms: Option<i64>,
    pub learned: Learned,
    /// Set when AI actions send the selected text to a cloud model.
    #[serde(default)]
    pub cloud_notice: Option<String>,
}

/// How much Misa has learned from the person's own writing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Learned {
    pub phrases: u64,
    pub names: u64,
}

/// `Ok(None)` when Misa is not running.
pub async fn writing(data_dir: &Path) -> Result<Option<WritingState>> {
    read(data_dir, "writing").await
}

/// Saves every writing help setting at once. Misa saves nothing when it
/// refuses, and says which setting is wrong.
pub async fn set_writing(data_dir: &Path, settings: &misa_writing::settings::WritingSettings) -> Result<WritingState> {
    let reply = request(data_dir, reqwest::Method::PUT, "writing", Some(serde_json::json!({ "settings": settings }))).await?;
    Ok(serde_json::from_str(&reply)?)
}

/// The actions that can be run on selected text now. `Ok(None)` when Misa
/// is not running.
pub async fn writing_actions(data_dir: &Path) -> Result<Option<Vec<misa_writing::actions::Action>>> {
    #[derive(Deserialize)]
    struct List {
        actions: Vec<misa_writing::actions::Action>,
    }
    Ok(read::<List>(data_dir, "writing/actions").await?.map(|list| list.actions))
}

/// What became of an action: new text for the selection, text to read, or
/// nothing more to show.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RanKind {
    Replace,
    Show,
    Done,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Ran {
    pub kind: RanKind,
    #[serde(default)]
    pub text: String,
    /// Misa is pasting the new text over the selection.
    #[serde(default)]
    pub pasting: bool,
}

/// Runs the action `id` on `text`. With `paste`, Misa pastes a replacement
/// over the selection itself.
pub async fn run_writing_action(data_dir: &Path, id: &str, text: &str, paste: bool) -> Result<Ran> {
    let body = serde_json::json!({ "id": id, "text": text, "paste": paste });
    let reply = request(data_dir, reqwest::Method::POST, "writing/run", Some(body)).await?;
    Ok(serde_json::from_str(&reply)?)
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ExtensionList {
    pub enabled: bool,
    /// Where add-ons are put to be found.
    pub folder: String,
    pub extensions: Vec<Extension>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Extension {
    pub identifier: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub version: String,
    /// "on", "off", "changed" (its files changed since it was turned on) or
    /// "invalid".
    pub state: String,
    pub error: Option<String>,
    #[serde(default)]
    pub actions: Vec<ExtensionAction>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ExtensionAction {
    pub id: String,
    pub title: String,
    #[serde(rename = "type")]
    pub kind: String,
}

/// `Ok(None)` when Misa is not running.
pub async fn writing_extensions(data_dir: &Path) -> Result<Option<ExtensionList>> {
    read(data_dir, "writing/extensions").await
}

/// Turns one add-on on or off and returns the list as it is afterwards.
pub async fn switch_writing_extension(data_dir: &Path, identifier: &str, on: bool) -> Result<ExtensionList> {
    let to = if on { "on" } else { "off" };
    let reply = request(data_dir, reqwest::Method::POST, &format!("writing/extensions/{identifier}/{to}"), None).await?;
    Ok(serde_json::from_str(&reply)?)
}

/// What writing help did, in counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
pub struct WritingCounts {
    pub shown: u64,
    pub accepted: u64,
    pub words_accepted: u64,
    pub typos_fixed: u64,
    pub snippets_expanded: u64,
    pub emoji_inserted: u64,
    pub actions_run: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct WritingDay {
    /// "YYYY-MM-DD".
    pub day: String,
    #[serde(flatten)]
    pub counts: WritingCounts,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct WritingStats {
    pub enabled: bool,
    pub total: WritingCounts,
    pub average_wait_ms: Option<u64>,
    #[serde(default)]
    pub days: Vec<WritingDay>,
}

/// `Ok(None)` when Misa is not running.
pub async fn writing_stats(data_dir: &Path) -> Result<Option<WritingStats>> {
    read(data_dir, "writing/stats").await
}

/// Empties the counts and returns them as they are afterwards.
pub async fn clear_writing_stats(data_dir: &Path) -> Result<WritingStats> {
    Ok(serde_json::from_str(&request(data_dir, reqwest::Method::DELETE, "writing/stats", None).await?)?)
}

/// Pauses writing help for `minutes`; 0 resumes it. Returns when the pause
/// ends, if one is on.
pub async fn pause_writing(data_dir: &Path, minutes: u32) -> Result<Option<i64>> {
    #[derive(Deserialize)]
    struct Paused {
        paused_until_ms: Option<i64>,
    }
    let reply = request(data_dir, reqwest::Method::POST, "writing/pause", Some(serde_json::json!({ "minutes": minutes }))).await?;
    Ok(serde_json::from_str::<Paused>(&reply)?.paused_until_ms)
}

/// Forgets the phrases and names Misa learned from the person's writing.
pub async fn forget_learned(data_dir: &Path) -> Result<Learned> {
    Ok(serde_json::from_str(&request(data_dir, reqwest::Method::DELETE, "writing/learned", None).await?)?)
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

    #[test]
    fn each_shortcut_s_status_reads_with_its_key_state_and_message() {
        let sent = r#"{
            "dictation": {"key": "Control+Option+Space", "state": "owned_by_macos", "message": "macOS already uses this key (Finder search window)"},
            "selection_popup": {"key": "Control+Option+S", "state": "ok", "message": ""},
            "snippet_picker": {"key": "Control+Option+V", "state": "off", "message": ""},
            "palette": {"key": "Option+Command+C", "state": "taken", "message": "Another app already uses this key (HotKey already registered)"}
        }"#;
        let read: ShortcutStatusesState = serde_json::from_str(sent).unwrap();
        assert_eq!(
            read.dictation,
            ShortcutStatusState {
                key: "Control+Option+Space".into(),
                state: "owned_by_macos".into(),
                message: "macOS already uses this key (Finder search window)".into(),
            }
        );
        assert_eq!(read.selection_popup.state, "ok");
        assert_eq!(read.snippet_picker.state, "off");
        assert_eq!(read.palette.state, "taken");
        assert_eq!(ShortcutStatusesState::default().dictation.message, "");
    }

    #[test]
    fn an_older_engine_s_shortcuts_read_with_today_s_keys_and_the_palette_on() {
        let old: ShortcutsState = serde_json::from_str(r#"{"selection_popup":false,"snippet_picker":true}"#).unwrap();
        assert_eq!(
            old,
            ShortcutsState {
                selection_popup: false,
                snippet_picker: true,
                palette: true,
                selection_popup_key: "Control+Option+S".into(),
                snippet_picker_key: "Control+Option+V".into(),
                palette_key: "Option+Command+C".into(),
            }
        );
        assert_eq!(ShortcutsState { selection_popup: true, ..old }, ShortcutsState::default());
    }

    #[test]
    fn a_snippet_without_a_trigger_leaves_the_key_out() {
        let plain = Snippet { name: "Address".into(), text: "1 Road".into(), trigger: None };
        assert_eq!(serde_json::to_value(&plain).unwrap(), serde_json::json!({ "name": "Address", "text": "1 Road" }));
        assert_eq!(serde_json::from_str::<Snippet>(r#"{"name":"Address","text":"1 Road"}"#).unwrap(), plain);
        let typed = Snippet { trigger: Some(";addr".into()), ..plain };
        assert_eq!(serde_json::to_value(&typed).unwrap(), serde_json::json!({ "name": "Address", "text": "1 Road", "trigger": ";addr" }));
    }

    #[tokio::test]
    async fn the_writing_routes_are_asked_with_their_methods_and_bodies() {
        use crate::fake_misa::FakeMisa;
        let state = serde_json::json!({
            "settings": misa_writing::settings::WritingSettings::default(),
            "status": { "running": false, "reason": "Writing help is off", "input_monitoring": true, "accessibility": false,
                "paused_until_ms": null, "learned": { "phrases": 4, "names": 2 } },
            "key_names": ["Tab", "Grave"],
        })
        .to_string();
        let misa = FakeMisa::running(std::sync::Arc::new(move |method, route, _| {
            let body = match (method, route) {
                (_, "/control/writing") => state.clone(),
                ("get", "/control/writing/actions") => r#"{"actions":[{"id":"copy","title":"Copy","group":"Clipboard","needs_model":false}]}"#.into(),
                ("post", "/control/writing/run") => r#"{"kind":"show","text":"3 words","pasting":false}"#.into(),
                (_, "/control/writing/stats") => r#"{"enabled":true,"total":{"shown":3,"accepted":2,"words_accepted":9,"typos_fixed":1,"snippets_expanded":0,"emoji_inserted":0,"actions_run":5},"average_wait_ms":310,"days":[{"day":"2026-12-24","shown":3,"accepted":2,"words_accepted":9,"typos_fixed":1,"snippets_expanded":0,"emoji_inserted":0,"actions_run":5}]}"#.into(),
                ("post", "/control/writing/pause") => r#"{"paused_until_ms":900000}"#.into(),
                ("delete", "/control/writing/learned") => r#"{"phrases":0,"names":0}"#.into(),
                ("post", "/control/writing/extensions/com.example.tools/off") | ("get", "/control/writing/extensions") => r#"{"enabled":true,"folder":"/data/extensions","extensions":[{"identifier":"com.example.tools","name":"Tools","description":"","version":"1","state":"changed","error":null,"actions":[{"id":"ext:com.example.tools:0","title":"Shout","type":"shortcut"}]}]}"#.into(),
                _ => return (404, r#"{"error":"no such route"}"#.into()),
            };
            (200, body)
        }));
        let dir = &misa.data_dir();
        let read = writing(dir).await.unwrap().unwrap();
        assert_eq!(read.status.reason.as_deref(), Some("Writing help is off"));
        assert_eq!((read.status.learned.phrases, read.status.learned.names, read.status.accessibility), (4, 2, false));
        assert_eq!(read.key_names, ["Tab", "Grave"]);
        assert_eq!(set_writing(dir, &read.settings).await.unwrap(), read);
        assert_eq!(writing_actions(dir).await.unwrap().unwrap()[0].id, "copy");
        let ran = run_writing_action(dir, "count", "one two three", true).await.unwrap();
        assert_eq!((ran.kind, ran.text.as_str(), ran.pasting), (RanKind::Show, "3 words", false));
        let listed = writing_extensions(dir).await.unwrap().unwrap();
        assert_eq!((listed.extensions[0].state.as_str(), listed.extensions[0].actions[0].title.as_str()), ("changed", "Shout"));
        assert_eq!(switch_writing_extension(dir, "com.example.tools", false).await.unwrap(), listed);
        let stats = writing_stats(dir).await.unwrap().unwrap();
        assert_eq!((stats.total.words_accepted, stats.average_wait_ms, stats.days[0].day.as_str(), stats.days[0].counts.actions_run), (9, Some(310), "2026-12-24", 5));
        assert_eq!(clear_writing_stats(dir).await.unwrap(), stats);
        assert_eq!(pause_writing(dir, 15).await.unwrap(), Some(900000));
        assert_eq!(forget_learned(dir).await.unwrap(), Learned { phrases: 0, names: 0 });
        let sent: Vec<_> = misa.all_sent().into_iter().filter(|(method, _, _)| method != "get").collect();
        assert_eq!((sent[0].0.as_str(), sent[0].1.as_str()), ("put", "/control/writing"));
        assert_eq!(sent[0].2, serde_json::json!({ "settings": read.settings }));
        assert_eq!(sent[1].2, serde_json::json!({ "id": "count", "text": "one two three", "paste": true }));
        assert_eq!(sent[2].1, "/control/writing/extensions/com.example.tools/off");
        assert_eq!((sent[3].0.as_str(), sent[3].1.as_str()), ("delete", "/control/writing/stats"));
        assert_eq!(sent[4].2, serde_json::json!({ "minutes": 15 }));
        assert_eq!((sent[5].0.as_str(), sent[5].1.as_str()), ("delete", "/control/writing/learned"));
    }

    #[tokio::test]
    async fn a_refused_writing_save_comes_back_in_misa_s_words() {
        use crate::fake_misa::FakeMisa;
        let misa = FakeMisa::running(std::sync::Arc::new(|_, _, _| (400, r#"{"error":"suggestions.max_words: needs 1 to 40"}"#.into())));
        let refused = set_writing(&misa.data_dir(), &misa_writing::settings::WritingSettings::default()).await.unwrap_err();
        assert_eq!(refused.to_string(), "suggestions.max_words: needs 1 to 40");
        assert_eq!(writing(&FakeMisa::stopped().data_dir()).await.unwrap(), None);
    }
}
