mod archive;
mod gate;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    #[default]
    DryRun,
    Guide,
    Background,
    Drive,
}

impl Mode {
    fn acts(self) -> bool {
        matches!(self, Self::Background | Self::Drive)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Drawing {
    pub kind: String,
    pub points: Vec<Point>,
    pub label: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Click { x: f64, y: f64 },
    Type { text: String },
    Scroll { dy: i32 },
    Point { x: f64, y: f64 },
    Draw { drawing: Drawing },
    Clear {},
    Answer { text: String },
    Stop {},
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub title: String,
    pub started: i64,
    pub status: String,
    pub events: Vec<String>,
    pub replayable: bool,
    pub savable: bool,
    pub recorded: bool,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Routine {
    pub id: String,
    pub name: String,
    pub app: String,
}

#[derive(Clone, Serialize)]
pub struct Pending {
    pub id: String,
    pub label: String,
    #[serde(skip)]
    pub preview: Option<String>,
}

#[cfg(test)]
mod tests;

mod run;
mod desk;

use archive::{Archive, Step};
use crate::{assist_control::{self, Target, Control}, assist_provider::{self, ProviderInfo}};
use crate::server::{AppState, json_error};
use axum::{Json, http::StatusCode, response::{Response, IntoResponse}};
use misa_jobs::worker::now_ms;
use misa_writing::keys::KeyCombo;
use std::path::{PathBuf, Path};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, OnceLock, atomic::{AtomicBool, AtomicU64, Ordering}};
use std::time::Duration;
use tokio::{runtime::Handle, sync::oneshot};
use uuid::Uuid;

pub const TICK_SECONDS: f64 = 0.05;
pub use desk::{dispatch, visible};
pub(crate) use desk::{tick, register};

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub provider: String, pub model: String, pub text: String, pub mode: Mode,
    pub target: Option<Target>, pub live: bool, pub mic: bool, pub screen: bool,
    pub speak: bool, pub record: bool, pub consent_text: bool, pub consent_screen: bool,
    pub consent_mic: bool, pub consent_results: bool,
}

#[derive(Clone, Serialize, Default)]
pub struct State {
    pub recorder_id: String, pub draft_session_id: String, pub start_nonce: String, pub generation: u64, pub revision: u64,
    pub active: bool, pub phase: String, pub status: String, pub transcript: String,
    pub answer: String, pub target: Option<Target>, pub mode: Mode, pub pointer: Option<Point>,
    pub drawings: Vec<Drawing>, pub pending: Option<Pending>, pub session_id: String,
    pub mic: bool, pub providers: Vec<ProviderInfo>, pub targets: Vec<Target>,
    pub history: Vec<Entry>, pub routines: Vec<Routine>, pub onboarded: bool,
    pub provider: String, pub screen: bool, pub live: bool, pub record: bool,
    pub started: i64, pub ask_key: String, pub talk_key: String,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Command {
    Start { start_nonce: String, request: Request },
    Stop,
    Refresh,
    MicStart { start_nonce: String },
    MicStop { session_id: String },
    Onboard,
    Shortcuts { ask_key: String, talk_key: String },
    SetKey { provider: String, key: String },
    Deny { id: String },
    Clear,
    Dismiss { index: usize },
    Delete { id: String },
    Replay { id: String, start_nonce: String },
    SaveRoutine { id: String, name: String },
    RunRoutine { id: String, request: Request, start_nonce: String },
    DeleteRoutine { id: String },
    Insert { request: Request, start_nonce: String },
    PurgeMedia { confirmed: bool },
}

// Native capture and input can block after their first authorization check.
// Each launch gets its own monotonic deadline, readable without taking the session lock.
#[derive(Default)]
struct Visibility(AtomicU64);

impl Visibility {
    fn now() -> u64 {
        static ORIGIN: LazyLock<std::time::Instant> = LazyLock::new(std::time::Instant::now);
        ORIGIN.elapsed().as_millis() as u64 + 1
    }

    fn refresh(&self) -> bool {
        let now = Self::now();
        let previous = self.0.load(Ordering::Acquire);
        if previous != 0 && previous <= now { return false; }
        self.0.store(now + 500, Ordering::Release);
        true
    }

    fn active(&self) -> bool {
        self.0.load(Ordering::Acquire) > Self::now()
    }
}

#[derive(Default)]
struct Session {
    gate: gate::Gate,
    state: State,
    control: Option<Arc<Control>>,
    approval: Option<oneshot::Sender<bool>>,
    visible: Option<oneshot::Sender<()>>,
    held: Option<Arc<AtomicBool>>,
    entry: Option<Entry>,
    steps: Vec<Step>,
    expires: Option<std::time::Instant>,
    visibility: Arc<Visibility>,
}

impl Session {
    fn changed(&mut self) {
        self.state.revision += 1;
        self.state.generation = self.gate.generation;
        self.state.active = self.gate.active;
        self.state.start_nonce.clone_from(&self.gate.nonce);
    }

    fn reserve(&mut self, op: &str, nonce: &str) -> Result<u64, String> {
        let generation = self.gate.start(nonce)?;
        self.visibility = Arc::default();
        self.state.started = now_ms() / 1000;
        self.state.session_id = Uuid::new_v4().to_string();
        self.state.phase = "preparing".into();
        self.state.status = "Preparing session".into();
        self.state.transcript.clear();
        self.state.draft_session_id.clear();
        if op != "insert" { self.state.answer.clear(); }
        self.changed();
        Ok(generation)
    }

    fn stop_missing(&self) -> bool {
        // Allow ten missed 50 ms frames. Initial display has a separate startup deadline.
        self.visibility.0.load(Ordering::Acquire) != 0 && !self.visibility.active()
    }

    fn clear_marks(&mut self) {
        self.state.pointer = None;
        self.state.drawings.clear();
        self.expires = None;
    }

    fn history_failed(&mut self, generation: u64) {
        if self.gate.generation == generation && !self.gate.active {
            self.state.status = "Session ended. Could not save encrypted history.".into();
            self.changed();
        }
    }

    fn revoke(&mut self, reason: &str) {
        self.visibility.0.store(0, Ordering::Release);
        self.gate.revoke();
        if let Some(control) = self.control.take() { control.stop(); }
        if let Some(held) = self.held.take() { held.store(false, Ordering::Release); }
        self.visible = None;

        self.approval = None;
        self.state.phase = "idle".into();
        self.state.status = reason.into();
        self.state.pending = None;
        self.clear_marks();
        self.state.target = None;
        self.state.mic = false;
        self.state.live = false;
        self.state.record = false;
        self.state.screen = false;
        self.changed();
    }

    fn decide(&mut self, id: &str, allowed: bool) -> Result<(), String> {
        if !self.gate.active || !self.state.pending.as_ref().is_some_and(|v| v.id == id) {
            return Err("This approval has expired.".into());
        }
        self.state.pending = None;
        self.state.phase = "working".into();
        self.changed();
        self.approval.take().ok_or("No pending action.")?.send(allowed).map_err(|_| "Action expired.".into())
    }
}

struct Service { dir: PathBuf, handle: Handle }
static SERVICE: OnceLock<Service> = OnceLock::new();
static SESSION: LazyLock<Mutex<Session>> = LazyLock::new(Default::default);
static STORE: Mutex<()> = Mutex::new(());

fn session() -> MutexGuard<'static, Session> {
    SESSION.lock().unwrap_or_else(|e| e.into_inner())
}

fn service() -> Result<&'static Service, String> {
    SERVICE.get().ok_or_else(|| "Desktop Assist is starting.".into())
}

fn key(value: &str) -> Result<Option<KeyCombo>, String> {
    if value == "off" { return Ok(None); }
    let key = KeyCombo::parse(value)?;
    if !key.mods.any_command_modifier() { return Err("Use Control, Option or Command.".into()); }
    Ok(Some(key))
}

fn check_mode(mode: Mode, live: bool) -> Result<(), String> {
    if live && mode != Mode::Guide { return Err("Live can guide only. Stop and start a new supervised turn.".into()); }
    Ok(())
}

pub(crate) fn validate_action(action: &Action) -> Result<(), String> {
    let point = |x: f64, y: f64| (0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y);
    let allowed = match action {
        Action::Click { x, y } | Action::Point { x, y } => point(*x, *y),
        Action::Type { text } => !text.is_empty() && text.len() <= 4096 && !text.contains(char::is_control)
            && !text.contains(['\u{2028}', '\u{2029}']),
        Action::Scroll { dy } => (1..=2000).contains(&dy.unsigned_abs()),
        Action::Draw { drawing } => matches!(drawing.kind.as_str(),
            "label" | "rect" | "fill" | "line" | "circle" | "ellipse" | "arc" | "polyline" | "ink" | "platter")
            && (1..=256).contains(&drawing.points.len()) && drawing.label.len() <= 512
            && drawing.points.iter().all(|p| point(p.x, p.y)),
        Action::Answer { text } => text.len() <= 16 * 1024,
        Action::Clear {} | Action::Stop {} => true,
    };
    if allowed { Ok(()) } else { Err("Unsafe or unsupported action.".into()) }
}

fn sync_archive(data: &Archive) {
    let mut guard = session();
    let s = &mut guard.state;
    s.history = data.history.iter().filter(|entry| !s.active || entry.id != s.session_id).cloned().collect();
    s.routines.clone_from(&data.routines);
    s.onboarded = data.onboarded;
    s.ask_key.clone_from(&data.ask_key);
    s.talk_key.clone_from(&data.talk_key);
    guard.changed();
}

fn update(dir: &Path, edit: impl FnOnce(&mut Archive) -> anyhow::Result<()>) -> anyhow::Result<()> {
    let _lock = STORE.lock().unwrap_or_else(|e| e.into_inner());
    let mut data = Archive::load(dir)?;
    edit(&mut data)?;
    data.save(dir)?;
    sync_archive(&data);
    Ok(())
}

fn maintain(dir: &Path) -> anyhow::Result<()> {
    let _lock = STORE.lock().unwrap_or_else(|e| e.into_inner());
    let retained = archive::prune(dir, 0, None)?;
    let mut data = Archive::load(dir)?;
    let mut changed = false;
    for e in &mut data.history {
        if e.recorded != retained.contains(&e.id) {
            e.recorded = !e.recorded;
            changed = true;
        }
    }
    if changed { data.save(dir)?; }
    sync_archive(&data);
    Ok(())
}

pub fn install(dir: PathBuf) {
    let handle = Handle::current();
    if SERVICE.set(Service { dir: dir.clone(), handle: handle.clone() }).is_err() { return; }
    let providers = assist_provider::providers(&dir);
    {
        let mut s = session();
        s.state.recorder_id = Uuid::new_v4().to_string();
        s.state.providers = providers;
        s.revoke("Ready");
    }
    handle.spawn(async move {
        loop {
            let path = dir.clone();
            let result = tokio::task::spawn_blocking(move || maintain(&path)).await;
            if !matches!(result, Ok(Ok(()))) {
                stop(None, "Cannot open Assist history. Verify the data key and storage.");
            }
            tokio::time::sleep(Duration::from_secs(60)).await;
        }
    });
}

fn stop(generation: Option<u64>, reason: &str) {
    let mut s = session();
    if generation.is_some_and(|g| !s.gate.current(g)) { return; }
    let app = s.control.as_ref().and_then(|c| c.bundle_id()).map(str::to_owned);
    s.revoke(reason);
    let ended = s.gate.generation;
    let steps = std::mem::take(&mut s.steps);
    let Some(mut entry) = s.entry.take() else { return };
    entry.status = if reason == "Completed" { "Completed" } else { "Stopped" }.into();
    entry.savable &= reason == "Completed" && !steps.is_empty() && steps.len() <= 40 && app.is_some();
    drop(s);
    if let Ok(runtime) = service() {
        runtime.handle.spawn_blocking(move || {
            if update(&runtime.dir, |data| {
                if entry.recorded {
                    entry.recorded = archive::prune(&runtime.dir, 0, None)?.contains(&entry.id);
                }
                data.finish(entry, app, steps);
                Ok(())
            }).is_err() {
                session().history_failed(ended);
            }
        });
    }
}

pub(crate) async fn read(axum::extract::State(app): axum::extract::State<Arc<AppState>>) -> Response {
    respond(app, None).await
}

pub(crate) async fn write(axum::extract::State(app): axum::extract::State<Arc<AppState>>, Json(cmd): Json<Command>) -> Response {
    respond(app, Some(cmd)).await
}

async fn respond(app: Arc<AppState>, cmd: Option<Command>) -> Response {
    let Ok(runtime) = service() else { return json_error(StatusCode::SERVICE_UNAVAILABLE, "Assist unavailable.") };
    if !app.recorder_control.as_ref().is_some_and(|v| v.data_dir == runtime.dir) {
        return json_error(StatusCode::FORBIDDEN, "Recorder controls unavailable.");
    }
    if let Some(cmd) = cmd {
        if matches!(cmd, Command::Stop) {
            stop(None, "Stopped");
        } else {
            let result = tokio::task::spawn_blocking(move || command(runtime, cmd)).await;
            match result {
                Ok(Ok(())) => {}
                Ok(Err(e)) => return json_error(StatusCode::BAD_REQUEST, &e.to_string()),
                Err(_) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, "Assist request failed."),
            }
        }
    }
    Json(session().state.clone()).into_response()
}

fn command(runtime: &'static Service, command: Command) -> anyhow::Result<()> {
    use anyhow::{ensure, Error};
    let dir = &runtime.dir;
    match command {
        Command::Start { request, start_nonce } => run::begin(runtime, request, &start_nonce, run::Task::Ask)?,
        Command::RunRoutine { request, start_nonce, id } => run::begin(runtime, request, &start_nonce, run::Task::Routine(id))?,
        Command::Insert { request, start_nonce } => run::begin(runtime, request, &start_nonce, run::Task::Insert)?,
        Command::MicStart { start_nonce } => { run::listen(runtime, &start_nonce)?; }
        Command::MicStop { session_id } => {
            let mut s = session();
            ensure!(s.state.session_id == session_id && s.gate.active, "This recording has ended.");
            s.held.take().ok_or_else(|| Error::msg("Not recording a draft."))?.store(false, Ordering::Release);
            s.state.phase = "transcribing".into();
            s.changed();
        }
        Command::Stop => stop(None, "Stopped"),
        Command::Replay { id, start_nonce } => {
            let mut s = session();
            let entry = s.state.history.iter().find(|v| v.id == id && v.replayable)
                .ok_or_else(|| Error::msg("History is unavailable or redacted."))?.clone();
            s.reserve("replay", &start_nonce).map_err(Error::msg)?;
            s.state.mode = Mode::DryRun;
            s.state.answer = format!("{}\n{}", entry.title, entry.events.join("\n"));
            s.revoke("Dry-run preview. No actions taken.");
        }
        Command::Refresh => {
            let targets = assist_control::targets().map_err(Error::msg)?;
            let mut s = session();
            s.state.targets = targets;
            s.changed();
        }
        Command::SetKey { provider, key } => {
            ensure!(!session().gate.active, "Stop before changing provider credentials.");
            assist_provider::set_key(dir, &provider, &key).map_err(Error::msg)?;
            let list = assist_provider::providers(dir);
            let mut s = session();
            s.state.providers = list;
            s.changed();
        }
        Command::Onboard => update(dir, |data| { data.onboarded = true; Ok(()) })?,
        Command::Shortcuts { ask_key, talk_key } => {
            let ask = key(&ask_key).map_err(Error::msg)?;
            let talk = key(&talk_key).map_err(Error::msg)?;
            ensure!(ask.is_none() || ask != talk, "Choose different shortcuts.");
            update(dir, |data| { data.ask_key = ask_key; data.talk_key = talk_key; Ok(()) })?;
        }
        Command::Deny { id } => session().decide(&id, false).map_err(Error::msg)?,
        Command::Clear => {
            let mut s = session();
            s.clear_marks();
            s.state.answer.clear();
            s.changed();
        }
        Command::Dismiss { index } => {
            let mut s = session();
            ensure!(index < s.state.drawings.len(), "Drawing expired.");
            s.state.drawings.remove(index);
            if s.state.drawings.is_empty() && s.state.pointer.is_none() { s.expires = None; }
            s.changed();
        }
        Command::SaveRoutine { id, name } => update(dir, |data| data.save_routine(&id, &name))?,
        Command::DeleteRoutine { id } => update(dir, |data| {
            ensure!(data.routines.iter().any(|v| v.id == id), "Routine not found.");
            data.routines.retain(|v| v.id != id);
            data.steps.remove(&id);
            Ok(())
        })?,
        Command::Delete { id } => update(dir, |data| {
            {
                let s = session();
                ensure!(!s.gate.active || s.state.session_id != id, "Stop before deleting this session.");
            }
            ensure!(data.history.iter().any(|v| v.id == id), "Session not found.");
            archive::prune(dir, 0, Some(&id))?;
            data.remove(&id);
            Ok(())
        })?,
        Command::PurgeMedia { confirmed } => update(dir, |data| {
            ensure!(confirmed, "Confirm clearing recordings.");
            ensure!(!session().gate.active, "Stop before clearing recordings.");
            archive::prune(dir, 0, Some("*"))?;
            for row in &mut data.history { row.recorded = false; }
            Ok(())
        })?,
    }
    Ok(())
}

#[cfg(all(feature = "assist-fixture", debug_assertions))]
pub fn test_start() -> State {
    assert!(SERVICE.get().is_none());
    let mut s = session();
    let nonce = s.gate.nonce.clone();
    s.reserve("start", &nonce).unwrap();
    s.state.phase = "working".into();
    s.state.status = "Waiting for synthetic provider".into();
    let state = s.state.clone();
    drop(s);
    let io = run::io(state.generation);
    let (release, blocked) = std::sync::mpsc::sync_channel(0);
    let (started, ready) = std::sync::mpsc::sync_channel(0);
    let worker = std::thread::spawn(move || {
        assert!(!(io.stopped)());
        started.send(()).unwrap();
        blocked.recv().unwrap();
        assert!((io.stopped)());
        (io.status)("Late result".into());
        (io.transcript)("Late result".into());
        for action in [Action::Answer { text: "Late result".into() }, Action::Click { x: 0.5, y: 0.5 }] {
            let reply = futures::executor::block_on((io.emit)(0, action));
            assert_eq!(reply.unwrap_err(), "The session has ended.");
        }
    });
    ready.recv_timeout(Duration::from_secs(2)).unwrap();
    *FIXTURE.lock().unwrap() = Some((release, worker));
    state
}

#[cfg(all(feature = "assist-fixture", debug_assertions))]
pub fn test_state() -> State {
    session().state.clone()
}

#[cfg(all(feature = "assist-fixture", debug_assertions))]
static FIXTURE: Mutex<Option<(std::sync::mpsc::SyncSender<()>, std::thread::JoinHandle<()>)>> = Mutex::new(None);

#[cfg(all(feature = "assist-fixture", debug_assertions))]
pub fn test_release() {
    let before = test_state();
    assert!(!before.active);
    let (release, worker) = FIXTURE.lock().unwrap().take().unwrap();
    release.send(()).unwrap();
    worker.join().unwrap();
    let after = test_state();
    assert_eq!(after.revision, before.revision);
    assert_eq!(after.answer, before.answer);
    assert_eq!(after.transcript, before.transcript);
}

#[cfg(all(feature = "assist-fixture", debug_assertions))]
pub fn test_tick() {
    tick();
}
