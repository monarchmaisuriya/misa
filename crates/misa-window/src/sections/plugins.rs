//! The Plugins section: every plugin with its state and an on/off switch,
//! then the newest background jobs with Cancel and Retry. Each change goes
//! to the running Misa, which saves a plugin choice in config.toml.

use crate::controls::{action, choice, choices, failed_line, switch, Look};
use crate::recorder::{self, Job, Plugin};
use crate::sections::{group, page, says};
use crate::shell::Section;
use crate::theme::{Theme, Type};
use gpui::{div, prelude::*, AnyElement, Context, Div, SharedString, Task, Window};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use tokio::runtime::Handle;

/// The plugin the window's own controls come from. Misa refuses to turn it
/// off from the window, so the section offers no switch for it.
const CONTROL_PLUGIN: &str = "control";

/// The job filters, as (label, state Misa filters by).
const FILTERS: [(&str, Option<&str>); 4] =
    [("All", None), ("Failed", Some("failed")), ("Queued", Some("queued")), ("Running", Some("running"))];

pub struct Plugins {
    data_dir: PathBuf,
    background: Handle,
    shown: Shown,
    /// The job state the list is filtered by.
    filter: Option<&'static str>,
    /// Misa's own words for the last refused change of each row.
    refused: HashMap<String, String>,
    /// Plugins whose last switch waits for Misa's next start.
    after_restart: HashSet<String>,
}

#[derive(Debug, Clone, PartialEq)]
enum Shown {
    Reading,
    Live { plugins: Vec<Plugin>, jobs: Vec<Job> },
    NotRunning,
    Failed(String),
}

/// One thing a press sends. Drawing and pressing both come from `actions`,
/// so what is shown is what gets sent.
#[derive(Debug, Clone, PartialEq)]
enum Action {
    Switch { id: String, on: bool },
    Job { id: i64, act: &'static str },
}

impl Action {
    fn key(&self) -> String {
        match self {
            Action::Switch { id, .. } => format!("plugin:{id}"),
            Action::Job { id, act } => format!("job:{id}:{act}"),
        }
    }

    /// The row whose refusal shows Misa's answer.
    fn row(&self) -> String {
        match self {
            Action::Switch { id, .. } => format!("plugin:{id}"),
            Action::Job { id, .. } => format!("job:{id}"),
        }
    }
}

/// The job kind that answers one chat message.
const CHAT_TURN_KIND: &str = "chat-turn";

fn actions(plugins: &[Plugin], jobs: &[Job]) -> Vec<Action> {
    let switches = plugins
        .iter()
        .filter(|plugin| plugin.id != CONTROL_PLUGIN)
        .map(|plugin| Action::Switch { id: plugin.id.clone(), on: !is_on(plugin) });
    let job_acts = jobs.iter().filter_map(|job| {
        let act = match job.state.as_str() {
            "queued" | "running" => "cancel",
            // A chat reply is retried from its chat, not here.
            "failed" | "cancelled" if job.kind != CHAT_TURN_KIND => "retry",
            _ => return None,
        };
        Some(Action::Job { id: job.id, act })
    });
    switches.chain(job_acts).collect()
}

fn is_on(plugin: &Plugin) -> bool {
    plugin.state != "disabled"
}

impl Plugins {
    pub fn new(data_dir: &Path, background: Handle) -> Self {
        Self {
            data_dir: data_dir.to_path_buf(),
            background,
            shown: Shown::Reading,
            filter: None,
            refused: HashMap::new(),
            after_restart: HashSet::new(),
        }
    }

    /// Called each time the section opens, and after each accepted change.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let data_dir = self.data_dir.clone();
        let filter = self.filter;
        self.away(
            async move {
                let plugins = recorder::plugins(&data_dir).await?;
                let jobs = recorder::jobs(&data_dir, filter).await?;
                anyhow::Ok(plugins.zip(jobs))
            },
            cx,
            |this, read, cx| {
                this.shown = match read {
                    Ok(Some((plugins, jobs))) => {
                        // A refusal stays on its row until that row is pressed again or leaves the list,
                        // so another row's reload can't wipe it before it is read.
                        let rows: HashSet<String> = plugins
                            .plugins
                            .iter()
                            .map(|plugin| format!("plugin:{}", plugin.id))
                            .chain(jobs.jobs.iter().map(|job| format!("job:{}", job.id)))
                            .collect();
                        this.refused.retain(|row, _| rows.contains(row));
                        Shown::Live { plugins: plugins.plugins, jobs: jobs.jobs }
                    }
                    Ok(None) => Shown::NotRunning,
                    Err(error) => Shown::Failed(error.to_string()),
                };
                cx.notify();
            },
        )
        .detach();
    }

    /// Runs `work` away from the window, then `then` with its result.
    fn away<T: Send + 'static>(
        &self,
        work: impl Future<Output = T> + Send + 'static,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) -> Task<()> {
        let work = self.background.spawn(work);
        cx.spawn(async move |this, cx| {
            if let Ok(result) = work.await {
                // The window may have closed.
                let _ = this.update(cx, |this, cx| {
                    then(this, result, cx);
                    cx.notify();
                });
            }
        })
    }

    fn filter_by(&mut self, filter: Option<&'static str>, cx: &mut Context<Self>) {
        if self.filter != filter {
            self.filter = filter;
            self.reload(cx);
        }
    }

    /// Sends the action with this key, if the live lists still offer it.
    fn press(&mut self, key: &str, cx: &mut Context<Self>) {
        let Shown::Live { plugins, jobs } = &self.shown else { return };
        let Some(action) = actions(plugins, jobs).into_iter().find(|action| action.key() == key) else { return };
        let data_dir = self.data_dir.clone();
        let row = action.row();
        self.refused.remove(&row);
        self.away(
            async move {
                match action {
                    Action::Switch { id, on } => recorder::switch_plugin(&data_dir, &id, on).await.map(|later| Some((id, later))),
                    Action::Job { id, act } => recorder::act_on_job(&data_dir, id, act).await.map(|()| None),
                }
            },
            cx,
            move |this, sent, cx| match sent {
                Ok(switched) => {
                    if let Some((id, later)) = switched {
                        if later {
                            this.after_restart.insert(id);
                        } else {
                            this.after_restart.remove(&id);
                        }
                    }
                    this.reload(cx);
                }
                Err(error) => {
                    this.refused.insert(row, error.to_string());
                }
            },
        )
        .detach();
    }
}

/// The plugin's state in words.
fn state_words(plugin: &Plugin) -> String {
    match plugin.state.as_str() {
        "active" | "running" => "On".into(),
        "starting" => "Starting".into(),
        "not_started" => "Not started".into(),
        "stopped" => "Stopped".into(),
        "disabled" => "Off".into(),
        "failed" => match &plugin.error {
            Some(error) => format!("Failed: {error}"),
            None => "Failed".into(),
        },
        other => other.replace('_', " "),
    }
}

/// The section a plugin provides, which the sidebar hides while it is off.
fn section_of(plugin: &str) -> Option<Section> {
    Section::ALL.into_iter().find(|section| section.plugin() == Some(plugin))
}

/// How long ago, in words; after a week, the date itself.
fn ago(then_ms: i64, now_ms: i64) -> String {
    let seconds = (now_ms - then_ms).max(0) / 1000;
    match seconds {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", seconds / 60),
        3600..86_400 => format!("{} h ago", seconds / 3600),
        86_400..604_800 => format!("{} days ago", seconds / 86_400),
        _ => misa_time::DateTime::<misa_time::Utc>::from_timestamp_millis(then_ms)
            .map(|then| then.with_timezone(&misa_time::Local).format("%-d %b %Y").to_string())
            .unwrap_or_default(),
    }
}

/// A job's kind in words.
fn job_name(kind: &str) -> String {
    match kind {
        "notes.daily" => "Daily note".into(),
        CHAT_TURN_KIND => "Chat answer".into(),
        other => capitalised(&other.replace(['.', '-', '_'], " ")),
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_millis() as i64)
}

fn refusal(row: &str, error: String, theme: Theme) -> AnyElement {
    failed_line(SharedString::from(format!("refused:{row}")), error, theme).into_any_element()
}

/// A job's state, how often it was tried, and its age: "Failed · tried 5 of
/// 5 times · 3 min ago". A job not yet tried leaves out the middle part.
fn job_line(job: &Job, now: i64) -> String {
    let state = capitalised(&job.state);
    let ago = ago(job.created_at_ms, now);
    if job.attempts == 0 {
        format!("{state} · {ago}")
    } else {
        format!("{state} · tried {} of {} times · {ago}", job.attempts, job.max_attempts)
    }
}

fn muted(line: impl Into<SharedString>, theme: Theme) -> Div {
    div().small().text_color(theme.muted).child(line.into())
}

impl Plugins {
    fn plugin_row(&self, plugin: &Plugin, theme: Theme, cx: &mut Context<Self>) -> Div {
        let on = is_on(plugin);
        let kind = if plugin.kind == "outside" { "Outside, sandboxed" } else { "Built in" };
        let mut about = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().label().child(plugin.name.clone()))
            .child(
                div()
                    .id(SharedString::from(format!("state:{}", plugin.id)))
                    .small()
                    .text_color(if plugin.state == "failed" { theme.danger } else { theme.muted })
                    .child(format!("{} · {kind} · v{}", state_words(plugin), plugin.version)),
            );
        if !plugin.requires.is_empty() {
            about = about.child(muted(format!("May use: {}", plugin.requires.join(", ")), theme));
        }
        if plugin.restarts_last_hour > 0 {
            about = about.child(muted(format!("Restarted {} times in the last hour", plugin.restarts_last_hour), theme));
        }
        if self.after_restart.contains(&plugin.id) {
            about = about.child(muted("Takes effect when Misa restarts.", theme));
        }
        if let Some(section) = section_of(&plugin.id).filter(|_| !on) {
            about = about.child(muted(format!("Its {} section is hidden while it's off.", section.name()), theme));
        }
        let row_key = format!("plugin:{}", plugin.id);
        if let Some(error) = self.refused.get(&row_key) {
            about = about.child(refusal(&row_key, error.clone(), theme));
        }
        let control = if plugin.id == CONTROL_PLUGIN {
            // Shown on and locked: the window's own controls can't be turned off from the window.
            switch(SharedString::from(format!("locked:{}", plugin.id)), format!("{} on, always", plugin.name), true, theme)
                .opacity(0.4)
                .into_any_element()
        } else {
            let key = Action::Switch { id: plugin.id.clone(), on: !on }.key();
            switch(SharedString::from(key.clone()), format!("{} on", plugin.name), on, theme)
                .on_click(cx.listener(move |this, _, _, cx| this.press(&key, cx)))
                .into_any_element()
        };
        div().flex().items_start().gap_6().py_3().border_t_1().border_color(theme.line).child(about).child(control)
    }

    fn job_row(&self, job: &Job, now: i64, theme: Theme, cx: &mut Context<Self>) -> Div {
        let mut about = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().label().child(job_name(&job.kind)))
            .child(muted(job_line(job, now), theme));
        if let Some(error) = &job.last_error {
            about = about.child(failed_line(SharedString::from(format!("job-error:{}", job.id)), error.clone(), theme));
        }
        let row_key = format!("job:{}", job.id);
        if let Some(error) = self.refused.get(&row_key) {
            about = about.child(refusal(&row_key, error.clone(), theme));
        }
        let mut line = div().flex().items_start().gap_6().py_3().border_t_1().border_color(theme.line).child(about);
        let Shown::Live { plugins, jobs } = &self.shown else { return line };
        let offered = actions(plugins, jobs).into_iter().find(|action| matches!(action, Action::Job { id, .. } if *id == job.id));
        if let Some(Action::Job { act, .. }) = offered {
            let key = Action::Job { id: job.id, act }.key();
            let (glyph, label) = if act == "retry" { ("refresh-cw", "Retry") } else { ("x", "Cancel") };
            line = line.child(
                action(SharedString::from(key.clone()), label, Some(glyph), Look::Secondary, true, theme)
                    .aria_label(format!("{label} job {}", job.id))
                    .on_click(cx.listener(move |this, _, _, cx| this.press(&key, cx))),
            );
        }
        line
    }
}

fn capitalised(word: &str) -> String {
    let mut letters = word.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

impl Render for Plugins {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(window);
        let (plugins, jobs) = match &self.shown {
            Shown::Reading => return page("Plugins and jobs", None::<Div>, says("Reading plugins", theme), theme),
            Shown::NotRunning => {
                return page("Plugins and jobs", None::<Div>, says("Misa isn't running. Open Misa to see and change plugins.", theme), theme)
            }
            Shown::Failed(error) => return page("Plugins and jobs", None::<Div>, says(error.clone(), theme), theme),
            Shown::Live { plugins, jobs } => (plugins.clone(), jobs.clone()),
        };
        let plugin_rows: Vec<_> = plugins.iter().map(|plugin| self.plugin_row(plugin, theme, cx)).collect();
        let filters: Vec<_> = FILTERS
            .into_iter()
            .map(|(label, filter)| {
                choice(SharedString::from(format!("jobs:{label}")), label, self.filter == filter, true, theme)
                    .on_click(cx.listener(move |this, _, _, cx| this.filter_by(filter, cx)))
            })
            .collect();
        let now = now_ms();
        let job_rows: Vec<_> = jobs.iter().map(|job| self.job_row(job, now, theme, cx)).collect();
        let no_jobs = job_rows.is_empty().then(|| {
            let line = match self.filter {
                None => "No background jobs yet.".to_string(),
                Some(state) => format!("No {state} jobs."),
            };
            div().py_3().border_t_1().border_color(theme.line).small().text_color(theme.muted).child(line)
        });
        let body = div()
            .id("plugins")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_8()
            .px_6()
            .pb_8()
            .child(div().flex().flex_col().children(plugin_rows))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(group("jobs-heading", "Background jobs", theme))
                    .child(div().pb_2().child(choices("Show jobs", filters)))
                    .children(job_rows)
                    .children(no_jobs),
            );
        page("Plugins and jobs", None::<Div>, body, theme)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sections::harness::Shown as Window_;
    use std::sync::mpsc;

    #[test]
    fn a_job_line_says_its_state_tries_and_age_without_its_id() {
        let jobs: crate::recorder::JobList = serde_json::from_str(&jobs_json()).unwrap();
        let now = 180_000;
        let lines: Vec<_> = jobs.jobs.iter().map(|job| job_line(job, now)).collect();
        assert_eq!(lines[0], "Failed · tried 5 of 5 times · 3 min ago");
        assert_eq!(lines[1], "Queued · 3 min ago");
        assert!(lines.iter().all(|line| !line.contains('#')));
    }

    fn plugins_json() -> String {
        serde_json::json!({ "plugins": [
            { "id": "control", "name": "Window controls", "version": "1", "kind": "built_in", "requires": [], "state": "active", "restarts_last_hour": 0 },
            { "id": "notes", "name": "Notes", "version": "1", "kind": "built_in", "requires": [], "state": "disabled", "by": "config", "restarts_last_hour": 0 },
            { "id": "meaning-index", "name": "Search by meaning", "version": "1", "kind": "built_in", "requires": [], "state": "running", "restarts_last_hour": 2 },
            { "id": "weather", "name": "Weather", "version": "0.2", "kind": "outside", "requires": ["search"], "state": "failed", "error": "out of fuel", "since_ms": 1, "restarts_last_hour": 5 },
        ]})
        .to_string()
    }

    fn jobs_json() -> String {
        serde_json::json!({ "jobs": [
            { "id": 7, "kind": "notes.daily", "state": "failed", "attempts": 5, "max_attempts": 5, "run_after_ms": 0, "dedupe_key": null, "last_error": "runner exited 1", "result": null, "created_at_ms": 0, "finished_at_ms": 1 },
            { "id": 8, "kind": "chat.turn", "state": "queued", "attempts": 0, "max_attempts": 3, "run_after_ms": 0, "dedupe_key": null, "last_error": null, "result": null, "created_at_ms": 0, "finished_at_ms": null },
            { "id": 9, "kind": "chat.turn", "state": "succeeded", "attempts": 1, "max_attempts": 3, "run_after_ms": 0, "dedupe_key": null, "last_error": null, "result": null, "created_at_ms": 0, "finished_at_ms": 2 },
        ]})
        .to_string()
    }

    /// A stand-in for the running Misa. Sends each request line it gets as
    /// "METHOD /route". Disabling meaning-index waits for a restart; any
    /// request for job 8 is refused.
    fn fake_misa(folder: &Path) -> mpsc::Receiver<String> {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::fs::write(folder.join("config.toml"), format!("api_port = {port}\n")).unwrap();
        std::fs::write(folder.join("control-token"), "control\n").unwrap();
        let (heard, asked) = mpsc::channel();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut head = Vec::new();
                let mut byte = [0];
                while !head.ends_with(b"\r\n\r\n") && stream.read_exact(&mut byte).is_ok() {
                    head.push(byte[0]);
                }
                let head = String::from_utf8_lossy(&head).to_string();
                let request: String = head.lines().next().unwrap_or_default().rsplitn(2, ' ').nth(1).unwrap_or_default().into();
                let _ = heard.send(request.clone());
                let (status, reply) = if request.starts_with("GET /control/plugins") {
                    ("200 OK", plugins_json())
                } else if request.starts_with("GET /control/jobs") {
                    ("200 OK", jobs_json())
                } else if request.contains("/jobs/8/") {
                    ("409 Conflict", r#"{"error":"job 8 is finished or does not exist"}"#.to_string())
                } else if request.ends_with("meaning-index/disable") {
                    ("200 OK", r#"{"ok":true,"after_restart":true}"#.to_string())
                } else {
                    ("200 OK", r#"{"ok":true}"#.to_string())
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                );
            }
        });
        asked
    }

    /// Unpack every field by name: a field skipped with `..` is dropped at once,
    /// which would stop the stand-in Misa's runtime before the test presses anything.
    struct Open {
        window: Window_<Plugins>,
        asked: mpsc::Receiver<String>,
        _folder: tempfile::TempDir,
        _runtime: tokio::runtime::Runtime,
    }

    fn open(running: bool) -> Open {
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();
        let folder = tempfile::tempdir().unwrap();
        let asked = if running {
            fake_misa(folder.path())
        } else {
            // A port nothing listens on: Misa is not running.
            let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
            std::fs::write(folder.path().join("config.toml"), format!("api_port = {port}\n")).unwrap();
            std::fs::write(folder.path().join("control-token"), "control\n").unwrap();
            mpsc::channel().1
        };
        let (path, handle) = (folder.path().to_path_buf(), runtime.handle().clone());
        let mut window = Window_::new(move |_, cx| {
            let mut plugins = Plugins::new(&path, handle);
            plugins.reload(cx);
            plugins
        });
        window.until("the first read", |this| this.shown != Shown::Reading);
        Open { window, asked, _folder: folder, _runtime: runtime }
    }

    /// Every request since the last call, in order.
    fn heard(asked: &mpsc::Receiver<String>) -> Vec<String> {
        asked.try_iter().collect()
    }

    /// Waits for the first read to finish, so a press has rows to act on.
    fn loaded(window: &mut Window_<Plugins>) {
        window.until("the first read", |this| matches!(this.shown, Shown::Live { .. }));
    }

    fn live(window: &mut Window_<Plugins>) -> (Vec<Plugin>, Vec<Job>) {
        window.act(|this, _, _| match &this.shown {
            Shown::Live { plugins, jobs } => (plugins.clone(), jobs.clone()),
            other => panic!("not live: {other:?}"),
        })
    }

    #[test]
    fn lists_plugins_with_their_state_and_the_newest_jobs() {
        let Open { mut window, asked, _folder, _runtime } = open(true);
        let (plugins, jobs) = live(&mut window);
        let words: Vec<_> = plugins.iter().map(state_words).collect();
        assert_eq!(words, ["On", "Off", "On", "Failed: out of fuel"]);
        assert_eq!(jobs.iter().map(|job| job.id).collect::<Vec<_>>(), [7, 8, 9]);
        assert_eq!(heard(&asked), ["GET /control/plugins", "GET /control/jobs"]);
        window.draw("plugins");
    }

    #[test]
    fn the_window_controls_plugin_offers_no_switch() {
        let Open { mut window, asked: _, _folder, _runtime } = open(true);
        let (plugins, jobs) = live(&mut window);
        let keys: Vec<_> = actions(&plugins, &jobs).iter().map(Action::key).collect();
        assert!(!keys.contains(&"plugin:control".to_string()), "{keys:?}");
        assert!(keys.contains(&"plugin:notes".to_string()), "{keys:?}");
    }

    #[test]
    fn a_switch_sends_enable_for_an_off_plugin_and_disable_for_an_on_one() {
        let Open { mut window, asked, _folder, _runtime } = open(true);
        loaded(&mut window);
        heard(&asked);
        window.act(|this, _, cx| this.press("plugin:notes", cx));
        window.until("the enable", |_| asked.try_iter().any(|line| line == "POST /control/plugins/notes/enable"));
        window.until("the read after it", |_| asked.try_iter().any(|line| line == "GET /control/plugins"));
        window.act(|this, _, cx| this.press("plugin:weather", cx));
        window.until("the disable", |_| asked.try_iter().any(|line| line == "POST /control/plugins/weather/disable"));
    }

    #[test]
    fn a_switch_that_waits_for_a_restart_says_so() {
        let Open { mut window, asked: _, _folder, _runtime } = open(true);
        loaded(&mut window);
        window.act(|this, _, cx| this.press("plugin:meaning-index", cx));
        window.until("the restart note", |this| this.after_restart.contains("meaning-index"));
    }

    #[test]
    fn a_failed_job_offers_retry_a_queued_one_cancel_and_a_finished_one_nothing() {
        let Open { mut window, asked: _, _folder, _runtime } = open(true);
        let (plugins, jobs) = live(&mut window);
        let job_acts: Vec<_> = actions(&plugins, &jobs).into_iter().filter(|action| matches!(action, Action::Job { .. })).collect();
        assert_eq!(job_acts, [Action::Job { id: 7, act: "retry" }, Action::Job { id: 8, act: "cancel" }]);
    }

    #[test]
    fn a_failed_chat_reply_offers_no_retry_here_because_its_chat_owns_it() {
        let job = |kind: &str| Job {
            id: 3,
            kind: kind.into(),
            state: "failed".into(),
            attempts: 2,
            max_attempts: 2,
            last_error: None,
            created_at_ms: 0,
        };
        assert_eq!(actions(&[], &[job(CHAT_TURN_KIND)]), []);
        assert_eq!(actions(&[], &[job("notes")]), [Action::Job { id: 3, act: "retry" }]);
    }

    #[test]
    fn retry_sends_the_job_and_a_refusal_shows_misas_words_on_its_row() {
        let Open { mut window, asked, _folder, _runtime } = open(true);
        loaded(&mut window);
        heard(&asked);
        window.act(|this, _, cx| this.press("job:7:retry", cx));
        window.until("the retry", |_| asked.try_iter().any(|line| line == "POST /control/jobs/7/retry"));
        window.act(|this, _, cx| this.press("job:8:cancel", cx));
        window.until("the refusal", |this| {
            this.refused.get("job:8").is_some_and(|words| words == "job 8 is finished or does not exist")
        });
    }

    #[test]
    fn a_filter_asks_misa_for_only_those_jobs() {
        let Open { mut window, asked, _folder, _runtime } = open(true);
        loaded(&mut window);
        heard(&asked);
        window.act(|this, _, cx| this.filter_by(Some("failed"), cx));
        window.until("the filtered read", |_| asked.try_iter().any(|line| line == "GET /control/jobs?state=failed"));
    }

    #[test]
    fn says_when_misa_is_not_running() {
        let Open { mut window, asked: _, _folder, _runtime } = open(false);
        assert_eq!(window.act(|this, _, _| this.shown.clone()), Shown::NotRunning);
        window.draw("plugins-not-running");
    }

    #[test]
    fn an_off_plugin_names_the_section_it_hides() {
        assert_eq!(section_of("notes"), Some(Section::Notes));
        assert_eq!(section_of("chat"), Some(Section::Chat));
        assert_eq!(section_of("models"), Some(Section::Models));
        assert_eq!(section_of("meaning-index"), None);
    }

    #[test]
    fn ages_read_in_words() {
        assert_eq!(ago(0, 30_000), "just now");
        assert_eq!(ago(0, 5 * 60_000), "5 min ago");
        assert_eq!(ago(0, 3 * 3_600_000), "3 h ago");
        assert_eq!(ago(0, 2 * 86_400_000), "2 days ago");
        let year_2025 = 1_750_000_000_000;
        assert!(ago(year_2025, year_2025 + 30 * 86_400_000).ends_with("2025"), "an old job shows its date, not thousands of days");
        assert_eq!(job_name("notes.daily"), "Daily note");
        assert_eq!(job_name("crash.test"), "Crash test");
    }
}
