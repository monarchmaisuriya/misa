//! Routes only the Misa window may call, with the control token.

use crate::live_settings;
use crate::server::{json_error, AppState};
use crate::tray_menu::{
    apply_menu_choice, use_icon_image, IconState, LoginItemState, MenuChoice, RecorderControls,
};
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use misa_config::{
    CaptureMode, ConfigChange, KeepDays, MenuBarIcon, ModelJob, ModelsConfig, NotesRunner,
    TranscriptLanguage, UserConfig,
    DEFAULT_EXCLUDED_APPS,
};
use misa_core::Language;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Every path the control token opens. The agent token opens none of them.
pub const CONTROL_ROUTES: &[&str] = &[
    "/control/state",
    "/control/data-facts",
    "/control/recording",
    "/control/settings",
    "/control/menu-icon-image",
    "/control/quit",
    "/control/window",
    "/control/ask",
    "/control/models",
    "/control/models/speech",
    "/control/models/download",
    "/control/models/remove",
    "/control/chats",
    "/control/agent-reads",
    "/control/timings",
];

/// The `kind` names `/control/settings` accepts, one per `ConfigChange` kind.
pub const SETTING_KINDS: [&str; 21] = [
    "capture_mode",
    "keep_media_days",
    "keep_text_days",
    "transcript_language",
    "menu_bar_icon_active",
    "menu_bar_icon_inactive",
    "start_at_login",
    "notes_runner",
    "spoken_languages",
    "excluded_apps_added",
    "excluded_apps_removed",
    "continuous_interval_seconds",
    "search_by_meaning",
    "agent_tool_allowed",
    "app_rule",
    "app_rule_removed",
    "call_summary",
    "memory_notes",
    "notifications",
    "voice",
    "shortcuts",
];

#[derive(Debug, Serialize)]
pub struct ControlState {
    /// True after Stop in the menu or the window.
    pub paused: bool,
    /// The menu's first line, such as "Recording". `None` until the menu
    /// bar has refreshed, and when Misa runs without one.
    pub status: Option<String>,
    /// "on", "needs_approval" or "off"; `None` when there is no menu bar.
    pub login_item: Option<&'static str>,
    /// The note job whose last run failed.
    pub last_note_failure: Option<String>,
    /// `None` until the recorder has published its config.
    pub settings: Option<Settings>,
    /// `None` when this server has no recorder to control.
    pub ask: Option<AskReadiness>,
    /// The same for chat, which can have its own runner.
    pub chat: Option<AskReadiness>,
    /// Plugins turned off, so the window hides the sections they provide.
    pub plugins_off: Vec<String>,
}

/// Whether Ask can answer now, and the runner it would send the text to.
/// The state route and Ask share it, so the window greys out Ask for exactly
/// the reasons Ask would refuse.
#[derive(Debug, Serialize)]
pub struct AskReadiness {
    pub runner: &'static str,
    pub blocked: Option<&'static str>,
}

/// The runner and model Ask or chat uses, and why it can't run. The runner
/// is the one chosen for the job in models.toml, else the live notes runner.
/// The model follows `misa_config::runner_and_model`.
pub(crate) fn job_readiness(data_dir: &Path, job: ModelJob) -> (NotesRunner, Option<String>, Option<&'static str>) {
    job_readiness_on(data_dir, job, live_settings::current_notes_runner())
}

/// `job_readiness` with the Settings notes runner given. None of its callers
/// is the daily note, so job.md's `runner:` line is left out: only the daily
/// note follows it. job.md's `model:` line still names Ollama's model.
pub(crate) fn job_readiness_on(data_dir: &Path, job: ModelJob, settings_runner: NotesRunner) -> (NotesRunner, Option<String>, Option<&'static str>) {
    let models = match misa_config::load_models_config(data_dir) {
        Ok(models) => models,
        Err(_) => return (settings_runner, None, Some("models.toml can't be read; choose the models again in Settings, AI models")),
    };
    let daily_note = daily_note_job(data_dir);
    let file = misa_config::JobFileModel { runner: None, model: daily_note.as_ref().and_then(|note| note.model.as_deref()) };
    let (runner, model) = misa_config::runner_and_model(job, &models, settings_runner, file);
    let blocked = match runner {
        NotesRunner::None => Some("Choose a notes runner in Settings"),
        NotesRunner::Ollama if model.is_none() => Some("Ollama needs a model: choose one in Settings, AI models"),
        _ => None,
    };
    (runner, model, blocked)
}

/// The runner and model a job uses now, by `misa_config::runner_and_model`.
fn job_runner_and_model(
    job: ModelJob,
    models: &ModelsConfig,
    daily_note: Option<&misa_jobs::JobFile>,
) -> (NotesRunner, Option<String>) {
    let file = misa_config::JobFileModel {
        runner: daily_note.and_then(|note| note.runner),
        model: daily_note.and_then(|note| note.model.as_deref()),
    };
    misa_config::runner_and_model(job, models, live_settings::current_notes_runner(), file)
}

/// One job on the Models page.
#[derive(Debug, Serialize)]
pub struct JobModels {
    pub job: &'static str,
    /// The runner and model the job uses now.
    pub runner: &'static str,
    pub model: Option<String>,
    /// What models.toml holds for the job.
    pub chosen_runner: Option<&'static str>,
    pub chosen_model: Option<String>,
    /// True when the daily note's job.md names its runner, which then wins
    /// over Settings.
    pub runner_from_job_file: bool,
}

/// Everything the Models page shows.
#[derive(Debug, Serialize)]
pub struct ModelsView {
    pub jobs: Vec<JobModels>,
    /// Runner names a job can be given.
    pub runners: Vec<&'static str>,
    /// The speech engine from the next start, and the choices.
    pub speech_engine: String,
    pub speech_engines: Vec<&'static str>,
    /// Fixed: changing it needs a full re-index.
    pub meaning_model: &'static str,
    /// Speech choices whose model file is already downloaded.
    pub speech_on_mac: Vec<&'static str>,
    /// The speech choice a fresh install picks for this Mac's memory and cores.
    pub suggested_speech: &'static str,
    /// Models Ollama has pulled; empty when Ollama does not answer.
    pub ollama_models: Vec<String>,
}

/// The Models page: each job's runner and model, speech and meaning models.
pub async fn list_models(State(state): State<Arc<AppState>>) -> Response {
    let Some(control) = state.recorder_control.clone() else {
        return json_error(StatusCode::SERVICE_UNAVAILABLE, "this server has no recorder to control");
    };
    let ollama_models = misa_jobs::runner::ollama_model_names(control.runner_programs.ollama_port).await;
    let outcome = tokio::task::spawn_blocking(move || -> Result<ModelsView, String> {
        let data_dir = &control.data_dir;
        let models = misa_config::load_models_config(data_dir)?;
        let daily_note = daily_note_job(data_dir);
        let jobs = ModelJob::ALL
            .into_iter()
            .map(|job| {
                let (runner, model) = job_runner_and_model(job, &models, daily_note.as_ref());
                let choice = models.choice(job);
                JobModels {
                    job: job.name(),
                    runner: runner.name(),
                    model,
                    chosen_runner: choice.runner.map(NotesRunner::name),
                    chosen_model: choice.model.clone(),
                    runner_from_job_file: job == ModelJob::Notes
                        && daily_note.as_ref().is_some_and(|note| note.runner.is_some()),
                }
            })
            .collect();
        Ok(ModelsView {
            jobs,
            runners: NotesRunner::ALL.into_iter().filter(|r| *r != NotesRunner::None).map(NotesRunner::name).collect(),
            speech_engine: crate::cli::stored_speech_engine(data_dir).map_err(|e| format!("{e:#}"))?,
            speech_engines: crate::cli::speech_engine_names(),
            meaning_model: misa_meaning::MeaningModel::ID,
            speech_on_mac: crate::cli::speech_engines_on_mac(),
            suggested_speech: misa_config::best_engine_for_platform(misa_config::detect_tier()),
            ollama_models,
        })
    })
    .await;
    match outcome {
        Ok(Ok(view)) => Json(view).into_response(),
        Ok(Err(message)) => json_error(StatusCode::INTERNAL_SERVER_ERROR, &message),
        Err(e) => json_error(StatusCode::INTERNAL_SERVER_ERROR, &format!("reading models stopped: {e}")),
    }
}

/// `GET /control/selection`: the text selected when the selected-text
/// shortcut was pressed, handed out once; `null` when none is held.
pub async fn take_selection() -> Response {
    Json(serde_json::json!({ "text": crate::selection::take() })).into_response()
}

fn data_dir_of(state: &AppState) -> Option<PathBuf> {
    state.recorder_control.as_ref().map(|control| control.data_dir.clone())
}

/// `GET /control/snippets`: the saved snippets.
pub async fn list_snippets(State(state): State<Arc<AppState>>) -> Response {
    let Some(dir) = data_dir_of(&state) else {
        return json_error(StatusCode::SERVICE_UNAVAILABLE, "this program keeps no snippets");
    };
    match tokio::task::spawn_blocking(move || crate::snippets::load(&dir)).await {
        Ok(Ok(snippets)) => Json(serde_json::json!({ "snippets": snippets })).into_response(),
        Ok(Err(e)) => json_error(StatusCode::INTERNAL_SERVER_ERROR, &format!("could not read the snippets: {e}")),
        Err(e) => json_error(StatusCode::INTERNAL_SERVER_ERROR, &format!("reading the snippets stopped: {e}")),
    }
}

#[derive(Deserialize)]
pub struct SnippetsRequest {
    pub snippets: Vec<crate::snippets::Snippet>,
}

/// `PUT /control/snippets`: replaces the whole list after checking it.
pub async fn replace_snippets(State(state): State<Arc<AppState>>, Json(request): Json<SnippetsRequest>) -> Response {
    let Some(dir) = data_dir_of(&state) else {
        return json_error(StatusCode::SERVICE_UNAVAILABLE, "this program keeps no snippets");
    };
    if let Err(e) = crate::snippets::check(&request.snippets) {
        return json_error(StatusCode::BAD_REQUEST, &e);
    }
    let snippets = request.snippets;
    match tokio::task::spawn_blocking(move || crate::snippets::save(&dir, &snippets).map(|_| snippets)).await {
        Ok(Ok(snippets)) => Json(serde_json::json!({ "snippets": snippets })).into_response(),
        Ok(Err(e)) => json_error(StatusCode::INTERNAL_SERVER_ERROR, &e),
        Err(e) => json_error(StatusCode::INTERNAL_SERVER_ERROR, &format!("saving the snippets stopped: {e}")),
    }
}

/// `GET /control/goals`: the owner's goals, empty when none were saved.
pub async fn read_goals(State(state): State<Arc<AppState>>) -> Response {
    let Some(dir) = data_dir_of(&state) else {
        return json_error(StatusCode::SERVICE_UNAVAILABLE, "this program keeps no goals");
    };
    match tokio::task::spawn_blocking(move || crate::goals::load(&dir)).await {
        Ok(Ok(text)) => Json(serde_json::json!({ "text": text })).into_response(),
        Ok(Err(e)) => json_error(StatusCode::INTERNAL_SERVER_ERROR, &format!("could not read the goals: {e}")),
        Err(e) => json_error(StatusCode::INTERNAL_SERVER_ERROR, &format!("reading the goals stopped: {e}")),
    }
}

#[derive(Deserialize)]
pub struct GoalsRequest {
    pub text: String,
}

/// `PUT /control/goals`: replaces the goals after checking their length.
pub async fn replace_goals(State(state): State<Arc<AppState>>, Json(request): Json<GoalsRequest>) -> Response {
    let Some(dir) = data_dir_of(&state) else {
        return json_error(StatusCode::SERVICE_UNAVAILABLE, "this program keeps no goals");
    };
    if let Err(e) = crate::goals::check(&request.text) {
        return json_error(StatusCode::BAD_REQUEST, &e);
    }
    let text = request.text;
    match tokio::task::spawn_blocking(move || crate::goals::save(&dir, &text).map(|_| text)).await {
        Ok(Ok(text)) => Json(serde_json::json!({ "text": text })).into_response(),
        Ok(Err(e)) => json_error(StatusCode::INTERNAL_SERVER_ERROR, &e),
        Err(e) => json_error(StatusCode::INTERNAL_SERVER_ERROR, &format!("saving the goals stopped: {e}")),
    }
}

/// The daily note job as the window shows it. `problem` holds the reason
/// when job.md cannot be read; the other fields are then the default job's,
/// switched off, which is what a save would start from.
#[derive(Debug, Serialize)]
pub struct DailyNoteView {
    pub enabled: bool,
    /// Local time, `HH:MM`.
    pub time: String,
    pub instructions: String,
    pub problem: Option<String>,
}

fn daily_note_view(read: Result<Option<misa_jobs::JobFile>, String>) -> DailyNoteView {
    let (job, off, problem) = match read {
        Ok(Some(job)) => (job, false, None),
        Ok(None) => (default_daily_note(), true, None),
        Err(reason) => (default_daily_note(), true, Some(reason)),
    };
    DailyNoteView {
        enabled: job.enabled && !off,
        time: job.schedule.format("%H:%M").to_string(),
        instructions: job.prompt,
        problem,
    }
}

fn default_daily_note() -> misa_jobs::JobFile {
    misa_jobs::parse_job_file("daily-note", misa_jobs::DAILY_NOTE_JOB).expect("the default job parses")
}

/// `GET /control/daily-note`: when the daily note is written and from which
/// instructions.
pub async fn read_daily_note(State(state): State<Arc<AppState>>) -> Response {
    let Some(dir) = data_dir_of(&state) else {
        return json_error(StatusCode::SERVICE_UNAVAILABLE, "this program writes no daily note");
    };
    match tokio::task::spawn_blocking(move || misa_jobs::read_daily_note(&dir.join("jobs"))).await {
        Ok(read) => Json(daily_note_view(read)).into_response(),
        Err(e) => json_error(StatusCode::INTERNAL_SERVER_ERROR, &format!("reading the daily note job stopped: {e}")),
    }
}

#[derive(Deserialize)]
pub struct DailyNoteRequest {
    pub enabled: bool,
    pub time: String,
    pub instructions: String,
}

/// `PUT /control/daily-note`: saves the switch, time and instructions into
/// the job file, which the scheduler reads on its next tick.
pub async fn replace_daily_note(State(state): State<Arc<AppState>>, Json(request): Json<DailyNoteRequest>) -> Response {
    let Some(dir) = data_dir_of(&state) else {
        return json_error(StatusCode::SERVICE_UNAVAILABLE, "this program writes no daily note");
    };
    let Ok(time) = misa_time::NaiveTime::parse_from_str(&request.time, "%H:%M") else {
        return json_error(StatusCode::BAD_REQUEST, "the time must be HH:MM, such as 18:00");
    };
    let save = move || misa_jobs::save_daily_note(&dir.join("jobs"), time, request.enabled, &request.instructions);
    match tokio::task::spawn_blocking(save).await {
        Ok(Ok(job)) => {
            tracing::info!("control: saved the daily note job, source window");
            Json(daily_note_view(Ok(Some(job)))).into_response()
        }
        Ok(Err(reason)) => json_error(StatusCode::BAD_REQUEST, &reason),
        Err(e) => json_error(StatusCode::INTERNAL_SERVER_ERROR, &format!("saving the daily note job stopped: {e}")),
    }
}

#[derive(Deserialize)]
pub struct PasteSnippetRequest {
    pub name: String,
}

/// How long the picker gets to close, so the app it covered is in front again.
const PASTE_AFTER: Duration = Duration::from_millis(400);

/// `POST /control/snippets/paste`: pastes the named snippet into the app in
/// front, after the picker that asked has closed.
pub async fn paste_snippet(State(state): State<Arc<AppState>>, Json(request): Json<PasteSnippetRequest>) -> Response {
    let Some(dir) = data_dir_of(&state) else {
        return json_error(StatusCode::SERVICE_UNAVAILABLE, "this program keeps no snippets");
    };
    let snippets = match tokio::task::spawn_blocking(move || crate::snippets::load(&dir)).await {
        Ok(Ok(snippets)) => snippets,
        Ok(Err(e)) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, &format!("could not read the snippets: {e}")),
        Err(e) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, &format!("reading the snippets stopped: {e}")),
    };
    let Some(snippet) = snippets.into_iter().find(|snippet| snippet.name == request.name) else {
        return json_error(StatusCode::NOT_FOUND, "no snippet has that name");
    };
    let Some(paster) = crate::snippets::paster() else {
        return json_error(StatusCode::SERVICE_UNAVAILABLE, "this program cannot paste");
    };
    std::thread::spawn(move || {
        std::thread::sleep(PASTE_AFTER);
        if let Err(e) = paster(&snippet.text) {
            tracing::warn!("snippets: {e}");
        }
    });
    (StatusCode::ACCEPTED, Json(serde_json::json!({ "pasting": true }))).into_response()
}

#[derive(Deserialize)]
pub struct ModelChoiceRequest {
    pub job: String,
    /// `None` clears the job's choice.
    pub runner: Option<String>,
    pub model: Option<String>,
}

/// Saves one job's runner and model in models.toml. The next run reads it.
pub async fn choose_model(
    State(state): State<Arc<AppState>>,
    Json(request): Json<ModelChoiceRequest>,
) -> Response {
    let Some(control) = state.recorder_control.clone() else {
        return json_error(StatusCode::SERVICE_UNAVAILABLE, "this server has no recorder to control");
    };
    let jobs = ModelJob::ALL;
    let Some(job) = jobs.into_iter().find(|job| job.name() == request.job) else {
        return json_error(StatusCode::BAD_REQUEST, "unknown job; known jobs: notes, ask, chat, writing");
    };
    let runner = match request.runner.as_deref() {
        None => None,
        Some(name) => match NotesRunner::ALL.into_iter().find(|runner| runner.name() == name) {
            Some(runner) => Some(runner),
            None => return json_error(StatusCode::BAD_REQUEST, "unknown runner; known runners: ollama, claude, codex, opencode"),
        },
    };
    let choice = misa_config::ModelChoice { runner, model: request.model };
    saved(&control.data_dir, "model choice", move |data_dir| {
        misa_config::save_model_choice(data_dir, job, &choice).map(|_| ())
    })
    .await
}

#[derive(Deserialize)]
pub struct SpeechEngineRequest {
    pub engine: String,
}

/// Read the recorder's permissions and active configuration, not the window's
/// permissions or the model saved for the next launch.
pub async fn speech_status(State(state): State<Arc<AppState>>) -> Response {
    use misa_audio::core::engine::AudioTranscriptionEngine;
    use misa_audio::transcription::engine::Download;
    use misa_core::permissions::{check_accessibility, check_microphone};
    if state.recorder_control.is_none() {
        return json_error(StatusCode::SERVICE_UNAVAILABLE, "this server has no recorder to control");
    }
    let active = state.audio_manager.transcription_engine().await;
    let mut active_name = None;
    let mut managed = Vec::new();
    let mut transfers = std::collections::BTreeMap::new();
    for name in crate::cli::speech_engine_names() {
        let Ok(engine) = name.parse::<AudioTranscriptionEngine>() else { continue };
        if engine == *active {
            active_name = Some(name);
        }
        if misa_audio::transcription::whisper::model::managed_download(&engine) {
            managed.push(name);
        }
        if let Some(status) = Download::status(&engine) {
            transfers.insert(name, status);
        }
    }
    let languages: Vec<_> = state.audio_manager.languages().await.iter().map(ToString::to_string).collect();
    Json(serde_json::json!({
        "active": active_name,
        "managed": managed,
        "languages": languages,
        "microphone": check_microphone().is_granted(),
        "accessibility": check_accessibility().is_granted(),
        "local": crate::cli::speech_engines_on_mac(),
        "transfers": transfers,
    })).into_response()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DownloadRequest {
    engine: String,
    cancel: bool,
}

pub async fn download_speech(
    State(state): State<Arc<AppState>>,
    Json(request): Json<DownloadRequest>,
) -> Response {
    use misa_audio::core::engine::AudioTranscriptionEngine;
    use misa_audio::transcription::engine::Download;
    if state.recorder_control.is_none() {
        return json_error(StatusCode::SERVICE_UNAVAILABLE, "this server has no recorder to control");
    }
    let engine = match request.engine.parse::<AudioTranscriptionEngine>() {
        Ok(AudioTranscriptionEngine::Disabled) | Err(_) => return json_error(StatusCode::BAD_REQUEST, "Choose a speech model from AI models."),
        Ok(engine) => engine,
    };
    if request.cancel {
        if !Download::cancel(&engine) {
            return json_error(StatusCode::CONFLICT, "This model is no longer downloading. Rescan the list.");
        }
    } else if !Download::start(Arc::new(engine), true) {
        return json_error(StatusCode::CONFLICT, "This model is already downloading.");
    }
    Json(serde_json::json!({"ok": true})).into_response()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoveRequest {
    engine: String,
    confirmed: bool,
}

pub async fn remove_speech(
    State(state): State<Arc<AppState>>,
    Json(request): Json<RemoveRequest>,
) -> Response {
    use misa_audio::core::engine::AudioTranscriptionEngine;
    use misa_audio::transcription::engine::Download;
    let Some(control) = state.recorder_control.clone() else {
        return json_error(StatusCode::SERVICE_UNAVAILABLE, "this server has no recorder to control");
    };
    let engine = match request.engine.parse::<AudioTranscriptionEngine>() {
        Ok(AudioTranscriptionEngine::Disabled) | Err(_) => return json_error(StatusCode::BAD_REQUEST, "Choose a speech model from AI models."),
        Ok(engine) => engine,
    };
    if !request.confirmed {
        return json_error(StatusCode::BAD_REQUEST, "Confirm model deletion first.");
    }
    if *state.audio_manager.transcription_engine().await == engine
        || state.audio_manager.transcription_engine_instance().await.is_some_and(|loaded| loaded.config() == engine) {
        return json_error(StatusCode::CONFLICT, "Misa is using this model. Choose another and restart Misa first.");
    }
    saved(&control.data_dir, "speech model removal", move |dir| {
        misa_config::with_lock(dir, ".store.bin.lock", || {
            if crate::cli::stored_speech_engine(dir).map_err(|e| e.to_string())? == request.engine {
                return Err("This model is selected for the next start. Choose another first.".into());
            }
            if Download::status(&engine).is_some_and(|status| status.active) {
                return Err("This model is still downloading.".into());
            }
            misa_audio::transcription::whisper::model::delete_download(&engine).map_err(|e| e.to_string())
        })
    }).await
}

/// Saves the speech engine. Misa uses it from its next start.
pub async fn choose_speech_engine(
    State(state): State<Arc<AppState>>,
    Json(request): Json<SpeechEngineRequest>,
) -> Response {
    let Some(control) = state.recorder_control.clone() else {
        return json_error(StatusCode::SERVICE_UNAVAILABLE, "this server has no recorder to control");
    };
    saved(&control.data_dir, "speech engine", move |data_dir| {
        crate::cli::save_speech_engine(data_dir, &request.engine)
    })
    .await
}

/// Runs a file save off the async threads. A refused value is a 400.
async fn saved(
    data_dir: &Path,
    what: &'static str,
    save: impl FnOnce(&Path) -> Result<(), String> + Send + 'static,
) -> Response {
    let data_dir = data_dir.to_path_buf();
    match tokio::task::spawn_blocking(move || save(&data_dir)).await {
        Ok(Ok(())) => {
            tracing::info!("control: saved {what}, source window");
            Json(serde_json::json!({ "ok": true })).into_response()
        }
        Ok(Err(message)) => json_error(StatusCode::BAD_REQUEST, &message),
        Err(e) => json_error(StatusCode::INTERNAL_SERVER_ERROR, &format!("the save stopped before it finished: {e}")),
    }
}

/// The running config, with the same names and values `/control/settings`
/// takes. Kept apart from `UserConfig` so the file format and the wire
/// format can change on their own.
#[derive(Debug, Serialize)]
pub struct Settings {
    pub capture_mode: &'static str,
    /// Days, or "forever".
    pub keep_media_days: Value,
    pub keep_text_days: Value,
    pub transcript_language: String,
    /// A built-in icon name, or the full path of an image.
    pub menu_bar_icon_active: String,
    pub menu_bar_icon_inactive: String,
    pub start_at_login: bool,
    pub notes_runner: &'static str,
    pub spoken_languages: Vec<String>,
    /// The built-in password managers plus the user's own list.
    pub excluded_apps: Vec<String>,
    /// The part of `excluded_apps` that cannot be removed.
    pub built_in_excluded_apps: &'static [&'static str],
    pub continuous_interval_seconds: u32,
    pub search_by_meaning: bool,
    /// Tools each agent may not use.
    pub agent_tools: std::collections::BTreeMap<String, Vec<String>>,
    /// The rules set per app, by app name.
    pub apps: std::collections::BTreeMap<String, AppRuleSetting>,
    /// `[notes] call_summary`.
    pub call_summary: bool,
    /// `[notes] memory`.
    pub memory_notes: bool,
    /// `[notifications]`, with times as "HH:MM", the way `notifications` takes them.
    pub notifications: NotificationsSetting,
    /// `[voice]`, with the shortcut by its config name.
    pub voice: VoiceSetting,
    /// `[shortcuts]`: which of the selected-text and snippet shortcuts are on.
    pub shortcuts: ShortcutsSetting,
    /// What each of the four global shortcuts is doing now.
    pub shortcut_status: ShortcutStatuses,
    /// The port this server listens on. Read-only: a change in config.toml
    /// takes effect after a restart.
    pub api_port: u16,
}

#[derive(Debug, Serialize)]
pub struct NotificationsSetting {
    pub enabled: bool,
    pub quiet_start: String,
    pub quiet_end: String,
}

#[derive(Debug, Serialize)]
pub struct ShortcutsSetting {
    pub selection_popup: bool,
    pub snippet_picker: bool,
    pub palette: bool,
    pub selection_popup_key: String,
    pub snippet_picker_key: String,
    pub palette_key: String,
}

#[derive(Debug, Serialize)]
pub struct VoiceSetting {
    pub mode: misa_config::DictationMode,
    pub shortcut: String,
    pub spoken_replies: bool,
}

#[derive(Debug, Serialize)]
pub struct ShortcutStatuses {
    pub dictation: ShortcutStatus,
    pub selection_popup: ShortcutStatus,
    pub snippet_picker: ShortcutStatus,
    pub palette: ShortcutStatus,
}

/// One global shortcut's key and whether it works.
#[derive(Debug, Serialize)]
pub struct ShortcutStatus {
    /// The key in the settings; `off` for dictation switched off.
    pub key: String,
    /// `ok`, `off`, `taken`, `owned_by_macos`, `invalid` or `failed`.
    pub state: &'static str,
    /// Why the shortcut does not work; empty for `ok` and `off`.
    pub message: String,
}

impl ShortcutStatus {
    fn new(key: String, status: crate::shortcuts::Status) -> Self {
        use crate::shortcuts::Status;
        let (state, message) = match status {
            Status::Registered => ("ok", String::new()),
            Status::Off => ("off", String::new()),
            Status::Taken(e) => ("taken", format!("Another app already uses this key ({e})")),
            Status::TakenByMisa(other) => ("taken", format!("Misa's {other} shortcut already uses this key")),
            Status::OwnedBySystem(owner) => ("owned_by_macos", format!("macOS already uses this key ({owner})")),
            Status::Invalid(e) => ("invalid", e),
            Status::SetupFailed(e) => ("failed", format!("Global shortcuts could not be set up ({e})")),
        };
        ShortcutStatus { key, state, message }
    }
}

/// One app's rule as the window reads it.
#[derive(Debug, Serialize)]
pub struct AppRuleSetting {
    pub record: bool,
    pub pictures: bool,
    pub call_audio: bool,
    pub instructions: String,
}

impl Settings {
    fn from_config(
        config: &UserConfig,
        api_port: u16,
        mut status: impl FnMut(crate::shortcuts::Slot, Option<misa_writing::keys::KeyCombo>) -> crate::shortcuts::Status,
    ) -> Self {
        use crate::shortcuts::Slot;
        let shortcuts = &config.shortcuts;
        let mut popup = |slot, on: bool, key: misa_writing::keys::KeyCombo| {
            ShortcutStatus::new(key.to_string(), status(slot, on.then_some(key)))
        };
        let shortcut_status = ShortcutStatuses {
            selection_popup: popup(Slot::Selection, shortcuts.selection_popup, shortcuts.selection_popup_key),
            snippet_picker: popup(Slot::Snippets, shortcuts.snippet_picker, shortcuts.snippet_picker_key),
            palette: popup(Slot::Palette, shortcuts.palette, shortcuts.palette_key),
            dictation: ShortcutStatus::new(config.voice.shortcut.name(), status(Slot::Dictation, config.voice.shortcut.0)),
        };
        let keep = |days: KeepDays| days.days().map_or(Value::from("forever"), Value::from);
        Settings {
            capture_mode: match config.capture_mode {
                CaptureMode::Changes => "changes",
                CaptureMode::Continuous => "continuous",
            },
            keep_media_days: keep(config.keep_media_days),
            keep_text_days: keep(config.keep_text_days),
            transcript_language: config.transcript_language.name(),
            menu_bar_icon_active: config.menu_bar_icon_active.name(),
            menu_bar_icon_inactive: config.menu_bar_icon_inactive.name(),
            start_at_login: config.start_at_login,
            notes_runner: config.notes_runner.name(),
            spoken_languages: config.spoken_languages.iter().map(|l| l.to_string()).collect(),
            excluded_apps: config.excluded_apps.clone(),
            built_in_excluded_apps: DEFAULT_EXCLUDED_APPS,
            continuous_interval_seconds: config.continuous_interval_s,
            search_by_meaning: config.search_by_meaning,
            agent_tools: config.agent_tools.clone(),
            apps: config
                .apps
                .iter()
                .map(|(app, rule)| {
                    let setting = AppRuleSetting {
                        record: rule.record,
                        pictures: rule.pictures,
                        call_audio: rule.call_audio,
                        instructions: rule.instructions.clone(),
                    };
                    (app.clone(), setting)
                })
                .collect(),
            call_summary: config.call_summary,
            memory_notes: config.memory_notes,
            notifications: NotificationsSetting {
                enabled: config.notifications.enabled,
                quiet_start: misa_config::format_time_of_day(config.notifications.quiet_start),
                quiet_end: misa_config::format_time_of_day(config.notifications.quiet_end),
            },
            voice: VoiceSetting { mode: config.voice.mode, shortcut: config.voice.shortcut.name(), spoken_replies: config.voice.spoken_replies },
            shortcuts: ShortcutsSetting {
                selection_popup: config.shortcuts.selection_popup,
                snippet_picker: config.shortcuts.snippet_picker,
                palette: config.shortcuts.palette,
                selection_popup_key: config.shortcuts.selection_popup_key.to_string(),
                snippet_picker_key: config.shortcuts.snippet_picker_key.to_string(),
                palette_key: config.shortcuts.palette_key.to_string(),
            },
            shortcut_status,
            api_port,
        }
    }
}

/// The database facts `misa status` and `misa doctor` show, read with the key
/// this process holds, so those commands never read the keychain while Misa runs.
#[derive(Deserialize)]
pub struct AgentReadsQuery {
    days: Option<i64>,
}

/// `GET /control/timings`: how long each step of recording takes on
/// average, for the window's Health page. A step that has not run yet is
/// null, because an average of nothing is not zero.
pub async fn timings(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let vision = state.vision_metrics.snapshot();
    let audio = state.audio_metrics.snapshot();
    let waiting = if state.audio_disabled {
        0
    } else {
        crate::routes::health::get_audio_reconciliation_backlog(&state, misa_time::Utc::now())
            .await
            .map_or(0, |(count, _)| count)
    };
    Json(serde_json::json!({
        "text_reading_ms": (vision.ocr_completed > 0).then_some(vision.avg_ocr_latency_ms),
        "database_write_ms": (vision.frames_db_written > 0).then_some(vision.avg_db_latency_ms),
        "first_picture_ms": vision.time_to_first_frame_ms,
        "speech_to_text_ms": audio.avg_transcription_ms,
        "segments_waiting": waiting,
    }))
}

/// `GET /control/agent-reads?days=N`: the newest reads of the last N days
/// (default 7), at most 500.
pub async fn agent_reads(
    State(state): State<Arc<AppState>>,
    axum::extract::Query(query): axum::extract::Query<AgentReadsQuery>,
) -> Response {
    let Some(dir) = state.recorder_control.as_ref().map(|control| control.data_dir.clone()) else {
        return (StatusCode::SERVICE_UNAVAILABLE, "this program keeps no agent-read log").into_response();
    };
    let days = query.days.unwrap_or(7);
    match tokio::task::spawn_blocking(move || crate::agent_reads::recent(&dir, days, 500)).await {
        Ok(reads) => Json(serde_json::json!({ "reads": reads })).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, format!("reading the agent-read log stopped: {e}")).into_response(),
    }
}

pub async fn data_facts(State(state): State<Arc<AppState>>) -> Result<Json<crate::data_facts::DataFacts>, (StatusCode, String)> {
    let failed = |e: anyhow::Error| (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}"));
    let mut conn = state.db.pool.acquire().await.map_err(|e| failed(e.into()))?;
    crate::data_facts::read(&mut conn).await.map(Json).map_err(failed)
}

pub async fn control_state(State(state): State<Arc<AppState>>) -> Json<ControlState> {
    let snapshot = live_settings::menu_snapshot();
    Json(ControlState {
        paused: live_settings::user_paused(),
        status: snapshot.as_ref().map(|s| s.status_line.clone()),
        login_item: snapshot.map(|s| match s.login_item {
            LoginItemState::On => "on",
            LoginItemState::NeedsApproval => "needs_approval",
            LoginItemState::Off => "off",
        }),
        last_note_failure: live_settings::last_note_failure(),
        settings: live_settings::current_config()
            .map(|config| Settings::from_config(&config, state.api_port, crate::shortcuts::status)),
        ask: state.recorder_control.as_ref().map(|control| {
            let (runner, _, blocked) = job_readiness(&control.data_dir, ModelJob::Ask);
            AskReadiness { runner: runner.name(), blocked }
        }),
        chat: state.recorder_control.as_ref().map(|control| {
            let (runner, _, blocked) = job_readiness(&control.data_dir, ModelJob::Chat);
            AskReadiness { runner: runner.name(), blocked }
        }),
        plugins_off: registry_of(&state).map_or_else(
            |_| Vec::new(),
            |registry| {
                registry
                    .list()
                    .into_iter()
                    .filter(|plugin| matches!(plugin.state, misa_plugin::PluginState::Disabled { .. }))
                    .map(|plugin| plugin.id)
                    .collect()
            },
        ),
    })
}

#[derive(Deserialize)]
pub struct RecordingRequest {
    pub on: bool,
}

/// Start or Stop, as in the menu.
pub async fn set_recording(
    State(state): State<Arc<AppState>>,
    Json(request): Json<RecordingRequest>,
) -> Response {
    let choice = if request.on { MenuChoice::Resume } else { MenuChoice::Pause };
    act(&state, "recording", move |data_dir, controls| {
        apply_menu_choice(data_dir, choice, controls)
    })
    .await
}

/// Starts the chat mic. Only one clip records at a time, shared with the
/// dictation shortcut.
pub async fn start_voice() -> Response {
    let Some(dictation) = crate::voice::service() else {
        return json_error(StatusCode::SERVICE_UNAVAILABLE, "dictation is not running in this program");
    };
    match tokio::task::spawn_blocking(move || dictation.start(crate::voice::Caller::Chat)).await {
        Ok(Ok(())) => Json(serde_json::json!({ "listening": true })).into_response(),
        Ok(Err(e)) if e.is::<crate::voice::AlreadyListening>() => json_error(StatusCode::CONFLICT, "already listening"),
        Ok(Err(e)) => json_error(StatusCode::INTERNAL_SERVER_ERROR, &format!("could not start listening: {e}")),
        Err(e) => json_error(StatusCode::INTERNAL_SERVER_ERROR, &format!("dictation stopped with a crash: {e}")),
    }
}

/// Stops the chat mic and returns the text; `null` when nothing was said or
/// nothing was recording.
pub async fn stop_voice() -> Response {
    let Some(dictation) = crate::voice::service() else {
        return json_error(StatusCode::SERVICE_UNAVAILABLE, "dictation is not running in this program");
    };
    match tokio::task::spawn_blocking(move || dictation.stop(crate::voice::Caller::Chat)).await {
        Ok(Ok(text)) => Json(serde_json::json!({ "text": text })).into_response(),
        Ok(Err(e)) => json_error(StatusCode::INTERNAL_SERVER_ERROR, &format!("could not turn the clip into text: {e}")),
        Err(e) => json_error(StatusCode::INTERNAL_SERVER_ERROR, &format!("dictation stopped with a crash: {e}")),
    }
}

#[derive(Deserialize)]
pub struct SettingRequest {
    pub kind: String,
    pub value: Value,
}

/// One settings change, saved and handed to the recorder as the menu does.
pub async fn change_setting(
    State(state): State<Arc<AppState>>,
    Json(request): Json<SettingRequest>,
) -> Response {
    let Some(kind) = SETTING_KINDS.into_iter().find(|kind| *kind == request.kind) else {
        let message = format!(
            "unknown setting kind; known kinds: {}",
            SETTING_KINDS.join(", ")
        );
        return json_error(StatusCode::BAD_REQUEST, &message);
    };
    let change = match config_change(kind, &request.value) {
        Ok(change) => change,
        Err(message) => return json_error(StatusCode::BAD_REQUEST, &message),
    };
    act(&state, kind, move |data_dir, controls| {
        apply_menu_choice(data_dir, MenuChoice::Change(change), controls)
    })
    .await
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IconStateRequest {
    Active,
    Inactive,
}

#[derive(Deserialize)]
pub struct IconImageRequest {
    pub state: IconStateRequest,
    pub source_path: PathBuf,
}

/// The menu's "Choose image...", with the file already picked by the window.
pub async fn use_menu_icon_image(
    State(state): State<Arc<AppState>>,
    Json(request): Json<IconImageRequest>,
) -> Response {
    let (kind, icon_state) = match request.state {
        IconStateRequest::Active => ("menu_bar_icon_active", IconState::Active),
        IconStateRequest::Inactive => ("menu_bar_icon_inactive", IconState::Inactive),
    };
    act(&state, kind, move |data_dir, controls| {
        use_icon_image(data_dir, icon_state, &request.source_path, controls)
    })
    .await
}

#[derive(Deserialize)]
pub struct WindowRequest {
    /// The section to open on, as the window takes it after `--section`.
    pub section: Option<String>,
    /// The process id of the window asking: it quits once it has asked, so
    /// it does not count as an open window.
    pub replacing: Option<i32>,
}

/// Opens the window as the menu does, with the data key handed to it. A
/// window opened from Finder or the Dock asks for this instead of reading
/// the keychain. The key itself never goes over this route.
pub async fn open_window(
    State(state): State<Arc<AppState>>,
    Json(request): Json<WindowRequest>,
) -> Response {
    if let Some(section) = &request.section {
        let plain = !section.is_empty() && section.len() <= 32 && section.bytes().all(|b| b.is_ascii_lowercase() || b == b'-');
        if !plain {
            return json_error(StatusCode::BAD_REQUEST, "a section is lowercase letters and hyphens");
        }
    }
    act(&state, "window", move |data_dir, controls| {
        let data_dir = std::path::absolute(data_dir)
            .map_err(|e| format!("no full path for {}: {}", data_dir.display(), e))?;
        controls.open_timeline(&data_dir, request.section.as_deref(), request.replacing)
    })
    .await
}

/// Quit Misa, as in the menu.
pub async fn quit(State(state): State<Arc<AppState>>) -> Response {
    act(&state, "quit", |data_dir, controls| {
        apply_menu_choice(data_dir, MenuChoice::Quit, controls)
    })
    .await
}

/// Runs one change with the menu's controls, off the async threads because
/// it writes config.toml. Logs the kind, never the value: excluded app names
/// and file paths are private.
async fn act(
    state: &AppState,
    kind: &'static str,
    change: impl FnOnce(&Path, &(dyn RecorderControls + Send + Sync)) -> Result<(), String>
        + Send
        + 'static,
) -> Response {
    let Some(control) = state.recorder_control.clone() else {
        return json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "this server has no recorder to control",
        );
    };
    let outcome =
        tokio::task::spawn_blocking(move || change(&control.data_dir, &*control.controls)).await;
    match outcome {
        Ok(Ok(())) => {
            tracing::info!("control: changed {kind}, source window");
            Json(serde_json::json!({ "ok": true })).into_response()
        }
        Ok(Err(message)) => json_error(StatusCode::BAD_REQUEST, &message),
        Err(e) => json_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("the change stopped before it finished: {e}"),
        ),
    }
}

/// Turns one `/control/settings` value into its `ConfigChange`. Only the
/// type is checked here; `save_config_change` checks ranges and rules with
/// the same parser that reads config.toml.
fn config_change(kind: &str, value: &Value) -> Result<ConfigChange, String> {
    let text = || {
        value
            .as_str()
            .ok_or_else(|| format!("{kind} must be a string"))
    };
    let flag = || value.as_bool().ok_or_else(|| format!("{kind} must be true or false"));
    let keep_days = || match value {
        Value::String(s) if s == "forever" => Ok(KeepDays::Forever),
        _ => value
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .map(KeepDays::Days)
            .ok_or_else(|| format!("{kind} must be a number of days, or \"forever\"")),
    };
    let language = |name: &str| {
        name.parse::<Language>()
            .map_err(|e| format!("{kind}: {e}"))
    };
    let built_in_icon = || {
        let name = text()?;
        MenuBarIcon::BUILT_IN
            .into_iter()
            .find(|icon| icon.name() == name)
            .ok_or_else(|| {
                format!("{kind} must be a built-in icon name; images go to /control/menu-icon-image")
            })
    };
    Ok(match kind {
        "capture_mode" => ConfigChange::CaptureMode(match text()? {
            "changes" => CaptureMode::Changes,
            "continuous" => CaptureMode::Continuous,
            _ => return Err(format!("{kind} must be changes or continuous")),
        }),
        "keep_media_days" => ConfigChange::KeepMediaDays(keep_days()?),
        "keep_text_days" => ConfigChange::KeepTextDays(keep_days()?),
        "transcript_language" => ConfigChange::TranscriptLanguage(match text()? {
            "spoken" => TranscriptLanguage::Spoken,
            name => TranscriptLanguage::Always(language(name)?),
        }),
        "menu_bar_icon_active" => ConfigChange::MenuBarIconActive(built_in_icon()?),
        "menu_bar_icon_inactive" => ConfigChange::MenuBarIconInactive(built_in_icon()?),
        "start_at_login" => ConfigChange::StartAtLogin(flag()?),
        "notes_runner" => {
            let name = text()?;
            let runner = NotesRunner::ALL.into_iter().find(|runner| runner.name() == name);
            ConfigChange::NotesRunner(runner.ok_or_else(|| {
                format!("{kind} must be none, ollama, claude, codex or opencode")
            })?)
        }
        "spoken_languages" => {
            let message = || format!("{kind} must be a list of languages");
            let names = value.as_array().ok_or_else(message)?;
            let languages = names
                .iter()
                .map(|name| language(name.as_str().ok_or_else(message)?))
                .collect::<Result<_, _>>()?;
            ConfigChange::SpokenLanguages(languages)
        }
        "excluded_apps_added" => ConfigChange::ExcludedAppsAdded(text()?.to_string()),
        "excluded_apps_removed" => ConfigChange::ExcludedAppsRemoved(text()?.to_string()),
        "continuous_interval_seconds" => ConfigChange::ContinuousIntervalSeconds(
            value
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or_else(|| format!("{kind} must be 1 to 60"))?,
        ),
        "search_by_meaning" => ConfigChange::SearchByMeaning(flag()?),
        "agent_tool_allowed" => {
            let field = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_string);
            let message = || format!("{kind} must be {{\"agent\": name, \"tool\": name, \"allowed\": true or false}}");
            ConfigChange::AgentToolAllowed {
                agent: field("agent").ok_or_else(message)?,
                tool: field("tool").ok_or_else(message)?,
                allowed: value.get("allowed").and_then(Value::as_bool).ok_or_else(message)?,
            }
        }
        "app_rule" => {
            let message = || {
                format!(
                    "{kind} must be {{\"app\": name, \"record\", \"pictures\", \"call_audio\": true or false, \"instructions\": text}}"
                )
            };
            let switch = |key: &str| value.get(key).and_then(Value::as_bool).ok_or_else(message);
            let instructions = match value.get("instructions") {
                None | Some(Value::Null) => String::new(),
                Some(text) => text.as_str().ok_or_else(message)?.to_string(),
            };
            ConfigChange::AppRule {
                app: value.get("app").and_then(Value::as_str).ok_or_else(message)?.to_string(),
                rule: misa_config::AppRule {
                    record: switch("record")?,
                    pictures: switch("pictures")?,
                    call_audio: switch("call_audio")?,
                    instructions,
                },
            }
        }
        "app_rule_removed" => ConfigChange::AppRuleRemoved(text()?.to_string()),
        "call_summary" => ConfigChange::CallSummary(flag()?),
        "memory_notes" => ConfigChange::MemoryNotes(flag()?),
        "notifications" => {
            let message = || format!("{kind} must be {{\"enabled\": true or false, \"quiet_start\", \"quiet_end\": \"HH:MM\"}}");
            let time = |key: &str| {
                value.get(key).and_then(Value::as_str).and_then(misa_config::parse_time_of_day).ok_or_else(message)
            };
            ConfigChange::Notifications(misa_config::Notifications {
                enabled: value.get("enabled").and_then(Value::as_bool).ok_or_else(message)?,
                quiet_start: time("quiet_start")?,
                quiet_end: time("quiet_end")?,
            })
        }
        "voice" => {
            let message = || format!("{kind} must be {{\"shortcut\": a key such as \"Control+Option+D\" or \"off\", \"spoken_replies\": true or false}}");
            let shortcut = value.get("shortcut").and_then(Value::as_str).ok_or_else(message)?;
            ConfigChange::Voice(misa_config::Voice {
                mode: match value.get("mode") {
                    Some(mode) => serde_json::from_value(mode.clone()).map_err(|_| "voice.mode must be hold, auto or toggle")?,
                    None => crate::live_settings::current_config().map(|c| c.voice.mode).unwrap_or_default(),
                },
                shortcut: misa_config::DictationKey::parse(shortcut).map_err(|e| format!("{kind}.shortcut: {e}"))?,
                spoken_replies: value.get("spoken_replies").and_then(Value::as_bool).ok_or_else(message)?,
            })
        }
        "shortcuts" => {
            let message = || format!("{kind} must be {{\"selection_popup\": true or false, \"snippet_picker\": true or false}}, plus \"palette\" and the three keys (such as \"palette_key\": \"Option+Command+C\") when they change");
            // A name the request leaves out keeps the value in use.
            let current = crate::live_settings::current_config().map(|config| config.shortcuts).unwrap_or_default();
            let key = |name: &str, current: misa_writing::keys::KeyCombo| match value.get(name) {
                None => Ok(current),
                Some(text) => text
                    .as_str()
                    .ok_or_else(message)
                    .and_then(|text| text.parse().map_err(|e| format!("{kind}.{name}: {e}"))),
            };
            let shortcuts = misa_config::Shortcuts {
                selection_popup: value.get("selection_popup").and_then(Value::as_bool).ok_or_else(message)?,
                snippet_picker: value.get("snippet_picker").and_then(Value::as_bool).ok_or_else(message)?,
                palette: match value.get("palette") {
                    None => current.palette,
                    Some(on) => on.as_bool().ok_or_else(message)?,
                },
                selection_popup_key: key("selection_popup_key", current.selection_popup_key)?,
                snippet_picker_key: key("snippet_picker_key", current.snippet_picker_key)?,
                palette_key: key("palette_key", current.palette_key)?,
            };
            shortcuts.check().map_err(|e| e.to_string())?;
            ConfigChange::Shortcuts(shortcuts)
        }
        _ => return Err(format!("unknown setting kind {kind}")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn every_setting_kind_maps_to_its_config_change() {
        let cases = [
            ("capture_mode", json!("continuous"), ConfigChange::CaptureMode(CaptureMode::Continuous)),
            ("keep_media_days", json!(30), ConfigChange::KeepMediaDays(KeepDays::Days(30))),
            ("keep_text_days", json!("forever"), ConfigChange::KeepTextDays(KeepDays::Forever)),
            (
                "transcript_language",
                json!("hindi"),
                ConfigChange::TranscriptLanguage(TranscriptLanguage::Always(Language::Hindi)),
            ),
            ("menu_bar_icon_active", json!("eye"), ConfigChange::MenuBarIconActive(MenuBarIcon::Eye)),
            (
                "menu_bar_icon_inactive",
                json!("circle-empty"),
                ConfigChange::MenuBarIconInactive(MenuBarIcon::CircleEmpty),
            ),
            ("start_at_login", json!(false), ConfigChange::StartAtLogin(false)),
            ("notes_runner", json!("codex"), ConfigChange::NotesRunner(NotesRunner::Codex)),
            (
                "spoken_languages",
                json!(["english", "hindi"]),
                ConfigChange::SpokenLanguages(vec![Language::English, Language::Hindi]),
            ),
            ("excluded_apps_added", json!("Signal"), ConfigChange::ExcludedAppsAdded("Signal".into())),
            ("excluded_apps_removed", json!("Signal"), ConfigChange::ExcludedAppsRemoved("Signal".into())),
            ("continuous_interval_seconds", json!(5), ConfigChange::ContinuousIntervalSeconds(5)),
            ("search_by_meaning", json!(false), ConfigChange::SearchByMeaning(false)),
            (
                "agent_tool_allowed",
                json!({"agent": "codex-mcp-client", "tool": "search", "allowed": false}),
                ConfigChange::AgentToolAllowed { agent: "codex-mcp-client".into(), tool: "search".into(), allowed: false },
            ),
            (
                "app_rule",
                json!({"app": "Slack", "record": true, "pictures": false, "call_audio": true, "instructions": "Work chat"}),
                ConfigChange::AppRule {
                    app: "Slack".into(),
                    rule: misa_config::AppRule {
                        record: true,
                        pictures: false,
                        call_audio: true,
                        instructions: "Work chat".into(),
                    },
                },
            ),
            ("app_rule_removed", json!("Slack"), ConfigChange::AppRuleRemoved("Slack".into())),
            ("call_summary", json!(false), ConfigChange::CallSummary(false)),
            ("memory_notes", json!(false), ConfigChange::MemoryNotes(false)),
            (
                "notifications",
                json!({"enabled": true, "quiet_start": "23:00", "quiet_end": "07:30"}),
                ConfigChange::Notifications(misa_config::Notifications {
                    enabled: true,
                    quiet_start: 23 * 60,
                    quiet_end: 7 * 60 + 30,
                }),
            ),
            (
                "voice",
                json!({"shortcut": "ctrl+option+d", "spoken_replies": true}),
                ConfigChange::Voice(misa_config::Voice {
                    shortcut: misa_config::DictationKey::parse("Control+Option+D").unwrap(),
                    mode: misa_config::DictationMode::Hold,
                    spoken_replies: true,
                }),
            ),
            (
                "shortcuts",
                json!({"selection_popup": false, "snippet_picker": true}),
                ConfigChange::Shortcuts(misa_config::Shortcuts { selection_popup: false, snippet_picker: true, ..Default::default() }),
            ),
        ];
        let kinds: Vec<&str> = cases.iter().map(|(kind, _, _)| *kind).collect();
        assert_eq!(kinds, SETTING_KINDS);
        for (kind, value, expected) in cases {
            assert_eq!(config_change(kind, &value), Ok(expected), "{kind}");
        }
    }

    #[test]
    fn the_dictation_shortcut_is_any_key_with_a_modifier_or_off() {
        let voice = |shortcut: &str| config_change("voice", &json!({"shortcut": shortcut, "spoken_replies": false}));
        let saved = |shortcut: &str| match voice(shortcut) {
            Ok(ConfigChange::Voice(voice)) => voice.shortcut.name(),
            other => panic!("{shortcut}: {other:?}"),
        };
        assert_eq!(saved("Shift+Command+F5"), "Shift+Command+F5");
        assert_eq!(saved("ctrl+shift+space"), "Control+Shift+Space");
        assert_eq!(saved("off"), "off");
        assert_eq!(
            voice("Space"),
            Err("voice.shortcut: \"Space\" needs Control, Option or Command, or it would take the key from every app".to_string())
        );
        assert!(voice("Control+Nope").unwrap_err().starts_with("voice.shortcut: key \"Control+Nope\""));
        assert_eq!(
            config_change("voice", &json!({"shortcut": 1, "spoken_replies": false})),
            Err("voice must be {\"shortcut\": a key such as \"Control+Option+D\" or \"off\", \"spoken_replies\": true or false}".to_string())
        );
    }

    #[test]
    fn the_settings_say_what_each_shortcut_is_doing() {
        use crate::shortcuts::{Slot, Status};
        let config = UserConfig {
            shortcuts: misa_config::Shortcuts { snippet_picker: false, ..Default::default() },
            ..UserConfig::default()
        };
        let mut asked = Vec::new();
        let settings = Settings::from_config(&config, 1, |slot, key| {
            asked.push((slot, key.map(|key| key.to_string())));
            match slot {
                Slot::Dictation => Status::OwnedBySystem("Finder search window".into()),
                Slot::Selection => Status::Registered,
                Slot::Snippets => Status::Off,
                Slot::Palette => Status::Taken("HotKey already registered".into()),
                Slot::Assist | Slot::Talk => unreachable!("Assist shortcuts are session settings"),
                Slot::Rewrite => unreachable!("rewriting uses per-dictation preferences"),
            }
        });
        assert_eq!(
            serde_json::to_value(&settings.shortcut_status).unwrap(),
            json!({
                "dictation": {"key": "Control+Option+D", "state": "owned_by_macos", "message": "macOS already uses this key (Finder search window)"},
                "selection_popup": {"key": "Control+Option+S", "state": "ok", "message": ""},
                "snippet_picker": {"key": "Control+Option+V", "state": "off", "message": ""},
                "palette": {"key": "Option+Command+C", "state": "taken", "message": "Another app already uses this key (HotKey already registered)"},
            })
        );
        assert_eq!(
            asked,
            [
                (Slot::Selection, Some("Control+Option+S".to_string())),
                (Slot::Snippets, None),
                (Slot::Palette, Some("Option+Command+C".to_string())),
                (Slot::Dictation, Some("Control+Option+D".to_string())),
            ]
        );
    }

    #[test]
    fn a_shortcut_that_cannot_be_set_says_why() {
        use crate::shortcuts::Status;
        let said = |status| {
            let status = ShortcutStatus::new("Control+Option+S".into(), status);
            (status.state, status.message)
        };
        assert_eq!(said(Status::Invalid("it can't be a global shortcut".into())), ("invalid", "it can't be a global shortcut".to_string()));
        assert_eq!(
            said(Status::SetupFailed("no event loop".into())),
            ("failed", "Global shortcuts could not be set up (no event loop)".to_string())
        );
    }

    #[test]
    fn chat_with_nothing_chosen_uses_what_ask_resolves_to() {
        let mut models = ModelsConfig::default();
        models.ask = misa_config::ModelChoice { runner: Some(NotesRunner::Claude), model: Some("opus".into()) };
        assert_eq!(
            job_runner_and_model(ModelJob::Chat, &models, None),
            (NotesRunner::Claude, Some("opus".to_string()))
        );
        models.chat = misa_config::ModelChoice { runner: Some(NotesRunner::Codex), model: None };
        assert_eq!(job_runner_and_model(ModelJob::Chat, &models, None), (NotesRunner::Codex, None));
    }

    #[test]
    fn a_notes_job_takes_ollama_s_model_from_job_md_but_never_its_runner() {
        let folder = tempfile::tempdir().unwrap();
        let job = folder.path().join("jobs/daily-note");
        std::fs::create_dir_all(&job).unwrap();
        std::fs::write(job.join("job.md"), "---\nschedule: \"18:00\"\nenabled: true\nrunner: claude\nmodel: gemma4:12b\n---\nWrite.\n").unwrap();

        assert_eq!(
            job_readiness_on(folder.path(), ModelJob::Notes, NotesRunner::Ollama),
            (NotesRunner::Ollama, Some("gemma4:12b".to_string()), None)
        );
        let (runner, model, blocked) = job_readiness_on(folder.path(), ModelJob::Notes, NotesRunner::None);
        assert_eq!((runner, model, blocked.is_some()), (NotesRunner::None, None, true));

        std::fs::remove_file(job.join("job.md")).unwrap();
        let (runner, model, blocked) = job_readiness_on(folder.path(), ModelJob::Notes, NotesRunner::Ollama);
        assert_eq!((runner, model), (NotesRunner::Ollama, None));
        assert_eq!(blocked, Some("Ollama needs a model: choose one in Settings, AI models"));
    }

    #[test]
    fn a_value_of_the_wrong_type_is_refused() {
        for (kind, value) in [
            ("capture_mode", json!("sometimes")),
            ("keep_media_days", json!(-1)),
            ("transcript_language", json!("klingon")),
            ("menu_bar_icon_active", json!("/tmp/icon.png")),
            ("notes_runner", json!("gpt")),
            ("spoken_languages", json!("english")),
            ("excluded_apps_added", json!(3)),
            ("continuous_interval_seconds", json!("fast")),
            ("search_by_meaning", json!("yes")),
            ("app_rule", json!({"record": true, "pictures": true, "call_audio": true})),
            ("app_rule", json!({"app": "Slack", "record": true, "pictures": "no", "call_audio": true})),
            ("app_rule", json!({"app": "Slack", "record": true, "pictures": true})),
            ("app_rule_removed", json!(3)),
        ] {
            assert!(config_change(kind, &value).is_err(), "{kind} {value}");
        }
    }
}

/// How many moments Ask hands to the runner, the most `/search` returns on one
/// page that still fits a local model's prompt.
pub const ASK_MOMENTS: u32 = 20;
/// The most characters of one moment's text in the prompt, so one long page
/// cannot push the others out of a local model's context.
pub const ASK_MOMENT_CHARS: usize = 1500;
/// How long the runner may take to answer.
pub const ASK_TIMEOUT: Duration = Duration::from_secs(120);
/// The first line of every Ask prompt.
pub const ASK_FIRST_LINE: &str = "Answer from the recorded moments below.";

/// True while one Ask runs. A second Ask gets 409 instead of starting a
/// second agent program.
static ASKING: AtomicBool = AtomicBool::new(false);

struct AskTurn;

impl AskTurn {
    fn take() -> Option<Self> {
        ASKING
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| AskTurn)
    }
}

impl Drop for AskTurn {
    fn drop(&mut self) {
        ASKING.store(false, Ordering::Release);
    }
}

#[derive(Deserialize)]
pub struct AskRequest {
    pub question: String,
    /// The notes runner the window showed, and confirmed for a cloud one.
    /// A different live runner means the text would go somewhere the user
    /// did not agree to, so the question is refused.
    pub runner: String,
}

/// Answers a question from the recorded moments with the notes runner. The
/// runner gets the question and the text of the top moments, never pictures.
/// The reply carries the moments too, so the window can show its sources.
pub async fn ask(State(state): State<Arc<AppState>>, Json(request): Json<AskRequest>) -> Response {
    let Some(control) = state.recorder_control.clone() else {
        return json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "this server has no recorder to control",
        );
    };
    let question = request.question.trim();
    if question.is_empty() {
        return json_error(StatusCode::BAD_REQUEST, "type a question first");
    }
    let (runner, model, blocked) = job_readiness(&control.data_dir, ModelJob::Ask);
    if let Some(reason) = blocked {
        return json_error(StatusCode::BAD_REQUEST, reason);
    }
    if request.runner != runner.name() {
        return json_error(
            StatusCode::CONFLICT,
            &format!("Ask's runner changed to {}. Check it and ask again.", runner.name()),
        );
    }
    let Some(_turn) = AskTurn::take() else {
        return json_error(StatusCode::CONFLICT, "another question is still being answered");
    };
    let found = match crate::routes::search::search_for_question(&state, question, ASK_MOMENTS).await {
        Ok(found) => found,
        Err((status, body)) => return (status, body).into_response(),
    };
    let moments = ask_moments(found.data);
    let prompt = ask_prompt(question, &moments);
    let work_dir = match tempfile::Builder::new().prefix("misa-ask-").tempdir() {
        Ok(dir) => dir,
        Err(e) => {
            return json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                &format!("could not make a folder for the runner: {e}"),
            )
        }
    };
    let reply = misa_jobs::runner::run_runner(
        runner,
        model.as_deref(),
        &prompt,
        &control.runner_programs,
        work_dir.path(),
        ASK_TIMEOUT,
    )
    .await;
    match reply {
        Ok(answer) => {
            tracing::info!(
                "control: answered a question with {} from {} moments",
                runner.name(),
                moments.len()
            );
            Json(serde_json::json!({ "answer": answer.trim(), "data": moments }))
                .into_response()
        }
        Err(fault) => {
            tracing::warn!("control: {} could not answer a question", runner.name());
            json_error(StatusCode::BAD_GATEWAY, &fault.message)
        }
    }
}

/// The model the daily note job names, which Ask uses too.
fn daily_note_job(data_dir: &Path) -> Option<misa_jobs::JobFile> {
    let text = std::fs::read_to_string(data_dir.join("jobs/daily-note/job.md")).ok()?;
    misa_jobs::parse_job_file("daily-note", &text).ok()
}

/// The moments Ask sends to the runner: screen and call text only. The reply
/// lists the same moments, so its sources are exactly what the runner read.
pub fn ask_moments(
    found: Vec<crate::routes::content::ContentItem>,
) -> Vec<crate::routes::content::ContentItem> {
    use crate::routes::content::ContentItem;
    found
        .into_iter()
        .filter(|moment| matches!(moment, ContentItem::OCR(_) | ContentItem::Audio(_)))
        .collect()
}

/// The prompt Ask sends: a fixed first line, the question, then one line per
/// moment with its time, where it came from, and its text.
pub fn ask_prompt(question: &str, moments: &[crate::routes::content::ContentItem]) -> String {
    use crate::routes::content::ContentItem;
    let mut prompt = format!(
        "{ASK_FIRST_LINE} If they do not hold the answer, say so.\n\nQuestion: {question}\n\nMoments:\n"
    );
    for moment in moments {
        let (at, place, text) = match moment {
            ContentItem::OCR(screen) => (screen.timestamp.to_rfc3339(), screen.app_name.as_str(), screen.text.as_str()),
            ContentItem::Audio(call) => (call.timestamp.to_rfc3339(), "Call", call.transcription.as_str()),
            _ => continue,
        };
        let text: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let text: String = text.chars().take(ASK_MOMENT_CHARS).collect();
        prompt.push_str(&format!("- {at} | {place} | {text}\n"));
    }
    prompt
}

/// The plugin that serves these routes. Turning it off from here would leave
/// the window no way to turn anything back on.
const CONTROL_PLUGIN: &str = "control";

fn registry_of(state: &AppState) -> Result<Arc<crate::plugins::EngineRegistry>, Response> {
    state
        .registry
        .upgrade()
        .ok_or_else(|| json_error(StatusCode::SERVICE_UNAVAILABLE, "Misa is shutting down"))
}

/// `GET /control/plugins`: every plugin, with its state and what it may use.
pub async fn list_plugins(State(state): State<Arc<AppState>>) -> Response {
    match registry_of(&state) {
        Ok(registry) => Json(serde_json::json!({ "plugins": registry.list() })).into_response(),
        Err(response) => response,
    }
}

/// `POST /control/plugins/{id}/enable|disable`: saves the choice to
/// config.toml, then turns the plugin on or off now.
pub async fn switch_plugin(
    State(state): State<Arc<AppState>>,
    axum::extract::Path((id, action)): axum::extract::Path<(String, String)>,
) -> Response {
    let enabled = match action.as_str() {
        "enable" => true,
        "disable" => false,
        _ => return json_error(StatusCode::NOT_FOUND, "the action must be enable or disable"),
    };
    let registry = match registry_of(&state) {
        Ok(registry) => registry,
        Err(response) => return response,
    };
    if !registry.list().iter().any(|plugin| plugin.id == id) {
        return json_error(StatusCode::NOT_FOUND, &format!("no plugin {id:?}"));
    }
    if !enabled && id == CONTROL_PLUGIN {
        return json_error(
            StatusCode::CONFLICT,
            "the window controls cannot be turned off from the window; set `control = false` under [plugins] in config.toml",
        );
    }
    let change = ConfigChange::PluginEnabled { id: id.clone(), enabled };
    let saved = act(&state, "plugin", move |data_dir, controls| {
        apply_menu_choice(data_dir, MenuChoice::Change(change), controls)
    })
    .await;
    if !saved.status().is_success() {
        return saved;
    }
    let outcome = if enabled { registry.enable(&id).await } else { registry.disable(&id, "user").await };
    match outcome {
        Ok(()) => Json(serde_json::json!({ "ok": true })).into_response(),
        // The switch is saved; it applies when Misa next starts.
        Err(e) if e.downcast_ref::<misa_plugin::SwitchNeedsRestart>().is_some() => {
            Json(serde_json::json!({ "ok": true, "after_restart": true })).into_response()
        }
        Err(e) => json_error(StatusCode::INTERNAL_SERVER_ERROR, &format!("{e:#}")),
    }
}

#[derive(Deserialize)]
pub struct JobsQuery {
    pub state: Option<String>,
    pub limit: Option<u32>,
}

fn queue_of(state: &AppState) -> Result<misa_jobs::queue::Queue, Response> {
    state
        .job_queue
        .clone()
        .ok_or_else(|| json_error(StatusCode::SERVICE_UNAVAILABLE, "this server runs no jobs"))
}

/// `GET /control/jobs?state=failed&limit=50`: the newest jobs first.
pub async fn list_jobs(
    State(state): State<Arc<AppState>>,
    axum::extract::Query(query): axum::extract::Query<JobsQuery>,
) -> Response {
    let queue = match queue_of(&state) {
        Ok(queue) => queue,
        Err(response) => return response,
    };
    let filter = match query.state.as_deref().map(misa_jobs::queue::JobState::parse).transpose() {
        Ok(filter) => filter,
        Err(e) => return json_error(StatusCode::BAD_REQUEST, &format!("{e:#}")),
    };
    let limit = query.limit.unwrap_or(50).clamp(1, 500);
    match queue.list(filter, limit).await {
        Ok(jobs) => Json(serde_json::json!({ "jobs": jobs })).into_response(),
        Err(e) => json_error(StatusCode::INTERNAL_SERVER_ERROR, &format!("{e:#}")),
    }
}

/// `POST /control/jobs/{id}/cancel|retry`. 409 when the job is not in a
/// state that allows it: only a queued or running job can be cancelled, and
/// only a failed or cancelled job can be retried.
pub async fn act_on_job(
    State(state): State<Arc<AppState>>,
    axum::extract::Path((id, action)): axum::extract::Path<(i64, String)>,
) -> Response {
    let queue = match queue_of(&state) {
        Ok(queue) => queue,
        Err(response) => return response,
    };
    let now = misa_jobs::worker::now_ms();
    // A chat reply's job only answers while its chat still waits for it; the
    // chat's own Retry starts a new wait and a new job.
    if action == "retry" {
        match queue.kind_of(id).await {
            Ok(Some(kind)) if kind == crate::chat::CHAT_TURN_KIND => {
                return json_error(StatusCode::CONFLICT, "retry this reply from its chat");
            }
            Ok(_) => {}
            Err(e) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, &format!("{e:#}")),
        }
    }
    use misa_jobs::queue::Retried;
    let refused = match action.as_str() {
        "cancel" => match queue.cancel(id, now).await {
            Ok(true) => None,
            Ok(false) => Some(format!("job {id} is finished or does not exist")),
            Err(e) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, &format!("{e:#}")),
        },
        "retry" => match queue.retry(id, now).await {
            Ok(Retried::Queued) => None,
            Ok(Retried::NotRetryable) => {
                Some(format!("job {id} has not failed or been cancelled, or does not exist"))
            }
            Ok(Retried::HeldBy(other)) => Some(format!("job {other} is already doing this work")),
            Err(e) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, &format!("{e:#}")),
        },
        _ => return json_error(StatusCode::NOT_FOUND, "the action must be cancel or retry"),
    };
    match refused {
        None => Json(serde_json::json!({ "ok": true })).into_response(),
        Some(why) => json_error(StatusCode::CONFLICT, &why),
    }
}
