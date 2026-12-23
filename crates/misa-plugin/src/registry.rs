//! The registry: start order, on and off, contributions, and the supervisor
//! that restarts failing services.

use crate::{
    BoxFuture, Contributions, JobKind, Manifest, OnEnd, Plugin, PluginContext, PluginKind, Routes, RunContext, Tool,
};
use anyhow::{bail, ensure, Result};
use serde::Serialize;
use std::any::Any;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, watch};
use tokio::task::{AbortHandle, JoinHandle};

/// Restart and stop timing.
#[derive(Debug, Clone, Copy)]
pub struct SupervisorTiming {
    /// Wait before the first restart; doubles for each restart in the last hour.
    pub first_backoff: Duration,
    pub max_backoff: Duration,
    /// After this many restarts within an hour the plugin stays failed until
    /// Misa restarts or the user turns it on again.
    pub max_restarts_per_hour: usize,
    /// How long a service gets to stop before it is aborted.
    pub stop_grace: Duration,
}

impl Default for SupervisorTiming {
    fn default() -> Self {
        SupervisorTiming {
            first_backoff: Duration::from_secs(1),
            max_backoff: Duration::from_secs(300),
            max_restarts_per_hour: 5,
            stop_grace: Duration::from_secs(10),
        }
    }
}

const HOUR: Duration = Duration::from_secs(3600);

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum PluginState {
    /// On, waiting for `start_all`.
    NotStarted,
    /// Being turned on now.
    Starting,
    /// On, with no service; its contributions are in place.
    Active,
    /// On, and its service is running.
    Running,
    /// Its service finished or was stopped.
    Stopped,
    Failed { error: String, since_ms: i64 },
    /// Off. `by` names what turned it off: `config`, `default`, `user`, or a
    /// command-line flag or config field.
    Disabled { by: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PluginStatus {
    pub id: String,
    pub name: String,
    pub version: String,
    pub kind: PluginKind,
    /// What the plugin may use; shown before it is turned on.
    pub requires: Vec<String>,
    #[serde(flatten)]
    pub state: PluginState,
    pub restarts_last_hour: usize,
}

/// The plugin's switch was not applied now, because its service cannot start
/// again in this run; the switch applies at the next start of Misa.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwitchNeedsRestart(pub String);

impl std::fmt::Display for SwitchNeedsRestart {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "plugin {:?} turns on or off at the next start of Misa", self.0)
    }
}

impl std::error::Error for SwitchNeedsRestart {}

/// A plugin Misa cannot work without has ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExitRequest {
    pub plugin: String,
    pub reason: String,
}

struct Run {
    stop: watch::Sender<bool>,
    supervisor: JoinHandle<()>,
    /// The running service task, so a service that ignores stop can be aborted.
    service: Arc<Mutex<Option<AbortHandle>>>,
}

struct Entry<S> {
    plugin: Arc<dyn Plugin<S>>,
    manifest: Manifest,
    state: PluginState,
    restarts: VecDeque<Instant>,
    added: Option<Contributions>,
    run: Option<Run>,
}

struct Inner<S> {
    order: Vec<String>,
    entries: HashMap<String, Entry<S>>,
}

type ChangeHook = Arc<dyn Fn() + Send + Sync>;

/// Owns every plugin. Share it behind an `Arc`.
pub struct Registry<S> {
    inner: Arc<Mutex<Inner<S>>>,
    hooks: Mutex<Vec<ChangeHook>>,
    shared: S,
    switches: BTreeMap<String, bool>,
    timing: SupervisorTiming,
    exit: mpsc::UnboundedSender<ExitRequest>,
    /// Held for the whole of each turn on, turn off, stop and shutdown, so
    /// two of them never interleave on one plugin.
    switching: tokio::sync::Mutex<()>,
    /// Set by `shutdown`; nothing starts after it.
    closed: std::sync::atomic::AtomicBool,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn now_ms() -> i64 {
    misa_jobs::worker::now_ms()
}

fn set_state<S>(inner: &Mutex<Inner<S>>, id: &str, state: PluginState) {
    if let Some(entry) = lock(inner).entries.get_mut(id) {
        entry.state = state;
    }
}

fn panic_text(payload: Box<dyn Any + Send>) -> String {
    if let Some(text) = payload.downcast_ref::<&str>() {
        text.to_string()
    } else if let Some(text) = payload.downcast_ref::<String>() {
        text.clone()
    } else {
        "unknown panic".to_string()
    }
}

impl<S: Clone + Send + Sync + 'static> Registry<S> {
    /// `switches` is `[plugins]` from config.toml. The receiver gets a
    /// request each time a plugin Misa cannot work without ends.
    pub fn new(
        shared: S,
        switches: BTreeMap<String, bool>,
        timing: SupervisorTiming,
    ) -> (Self, mpsc::UnboundedReceiver<ExitRequest>) {
        let (exit, exits) = mpsc::unbounded_channel();
        let inner = Arc::new(Mutex::new(Inner { order: Vec::new(), entries: HashMap::new() }));
        let registry = Registry {
            inner,
            hooks: Mutex::new(Vec::new()),
            shared,
            switches,
            timing,
            exit,
            switching: tokio::sync::Mutex::new(()),
            closed: std::sync::atomic::AtomicBool::new(false),
        };
        (registry, exits)
    }

    /// Runs `hook` each time the set of contributions changes: a plugin was
    /// turned on or off. It runs on the caller's thread, after the change,
    /// with no registry lock held, so it may read `routes()` or `tools()`.
    pub fn on_change(&self, hook: impl Fn() + Send + Sync + 'static) {
        lock(&self.hooks).push(Arc::new(hook));
    }

    fn changed(&self) {
        let hooks = lock(&self.hooks).clone();
        for hook in hooks {
            hook();
        }
    }

    /// Adds a plugin. Plugins start in the order they are added.
    pub fn add(&self, plugin: Arc<dyn Plugin<S>>) -> Result<()> {
        let manifest = plugin.manifest();
        let id = manifest.id.clone();
        ensure!(misa_config::is_valid_plugin_id(&id), "{id:?} is not a valid plugin id");
        let state = match self.switches.get(&id) {
            Some(false) => PluginState::Disabled { by: "config".into() },
            Some(true) => PluginState::NotStarted,
            None if manifest.default_enabled => PluginState::NotStarted,
            None => PluginState::Disabled { by: "default".into() },
        };
        let mut inner = lock(&self.inner);
        ensure!(!inner.entries.contains_key(&id), "plugin {id:?} was added twice");
        // Outside plugins come last, so none can take a built-in plugin's id
        // before the built-in is added.
        ensure!(
            manifest.kind == PluginKind::Outside
                || !inner.entries.values().any(|e| e.manifest.kind == PluginKind::Outside),
            "built-in plugin {id:?} was added after an outside plugin; built-in plugins must be added first"
        );
        inner.order.push(id.clone());
        inner.entries.insert(
            id,
            Entry { plugin, manifest, state, restarts: VecDeque::new(), added: None, run: None },
        );
        Ok(())
    }

    /// Turns a plugin off before start because of a command-line flag or a
    /// config field. Off wins over `[plugins] <id> = true`.
    pub fn turn_off(&self, id: &str, by: &str) -> Result<()> {
        let mut inner = lock(&self.inner);
        let Some(entry) = inner.entries.get_mut(id) else { bail!("no plugin {id:?}") };
        ensure!(
            matches!(entry.state, PluginState::NotStarted | PluginState::Disabled { .. }),
            "plugin {id:?} has already started"
        );
        tracing::info!(plugin = id, "plugin turned off by {by}");
        entry.state = PluginState::Disabled { by: by.to_string() };
        Ok(())
    }

    /// Turns on every plugin that is on, in the order they were added.
    pub fn start_all(&self) {
        let ids: Vec<String> = {
            let inner = lock(&self.inner);
            inner.order.iter().filter(|id| inner.entries[*id].state == PluginState::NotStarted).cloned().collect()
        };
        for id in ids {
            self.activate(&id);
        }
    }

    fn activate(&self, id: &str) {
        // Claim the start under the lock, so two callers never start one
        // plugin twice and nothing starts after shutdown.
        let (plugin, on_end) = {
            let mut inner = lock(&self.inner);
            let entry = inner.entries.get_mut(id).expect("activated plugin exists");
            if entry.state != PluginState::NotStarted || self.closed.load(std::sync::atomic::Ordering::SeqCst) {
                return;
            }
            entry.state = PluginState::Starting;
            (entry.plugin.clone(), entry.manifest.on_end)
        };
        let mut cx = PluginContext::new(id);
        if let Err(e) = plugin.register(&mut cx) {
            let error = format!("{e:#}");
            tracing::error!(plugin = id, "plugin could not register: {error}");
            set_state(&self.inner, id, PluginState::Failed { error: error.clone(), since_ms: now_ms() });
            if on_end == OnEnd::StopMisa {
                let _ = self.exit.send(ExitRequest { plugin: id.to_string(), reason: error });
            }
            return;
        }
        let (stop, stop_rx) = watch::channel(false);
        let first = plugin.service(RunContext { stop: stop_rx.clone(), shared: self.shared.clone() });
        let mut inner = lock(&self.inner);
        let entry = inner.entries.get_mut(id).expect("activated plugin exists");
        entry.added = Some(cx.into_contributions());
        let Some(first) = first else {
            entry.state = PluginState::Active;
            drop(inner);
            self.changed();
            return;
        };
        entry.state = PluginState::Running;
        let service = Arc::new(Mutex::new(None));
        let supervisor = tokio::spawn(supervise(Supervised {
            inner: self.inner.clone(),
            id: id.to_string(),
            plugin,
            shared: self.shared.clone(),
            timing: self.timing,
            stop: stop_rx,
            exit: self.exit.clone(),
            service: service.clone(),
            on_end,
            first,
        }));
        entry.run = Some(Run { stop, supervisor, service });
        drop(inner);
        self.changed();
    }

    /// Turns a plugin off now: removes what it added, then stops its service.
    pub async fn disable(&self, id: &str, by: &str) -> Result<()> {
        let _switching = self.switching.lock().await;
        let run = {
            let mut inner = lock(&self.inner);
            let Some(entry) = inner.entries.get_mut(id) else { bail!("no plugin {id:?}") };
            if matches!(entry.state, PluginState::Disabled { .. }) {
                return Ok(());
            }
            if entry.manifest.switch_needs_restart && entry.state != PluginState::NotStarted {
                return Err(SwitchNeedsRestart(id.to_string()).into());
            }
            entry.added = None;
            entry.run.take()
        };
        self.changed();
        if let Some(run) = run {
            self.stop_run(id, run).await;
        }
        tracing::info!(plugin = id, "plugin turned off by {by}");
        set_state(&self.inner, id, PluginState::Disabled { by: by.to_string() });
        Ok(())
    }

    /// Turns a plugin on now. A failed plugin gets a fresh restart budget.
    pub async fn enable(&self, id: &str) -> Result<()> {
        let _switching = self.switching.lock().await;
        ensure!(!self.closed.load(std::sync::atomic::Ordering::SeqCst), "Misa is shutting down");
        let run = {
            let mut inner = lock(&self.inner);
            let Some(entry) = inner.entries.get_mut(id) else { bail!("no plugin {id:?}") };
            if matches!(entry.state, PluginState::Running | PluginState::Active) {
                return Ok(());
            }
            // Off from the start of this run, or stopped: either way it can
            // only start with the next run.
            if entry.manifest.switch_needs_restart && entry.state != PluginState::NotStarted {
                return Err(SwitchNeedsRestart(id.to_string()).into());
            }
            entry.added = None;
            entry.restarts.clear();
            // Stopped, not NotStarted, until the old run is gone, so
            // `start_all` cannot start it alongside the old run.
            entry.state = PluginState::Stopped;
            entry.run.take()
        };
        if let Some(run) = run {
            self.stop_run(id, run).await;
        }
        set_state(&self.inner, id, PluginState::NotStarted);
        tracing::info!(plugin = id, "plugin turned on");
        self.activate(id);
        Ok(())
    }

    /// Stops one plugin's service and keeps its state. For an explicit stop
    /// order at shutdown.
    pub async fn stop(&self, id: &str) {
        let _switching = self.switching.lock().await;
        self.stop_held(id).await;
    }

    async fn stop_held(&self, id: &str) {
        let run = lock(&self.inner).entries.get_mut(id).and_then(|entry| entry.run.take());
        if let Some(run) = run {
            self.stop_run(id, run).await;
        }
    }

    /// Stops every service, in reverse start order. Nothing starts after it.
    pub async fn shutdown(&self) {
        let _switching = self.switching.lock().await;
        self.closed.store(true, std::sync::atomic::Ordering::SeqCst);
        let order: Vec<String> = lock(&self.inner).order.iter().rev().cloned().collect();
        for id in order {
            self.stop_held(&id).await;
        }
    }

    async fn stop_run(&self, id: &str, mut run: Run) {
        let _ = run.stop.send(true);
        if tokio::time::timeout(self.timing.stop_grace, &mut run.supervisor).await.is_err() {
            tracing::warn!(plugin = id, "plugin did not stop within {:?}; aborting it", self.timing.stop_grace);
            if let Some(service) = lock(&run.service).take() {
                service.abort();
            }
            let _ = run.supervisor.await;
        }
    }

    pub fn list(&self) -> Vec<PluginStatus> {
        let inner = lock(&self.inner);
        let now = Instant::now();
        inner
            .order
            .iter()
            .map(|id| {
                let entry = &inner.entries[id];
                PluginStatus {
                    id: id.clone(),
                    name: entry.manifest.name.clone(),
                    version: entry.manifest.version.clone(),
                    kind: entry.manifest.kind,
                    requires: entry.manifest.requires.clone(),
                    state: entry.state.clone(),
                    restarts_last_hour: entry.restarts.iter().filter(|t| now.duration_since(**t) < HOUR).count(),
                }
            })
            .collect()
    }

    /// True while the plugin's contributions are in place.
    pub fn is_on(&self, id: &str) -> bool {
        lock(&self.inner).entries.get(id).is_some_and(|entry| entry.added.is_some())
    }

    fn each_added<T>(&self, mut pick: impl FnMut(&str, &Contributions, &mut Vec<T>)) -> Vec<T> {
        let inner = lock(&self.inner);
        let mut out = Vec::new();
        for id in &inner.order {
            if let Some(added) = &inner.entries[id].added {
                pick(id, added, &mut out);
            }
        }
        out
    }

    /// Agent tools of plugins that are on, in start order.
    pub fn tools(&self) -> Vec<Tool> {
        self.each_added(|id, added, out| {
            for (spec, handler) in &added.tools {
                out.push(Tool { plugin: id.to_string(), spec: spec.clone(), handler: handler.clone() });
            }
        })
    }

    /// Job kinds of plugins that are on, in start order.
    pub fn job_kinds(&self) -> Vec<JobKind> {
        self.each_added(|id, added, out| {
            for (spec, handler) in &added.jobs {
                out.push(JobKind { plugin: id.to_string(), spec: spec.clone(), handler: handler.clone() });
            }
        })
    }

    /// Local API routes of plugins that are on, in start order.
    pub fn routes(&self) -> Vec<Routes> {
        self.each_added(|id, added, out| {
            for router in &added.routes {
                out.push(Routes { plugin: id.to_string(), router: router.clone() });
            }
        })
    }

    /// Settings sections of plugins that are on, as (plugin id, section).
    pub fn setting_sections(&self) -> Vec<(String, String)> {
        self.each_added(|id, added, out| {
            for name in &added.settings {
                out.push((id.to_string(), name.clone()));
            }
        })
    }
}

struct Supervised<S> {
    inner: Arc<Mutex<Inner<S>>>,
    id: String,
    plugin: Arc<dyn Plugin<S>>,
    shared: S,
    timing: SupervisorTiming,
    stop: watch::Receiver<bool>,
    exit: mpsc::UnboundedSender<ExitRequest>,
    service: Arc<Mutex<Option<AbortHandle>>>,
    on_end: OnEnd,
    first: BoxFuture<Result<()>>,
}

/// Runs one service: restarts it after a failure with backoff, up to the
/// hourly cap, and records every state change in the registry.
async fn supervise<S: Clone + Send + Sync + 'static>(s: Supervised<S>) {
    let Supervised { inner, id, plugin, shared, timing, mut stop, exit, service, on_end, first } = s;
    let mut next = Some(first);
    loop {
        let fut = match next.take() {
            Some(fut) => fut,
            None => match plugin.service(RunContext { stop: stop.clone(), shared: shared.clone() }) {
                Some(fut) => fut,
                None => {
                    set_state(&inner, &id, PluginState::Active);
                    return;
                }
            },
        };
        set_state(&inner, &id, PluginState::Running);
        let handle = tokio::spawn(fut);
        *lock(&service) = Some(handle.abort_handle());
        let outcome = handle.await;
        *lock(&service) = None;

        if *stop.borrow() {
            set_state(&inner, &id, PluginState::Stopped);
            return;
        }
        let mut retry_wont_help = false;
        let error = match outcome {
            Ok(Ok(())) => {
                tracing::info!(plugin = %id, "plugin service finished");
                set_state(&inner, &id, PluginState::Stopped);
                if on_end == OnEnd::StopMisa {
                    let _ = exit.send(ExitRequest { plugin: id.clone(), reason: "finished".into() });
                }
                return;
            }
            Ok(Err(e)) => {
                retry_wont_help = e.downcast_ref::<crate::RetryWontHelp>().is_some();
                format!("{e:#}")
            }
            Err(e) if e.is_panic() => format!("panicked: {}", panic_text(e.into_panic())),
            Err(e) => e.to_string(),
        };
        tracing::error!(plugin = %id, "plugin failed: {error}");
        set_state(&inner, &id, PluginState::Failed { error: error.clone(), since_ms: now_ms() });
        if on_end == OnEnd::StopMisa {
            let _ = exit.send(ExitRequest { plugin: id.clone(), reason: error });
            return;
        }
        if retry_wont_help {
            tracing::error!(plugin = %id, "plugin stays off: trying again cannot help; turn it on again once the cause is fixed");
            return;
        }

        let wait = {
            let mut guard = lock(&inner);
            let Some(entry) = guard.entries.get_mut(&id) else { return };
            let now = Instant::now();
            entry.restarts.retain(|t| now.duration_since(*t) < HOUR);
            if entry.restarts.len() >= timing.max_restarts_per_hour {
                tracing::error!(
                    plugin = %id,
                    "plugin failed {} times in an hour; it stays off until Misa restarts or it is turned on again",
                    entry.restarts.len() + 1
                );
                return;
            }
            let wait = timing.first_backoff.saturating_mul(1 << entry.restarts.len().min(20)).min(timing.max_backoff);
            entry.restarts.push_back(now);
            wait
        };
        tokio::select! {
            _ = tokio::time::sleep(wait) => {}
            _ = stop.wait_for(|stop| *stop) => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ToolSpec;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Clone, Copy, PartialEq)]
    enum Does {
        NoService,
        RunUntilStop,
        Panic,
        Fail,
        FailRetryWontHelp,
        Finish,
        IgnoreStop,
        RegisterFails,
    }

    struct Fake {
        manifest: Manifest,
        does: Does,
        starts: Arc<AtomicUsize>,
        started_at: Arc<Mutex<Vec<Instant>>>,
        log: Arc<Mutex<Vec<String>>>,
    }

    fn fake(id: &str, does: Does, log: &Arc<Mutex<Vec<String>>>) -> Arc<Fake> {
        Arc::new(Fake {
            manifest: Manifest::built_in(id, id),
            does,
            starts: Default::default(),
            started_at: Default::default(),
            log: log.clone(),
        })
    }

    fn with_manifest(base: Arc<Fake>, change: impl FnOnce(&mut Manifest)) -> Arc<Fake> {
        let mut manifest = base.manifest.clone();
        change(&mut manifest);
        Arc::new(Fake {
            manifest,
            does: base.does,
            starts: base.starts.clone(),
            started_at: base.started_at.clone(),
            log: base.log.clone(),
        })
    }

    impl Plugin<()> for Fake {
        fn manifest(&self) -> Manifest {
            self.manifest.clone()
        }

        fn register(&self, cx: &mut PluginContext) -> Result<()> {
            if self.does == Does::RegisterFails {
                bail!("bad settings");
            }
            let spec = ToolSpec {
                name: self.manifest.id.clone(),
                description: String::new(),
                input_schema: serde_json::json!({}),
                annotations: serde_json::Value::Null,
            };
            cx.agent_tool(spec, |input| async move { Ok(input) });
            cx.setting_section(&self.manifest.id);
            Ok(())
        }

        fn service(&self, mut cx: RunContext<()>) -> Option<BoxFuture<Result<()>>> {
            if matches!(self.does, Does::NoService | Does::RegisterFails) {
                return None;
            }
            let does = self.does;
            let starts = self.starts.clone();
            let started_at = self.started_at.clone();
            let log = self.log.clone();
            let id = self.manifest.id.clone();
            Some(Box::pin(async move {
                starts.fetch_add(1, Ordering::SeqCst);
                lock(&started_at).push(Instant::now());
                match does {
                    Does::RunUntilStop => {
                        cx.stopped().await;
                        lock(&log).push(format!("{id} stopped"));
                        Ok(())
                    }
                    Does::Panic => panic!("boom"),
                    Does::Fail => Err(anyhow::anyhow!("broken pipe")),
                    Does::FailRetryWontHelp => Err(crate::RetryWontHelp("permission missing".into()).into()),
                    Does::Finish => Ok(()),
                    Does::IgnoreStop => {
                        tokio::time::sleep(HOUR).await;
                        Ok(())
                    }
                    Does::NoService | Does::RegisterFails => unreachable!(),
                }
            }))
        }
    }

    fn fast() -> SupervisorTiming {
        SupervisorTiming {
            first_backoff: Duration::from_millis(10),
            max_backoff: Duration::from_millis(40),
            max_restarts_per_hour: 3,
            stop_grace: Duration::from_millis(100),
        }
    }

    fn registry(switches: &[(&str, bool)]) -> (Registry<()>, mpsc::UnboundedReceiver<ExitRequest>) {
        let switches = switches.iter().map(|(id, on)| (id.to_string(), *on)).collect();
        Registry::new((), switches, fast())
    }

    fn state(r: &Registry<()>, id: &str) -> PluginState {
        r.list().into_iter().find(|p| p.id == id).unwrap().state
    }

    fn tool_names(r: &Registry<()>) -> Vec<String> {
        r.tools().into_iter().map(|t| t.spec.name).collect()
    }

    async fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(5);
        while !done() {
            assert!(Instant::now() < end, "timed out waiting for {what}");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    #[tokio::test]
    async fn an_outside_plugin_cannot_take_a_built_in_id_or_come_before_built_ins() {
        let log = Arc::default();
        let (r, _exits) = registry(&[]);
        r.add(fake("retention", Does::NoService, &log)).unwrap();
        let outside = |id| with_manifest(fake(id, Does::NoService, &log), |m| m.kind = PluginKind::Outside);
        assert!(r.add(outside("retention")).is_err());
        r.add(outside("weather")).unwrap();
        let late = r.add(fake("jobs", Does::NoService, &log)).unwrap_err().to_string();
        assert!(late.contains("built-in plugins must be added first"), "{late}");
        let ids: Vec<(String, PluginKind)> = r.list().into_iter().map(|p| (p.id, p.kind)).collect();
        assert_eq!(
            ids,
            [("retention".into(), PluginKind::BuiltIn), ("weather".into(), PluginKind::Outside)]
        );
        r.shutdown().await;
    }

    #[tokio::test]
    async fn turning_on_while_a_turn_off_is_stopping_waits_and_the_last_request_wins() {
        let log = Arc::default();
        let (r, _exits) = registry(&[]);
        let plugin = fake("slow", Does::IgnoreStop, &log);
        r.add(plugin.clone()).unwrap();
        r.start_all();
        let r = Arc::new(r);
        // The service ignores stop, so the turn off takes the full stop grace.
        let off = tokio::spawn({
            let r = r.clone();
            async move { r.disable("slow", "user").await }
        });
        tokio::time::sleep(Duration::from_millis(10)).await;
        r.enable("slow").await.unwrap();
        off.await.unwrap().unwrap();
        // The turn on came second, so it wins, with a fresh service.
        assert_eq!(state(&r, "slow"), PluginState::Running);
        wait_for("the second start", || plugin.starts.load(std::sync::atomic::Ordering::SeqCst) == 2).await;
        r.shutdown().await;
    }

    #[tokio::test]
    async fn nothing_starts_after_shutdown() {
        let log = Arc::default();
        let (r, _exits) = registry(&[]);
        let plugin = fake("a", Does::RunUntilStop, &log);
        r.add(plugin.clone()).unwrap();
        r.start_all();
        let late = fake("late", Does::RunUntilStop, &log);
        r.add(late.clone()).unwrap();
        r.shutdown().await;
        assert!(r.enable("a").await.is_err());
        r.start_all();
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(plugin.starts.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(late.starts.load(std::sync::atomic::Ordering::SeqCst), 0, "a plugin started after shutdown");
        assert_eq!(state(&r, "late"), PluginState::NotStarted);
        assert_ne!(state(&r, "a"), PluginState::Running);
    }

    #[tokio::test]
    async fn a_plugin_that_cannot_start_twice_keeps_running_and_says_its_switch_waits_for_restart() {
        let log = Arc::default();
        let (r, _exits) = registry(&[]);
        let plugin = with_manifest(fake("a", Does::RunUntilStop, &log), |m| m.switch_needs_restart = true);
        r.add(plugin.clone()).unwrap();
        r.start_all();
        let off = r.disable("a", "user").await.unwrap_err();
        assert!(off.downcast_ref::<SwitchNeedsRestart>().is_some(), "{off}");
        assert_eq!(state(&r, "a"), PluginState::Running);
        assert!(r.enable("a").await.is_ok(), "turning on a running plugin is a no-op");
        wait_for("the first start", || plugin.starts.load(std::sync::atomic::Ordering::SeqCst) == 1).await;
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(plugin.starts.load(std::sync::atomic::Ordering::SeqCst), 1);

        let (r, _exits) = registry(&[("b", false)]);
        let off = with_manifest(fake("b", Does::RunUntilStop, &log), |m| m.switch_needs_restart = true);
        r.add(off.clone()).unwrap();
        r.start_all();
        let on = r.enable("b").await.unwrap_err();
        assert!(on.downcast_ref::<SwitchNeedsRestart>().is_some(), "{on}");
        assert_eq!(off.starts.load(std::sync::atomic::Ordering::SeqCst), 0);
        r.shutdown().await;
    }

    #[tokio::test]
    async fn plugins_start_in_order_and_switches_decide_which_are_on() {
        let log = Arc::default();
        let (r, _exits) = registry(&[("c", false), ("d", true)]);
        r.add(fake("a", Does::RunUntilStop, &log)).unwrap();
        r.add(with_manifest(fake("b", Does::NoService, &log), |m| m.default_enabled = false)).unwrap();
        r.add(fake("c", Does::NoService, &log)).unwrap();
        r.add(with_manifest(fake("d", Does::NoService, &log), |m| m.default_enabled = false)).unwrap();
        r.add(fake("e", Does::NoService, &log)).unwrap();
        r.start_all();

        assert_eq!(state(&r, "a"), PluginState::Running);
        assert_eq!(state(&r, "b"), PluginState::Disabled { by: "default".into() });
        assert_eq!(state(&r, "c"), PluginState::Disabled { by: "config".into() });
        assert_eq!(state(&r, "d"), PluginState::Active);
        assert_eq!(tool_names(&r), ["a", "d", "e"]);
        let sections: Vec<String> = r.setting_sections().into_iter().map(|(id, _)| id).collect();
        assert_eq!(sections, ["a", "d", "e"]);
        let order: Vec<String> = r.list().into_iter().map(|p| p.id).collect();
        assert_eq!(order, ["a", "b", "c", "d", "e"]);
        r.shutdown().await;
    }

    #[tokio::test]
    async fn change_hooks_see_contributions_already_added_or_removed() {
        let log = Arc::default();
        let (r, _exits) = registry(&[]);
        let r = Arc::new(r);
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (weak, record) = (Arc::downgrade(&r), seen.clone());
        r.on_change(move || {
            let names = weak.upgrade().map(|r| tool_names(&r).join(",")).unwrap_or_default();
            lock(&record).push(names);
        });
        r.add(fake("a", Does::NoService, &log)).unwrap();
        r.add(fake("b", Does::RunUntilStop, &log)).unwrap();
        r.start_all();
        r.disable("a", "user").await.unwrap();
        r.enable("a").await.unwrap();
        assert_eq!(*lock(&seen), ["a", "a,b", "b", "a,b"]);
        r.shutdown().await;
    }

    #[tokio::test]
    async fn a_flag_turns_a_plugin_off_even_when_config_turns_it_on() {
        let log = Arc::default();
        let (r, _exits) = registry(&[("a", true)]);
        r.add(fake("a", Does::NoService, &log)).unwrap();
        r.turn_off("a", "disable_snapshot_compaction").unwrap();
        r.start_all();
        assert_eq!(state(&r, "a"), PluginState::Disabled { by: "disable_snapshot_compaction".into() });
        assert!(tool_names(&r).is_empty());
    }

    #[tokio::test]
    async fn a_duplicate_or_unsafe_id_is_refused() {
        let log = Arc::default();
        let (r, _exits) = registry(&[]);
        r.add(fake("a", Does::NoService, &log)).unwrap();
        assert!(r.add(fake("a", Does::NoService, &log)).is_err());
        assert!(r.add(fake("../a", Does::NoService, &log)).is_err());
        assert_eq!(r.list().len(), 1);
    }

    #[tokio::test]
    async fn turning_a_plugin_off_stops_it_and_removes_what_it_added_and_on_brings_both_back() {
        let log = Arc::default();
        let (r, _exits) = registry(&[]);
        let a = fake("a", Does::RunUntilStop, &log);
        r.add(a.clone()).unwrap();
        r.add(fake("b", Does::NoService, &log)).unwrap();
        r.start_all();
        wait_for("a to start", || a.starts.load(Ordering::SeqCst) == 1).await;

        r.disable("a", "user").await.unwrap();
        assert_eq!(*lock(&log), ["a stopped"]);
        assert_eq!(state(&r, "a"), PluginState::Disabled { by: "user".into() });
        assert_eq!(tool_names(&r), ["b"]);
        assert!(!r.is_on("a"));

        r.enable("a").await.unwrap();
        assert_eq!(state(&r, "a"), PluginState::Running);
        assert_eq!(tool_names(&r), ["a", "b"]);
        wait_for("a to start again", || a.starts.load(Ordering::SeqCst) == 2).await;
        r.shutdown().await;
    }

    #[tokio::test]
    async fn a_panicking_service_is_failed_restarted_with_growing_waits_and_capped() {
        let log = Arc::default();
        let (r, _exits) = registry(&[]);
        let a = fake("a", Does::Panic, &log);
        r.add(a.clone()).unwrap();
        r.start_all();
        // The first run and 3 restarts, then it stays failed.
        wait_for("4 starts", || a.starts.load(Ordering::SeqCst) == 4).await;
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert_eq!(a.starts.load(Ordering::SeqCst), 4);
        let status = r.list().remove(0);
        assert_eq!(status.restarts_last_hour, 3);
        match status.state {
            PluginState::Failed { error, .. } => assert_eq!(error, "panicked: boom"),
            other => panic!("expected failed, got {other:?}"),
        }
        let at = lock(&a.started_at).clone();
        let first_wait = at[1] - at[0];
        let last_wait = at[3] - at[2];
        assert!(last_wait >= Duration::from_millis(35), "last wait {last_wait:?}");
        assert!(first_wait < last_wait, "waits did not grow: {first_wait:?} then {last_wait:?}");
    }

    #[tokio::test]
    async fn a_failing_service_reports_its_error_and_restarts() {
        let log = Arc::default();
        let (r, _exits) = registry(&[]);
        let a = fake("a", Does::Fail, &log);
        r.add(a.clone()).unwrap();
        r.start_all();
        wait_for("a restart", || a.starts.load(Ordering::SeqCst) >= 2).await;
        wait_for("failed state", || matches!(state(&r, "a"), PluginState::Failed { .. })).await;
        match state(&r, "a") {
            PluginState::Failed { error, .. } => assert_eq!(error, "broken pipe"),
            other => panic!("expected failed, got {other:?}"),
        }
        r.shutdown().await;
    }

    #[tokio::test]
    async fn a_service_that_says_retrying_wont_help_is_failed_and_not_restarted() {
        let log = Arc::default();
        let (r, _exits) = registry(&[]);
        let a = fake("a", Does::FailRetryWontHelp, &log);
        r.add(a.clone()).unwrap();
        r.start_all();
        wait_for("failed state", || matches!(state(&r, "a"), PluginState::Failed { .. })).await;
        // Longer than every backoff in `fast()`, so a restart would have happened.
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(a.starts.load(Ordering::SeqCst), 1, "no restart");
        match state(&r, "a") {
            PluginState::Failed { error, .. } => assert_eq!(error, "permission missing"),
            other => panic!("expected failed, got {other:?}"),
        }
        r.shutdown().await;
    }

    #[tokio::test]
    async fn a_service_misa_needs_asks_misa_to_stop_and_is_not_restarted() {
        let log = Arc::default();
        let (r, mut exits) = registry(&[]);
        let a = with_manifest(fake("a", Does::Fail, &log), |m| m.on_end = OnEnd::StopMisa);
        r.add(a.clone()).unwrap();
        r.start_all();
        let request = tokio::time::timeout(Duration::from_secs(5), exits.recv()).await.unwrap().unwrap();
        assert_eq!(request, ExitRequest { plugin: "a".into(), reason: "broken pipe".into() });
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(a.starts.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_service_that_finishes_is_stopped_not_restarted() {
        let log = Arc::default();
        let (r, _exits) = registry(&[]);
        let a = fake("a", Does::Finish, &log);
        r.add(a.clone()).unwrap();
        r.start_all();
        wait_for("stopped", || state(&r, "a") == PluginState::Stopped).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(a.starts.load(Ordering::SeqCst), 1);
        assert_eq!(tool_names(&r), ["a"], "a finished service keeps what it added");
    }

    #[tokio::test]
    async fn shutdown_stops_services_in_reverse_start_order() {
        let log = Arc::default();
        let (r, _exits) = registry(&[]);
        let plugins: Vec<_> = ["a", "b", "c"].iter().map(|id| fake(id, Does::RunUntilStop, &log)).collect();
        for p in &plugins {
            r.add(p.clone()).unwrap();
        }
        r.start_all();
        wait_for("all started", || plugins.iter().all(|p| p.starts.load(Ordering::SeqCst) == 1)).await;
        r.shutdown().await;
        assert_eq!(*lock(&log), ["c stopped", "b stopped", "a stopped"]);
        assert!(r.list().iter().all(|p| p.state == PluginState::Stopped));
    }

    #[tokio::test]
    async fn a_service_that_ignores_stop_is_aborted_after_the_grace_period() {
        let log = Arc::default();
        let (r, _exits) = registry(&[]);
        let a = fake("a", Does::IgnoreStop, &log);
        r.add(a.clone()).unwrap();
        r.start_all();
        wait_for("a to start", || a.starts.load(Ordering::SeqCst) == 1).await;
        let began = Instant::now();
        tokio::time::timeout(Duration::from_secs(2), r.disable("a", "user")).await.unwrap().unwrap();
        assert!(began.elapsed() >= Duration::from_millis(100), "returned before the grace period");
        assert_eq!(state(&r, "a"), PluginState::Disabled { by: "user".into() });
    }

    #[tokio::test]
    async fn a_plugin_that_cannot_register_is_failed_and_the_others_still_start() {
        let log = Arc::default();
        let (r, _exits) = registry(&[]);
        r.add(fake("a", Does::RegisterFails, &log)).unwrap();
        r.add(fake("b", Does::NoService, &log)).unwrap();
        r.start_all();
        match state(&r, "a") {
            PluginState::Failed { error, .. } => assert_eq!(error, "bad settings"),
            other => panic!("expected failed, got {other:?}"),
        }
        assert_eq!(tool_names(&r), ["b"]);
    }

    #[tokio::test]
    async fn turning_a_failed_plugin_on_again_gives_it_a_fresh_restart_budget() {
        let log = Arc::default();
        let (r, _exits) = registry(&[]);
        let a = fake("a", Does::Panic, &log);
        r.add(a.clone()).unwrap();
        r.start_all();
        wait_for("4 starts", || a.starts.load(Ordering::SeqCst) == 4).await;
        wait_for("failed", || matches!(state(&r, "a"), PluginState::Failed { .. })).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        r.enable("a").await.unwrap();
        wait_for("4 more starts", || a.starts.load(Ordering::SeqCst) == 8).await;
        r.shutdown().await;
    }
}
