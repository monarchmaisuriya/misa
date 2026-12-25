//! The Plugins and jobs page: every plugin with its state and an on/off
//! switch, then the newest background jobs with Cancel and Retry. Each change
//! goes to the running Misa, which saves a plugin choice in config.toml.

use dioxus::prelude::*;
use icons::{RefreshCw, X};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::app::{Section, Shell, Start};
use crate::parts::{IconType, capitalised, now_ms, Failed, Group, Page, Row, Says, TOGGLE};
use crate::recorder::{self, Job, Plugin};
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::switch::Switch;

/// The plugin the window's own controls come from. Misa refuses to turn it
/// off from the window, so the page shows its switch on and locked.
pub const CONTROL_PLUGIN: &str = "control";

/// The job kind that answers one chat message.
pub const CHAT_TURN_KIND: &str = "chat-turn";

/// The job filters, as (label, state Misa filters by).
pub const FILTERS: [(&str, Option<&str>); 4] =
    [("All", None), ("Failed", Some("failed")), ("Queued", Some("queued")), ("Running", Some("running"))];

#[derive(Debug, Clone, PartialEq, Default)]
pub enum Shown {
    #[default]
    Reading,
    NotRunning,
    Failed(String),
    Live {
        plugins: Vec<Plugin>,
        jobs: Vec<Job>,
    },
}

/// One thing a press sends. The page draws its switches and buttons from
/// `actions`, and a press is looked up there again, so what is shown is what
/// gets sent.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Switch { id: String, on: bool },
    Job { id: i64, act: &'static str },
}

impl Action {
    /// The id of the control that sends it.
    pub fn key(&self) -> String {
        match self {
            Action::Switch { id, .. } => format!("plugin-{id}"),
            Action::Job { id, act } => format!("job-{id}-{act}"),
        }
    }

    /// The row whose refusal shows Misa's answer.
    pub fn row(&self) -> String {
        match self {
            Action::Switch { id, .. } => format!("plugin-{id}"),
            Action::Job { id, .. } => format!("job-{id}"),
        }
    }
}

pub fn actions(plugins: &[Plugin], jobs: &[Job]) -> Vec<Action> {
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

pub fn is_on(plugin: &Plugin) -> bool {
    plugin.state != "disabled"
}

/// The plugin's state in words. A failed plugin's reason shows on its own line.
pub fn state_words(plugin: &Plugin) -> String {
    match plugin.state.as_str() {
        "active" | "running" => "On".into(),
        "starting" => "Starting".into(),
        "not_started" => "Not started".into(),
        "stopped" => "Stopped".into(),
        "disabled" => "Off".into(),
        "failed" => "Failed".into(),
        other => capitalised(&other.replace('_', " ")),
    }
}

/// The page a plugin provides, which the sidebar hides while it is off.
pub fn section_of(plugin: &str) -> Option<Section> {
    Section::all().find(|section| section.plugin() == Some(plugin))
}

/// How long ago, in words; after a week, the date itself.
pub fn ago(then_ms: i64, now_ms: i64) -> String {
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
pub fn job_name(kind: &str) -> String {
    match kind {
        "notes.daily" => "Daily note".into(),
        CHAT_TURN_KIND => "Chat answer".into(),
        other => capitalised(&other.replace(['.', '-', '_'], " ")),
    }
}

/// A job's state, how often it was tried, and its age: "Failed · tried 5 of
/// 5 times · 3 min ago". A job not yet tried leaves out the middle part.
pub fn job_line(job: &Job, now: i64) -> String {
    let state = capitalised(&job.state);
    let ago = ago(job.created_at_ms, now);
    if job.attempts == 0 {
        format!("{state} · {ago}")
    } else {
        format!("{state} · tried {} of {} times · {ago}", job.attempts, job.max_attempts)
    }
}

/// What a press on the page asks for.
#[derive(Debug, Clone, PartialEq)]
pub enum Act {
    /// The control with this id (`Action::key`) was pressed.
    Press(String),
    Filter(Option<&'static str>),
}

/// Work for the running Misa.
#[derive(Debug, Clone, PartialEq)]
pub enum Do {
    /// Read the plugins, and the jobs in this state.
    Read(Option<&'static str>),
    Send(Action),
}

/// How a piece of work ended.
#[derive(Debug, Clone, PartialEq)]
pub enum Done {
    /// `Ok(None)` when Misa is not running.
    Read(Option<&'static str>, Result<Option<(Vec<Plugin>, Vec<Job>)>, String>),
    /// For a switch, `Ok(true)` when the change waits for Misa's next start.
    Sent(Action, Result<bool, String>),
}

pub async fn perform(todo: Do, data_dir: &Path) -> Done {
    match todo {
        Do::Read(filter) => {
            let read = async {
                let Some(plugins) = recorder::plugins(data_dir).await? else { return Ok(None) };
                let Some(jobs) = recorder::jobs(data_dir, filter).await? else { return Ok(None) };
                anyhow::Ok(Some((plugins.plugins, jobs.jobs)))
            };
            Done::Read(filter, read.await.map_err(|error| error.to_string()))
        }
        Do::Send(action) => {
            let sent = match &action {
                Action::Switch { id, on } => recorder::switch_plugin(data_dir, id, *on).await,
                Action::Job { id, act } => recorder::act_on_job(data_dir, *id, act).await.map(|()| false),
            };
            Done::Sent(action, sent.map_err(|error| error.to_string()))
        }
    }
}

/// The page's state. `act` and `done` change it and say what work follows.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Plugins {
    pub shown: Shown,
    /// The job state the list is filtered by.
    pub filter: Option<&'static str>,
    /// Misa's own words for the last refused change of each row.
    pub refused: BTreeMap<String, String>,
    /// Plugins whose last switch waits for Misa's next start.
    pub after_restart: BTreeSet<String>,
    /// Rows with a change on its way to Misa. A second press waits for the first.
    pub sending: BTreeSet<String>,
}

impl Plugins {
    /// Called each time the page opens.
    pub fn opened(&mut self) -> Vec<Do> {
        vec![Do::Read(self.filter)]
    }

    pub fn act(&mut self, act: Act) -> Vec<Do> {
        match act {
            Act::Filter(filter) if filter != self.filter => {
                self.filter = filter;
                vec![Do::Read(filter)]
            }
            Act::Filter(_) => Vec::new(),
            Act::Press(key) => {
                let Shown::Live { plugins, jobs } = &self.shown else { return Vec::new() };
                // Only what the live lists still offer is sent.
                let Some(action) = actions(plugins, jobs).into_iter().find(|action| action.key() == key) else { return Vec::new() };
                let row = action.row();
                if !self.sending.insert(row.clone()) {
                    return Vec::new();
                }
                self.refused.remove(&row);
                vec![Do::Send(action)]
            }
        }
    }

    pub fn done(&mut self, done: Done) -> Vec<Do> {
        match done {
            // A read for a filter that was since changed is dropped; its own read follows.
            Done::Read(filter, _) if filter != self.filter => {}
            Done::Read(_, read) => {
                self.shown = match read {
                    Ok(Some((plugins, jobs))) => {
                        // A refusal stays on its row until that row is pressed again or leaves the
                        // list, so another row's reload can't wipe it before it is read.
                        let rows: BTreeSet<String> = plugins
                            .iter()
                            .map(|plugin| format!("plugin-{}", plugin.id))
                            .chain(jobs.iter().map(|job| format!("job-{}", job.id)))
                            .collect();
                        self.refused.retain(|row, _| rows.contains(row));
                        Shown::Live { plugins, jobs }
                    }
                    Ok(None) => Shown::NotRunning,
                    Err(error) => Shown::Failed(error),
                };
            }
            Done::Sent(action, sent) => {
                self.sending.remove(&action.row());
                match sent {
                    Ok(later) => {
                        if let Action::Switch { id, .. } = action {
                            if later {
                                self.after_restart.insert(id);
                            } else {
                                self.after_restart.remove(&id);
                            }
                        }
                        return vec![Do::Read(self.filter)];
                    }
                    Err(error) => {
                        self.refused.insert(action.row(), error);
                    }
                }
            }
        }
        Vec::new()
    }
}

#[component]
fn Quiet(children: Element) -> Element {
    rsx! { p { class: "text-sm text-muted-foreground", {children} } }
}

#[component]
fn PluginRow(plugin: Plugin, page: Plugins, on: EventHandler<Act>) -> Element {
    let is_on = is_on(&plugin);
    let kind = if plugin.kind == "outside" { "Outside, sandboxed" } else { "Built in" };
    let row = format!("plugin-{}", plugin.id);
    let hidden_page = section_of(&plugin.id).filter(|_| !is_on);
    let refused = page.refused.get(&row).cloned();
    let failed = (plugin.state == "failed").then(|| plugin.error.clone().unwrap_or_else(|| "It stopped without a reason.".into()));
    let has_below = failed.is_some()
        || !plugin.requires.is_empty()
        || plugin.restarts_last_hour > 0
        || page.after_restart.contains(&plugin.id)
        || hidden_page.is_some()
        || refused.is_some();
    rsx! {
        Row {
            label: plugin.name.clone(),
            hint: format!("{} · {kind} · v{}", state_words(&plugin), plugin.version),
            below: has_below.then(|| rsx! {
                div { class: "flex flex-col gap-1",
                    if let Some(error) = failed {
                        div { id: "failed-{row}", Failed { "{error}" } }
                    }
                    if !plugin.requires.is_empty() {
                        Quiet { "May use: {plugin.requires.join(\", \")}" }
                    }
                    if plugin.restarts_last_hour > 0 {
                        Quiet { "Restarted {plugin.restarts_last_hour} times in the last hour" }
                    }
                    if page.after_restart.contains(&plugin.id) {
                        Quiet { "Takes effect when Misa restarts." }
                    }
                    if let Some(section) = hidden_page {
                        Quiet { "Its {section.name()} page is hidden while it's off." }
                    }
                    if let Some(error) = refused {
                        div { id: "refused-{row}", Failed { "{error}" } }
                    }
                }
            }),
            if plugin.id == CONTROL_PLUGIN {
                // Shown on and locked: the window's own controls can't be turned off from the window.
                Switch { id: "locked-{plugin.id}", checked: true, disabled: true, aria_label: "{plugin.name} on, always" }
            } else {
                Switch {
                    id: "{row}",
                    checked: is_on,
                    disabled: page.sending.contains(&row),
                    aria_label: "{plugin.name} on",
                    onclick: {
                        let key = row.clone();
                        move |_| on.call(Act::Press(key.clone()))
                    },
                }
            }
        }
    }
}

#[component]
fn JobRow(job: Job, offered: Option<Action>, page: Plugins, now: i64, on: EventHandler<Act>) -> Element {
    let row = format!("job-{}", job.id);
    let refused = page.refused.get(&row).cloned();
    let has_below = job.last_error.is_some() || refused.is_some();
    rsx! {
        Row {
            label: job_name(&job.kind),
            hint: job_line(&job, now),
            below: has_below.then(|| rsx! {
                div { class: "flex flex-col gap-1",
                    if let Some(error) = job.last_error.clone() {
                        div { id: "job-error-{job.id}", Failed { "{error}" } }
                    }
                    if let Some(error) = refused {
                        div { id: "refused-{row}", Failed { "{error}" } }
                    }
                }
            }),
            if let Some(Action::Job { act, .. }) = offered.clone() {
                Button {
                    id: offered.as_ref().map(Action::key).unwrap_or_default(),
                    variant: ButtonVariant::Outline,
                    size: ButtonSize::Sm,
                    disabled: page.sending.contains(&row),
                    aria_label: if act == "retry" { format!("Retry job {}", job.id) } else { format!("Cancel job {}", job.id) },
                    onclick: {
                        let key = offered.as_ref().map(Action::key).unwrap_or_default();
                        move |_| on.call(Act::Press(key.clone()))
                    },
                    if act == "retry" {
                        RefreshCw { class: "size-4" }
                        "Retry"
                    } else {
                        X { class: "size-4" }
                        "Cancel"
                    }
                }
            }
        }
    }
}

/// The page as it shows for `page`, with ages counted from `now`.
#[component]
pub fn PluginsView(page: Plugins, now: i64, on: EventHandler<Act>) -> Element {
    let (plugins, jobs) = match &page.shown {
        Shown::Live { plugins, jobs } => (plugins.clone(), jobs.clone()),
        other => {
            let line = match other {
                Shown::NotRunning => "Misa isn't running. Open Misa to see and change plugins.".to_string(),
                Shown::Failed(error) => error.clone(),
                _ => "Reading plugins…".to_string(),
            };
            return rsx! {
                Page { title: "Plugins and jobs",
                    if matches!(other, Shown::Failed(_)) {
                        Failed { "{line}" }
                    } else {
                        Says { "{line}" }
                    }
                }
            };
        }
    };
    let offered = actions(&plugins, &jobs);
    let no_jobs = match page.filter {
        None => "No background jobs yet.".to_string(),
        Some(state) => format!("No {state} jobs."),
    };
    rsx! {
        Page { title: "Plugins and jobs",
            Group { title: "Plugins", icon: IconType::Blocks, about: "Each plugin adds one part of Misa. Turn off what you don't use.",
                for plugin in plugins {
                    PluginRow { key: "{plugin.id}", plugin, page: page.clone(), on }
                }
            }
            Group { title: "Background jobs", icon: IconType::ListChecks, about: "The newest work Misa did or queued away from the window.",
                div { role: "group", "aria-label": "Show jobs", class: "flex flex-wrap gap-2",
                    for (label, filter) in FILTERS {
                        button {
                            key: "{label}",
                            r#type: "button",
                            class: TOGGLE,
                            "data-filter": "{label}",
                            "data-state": if page.filter == filter { "on" } else { "off" },
                            "aria-pressed": "{page.filter == filter}",
                            onclick: move |_| on.call(Act::Filter(filter)),
                            if page.filter == filter {
                                icons::Check { class: "size-3.5" }
                            }
                            "{label}"
                        }
                    }
                }
                if jobs.is_empty() {
                    Says { "{no_jobs}" }
                }
                for job in jobs {
                    JobRow {
                        key: "{job.id}",
                        offered: offered.iter().find(|action| matches!(action, Action::Job { id, .. } if *id == job.id)).cloned(),
                        job,
                        page: page.clone(),
                        now,
                        on,
                    }
                }
            }
        }
    }
}

/// The page with its state: each piece of work runs away from the page, and
/// may ask for more work when it ends.
#[component]
pub fn PluginsPage() -> Element {
    let start = use_context::<Start>();
    let shell = use_context::<Shell>();
    let mut page = use_signal(Plugins::default);
    let data_dir = use_signal(|| start.data_dir.clone());

    let carry_out = move |work: Vec<Do>| {
        for first in work {
            spawn(async move {
                let mut queue = vec![first];
                while let Some(next) = queue.pop() {
                    let done = perform(next, &data_dir.peek().clone()).await;
                    queue.extend(page.write().done(done));
                }
            });
        }
    };
    use_effect(move || {
        if (shell.nav)().open == Section::Plugins {
            let work = page.write().opened();
            carry_out(work);
        }
    });

    rsx! {
        PluginsView {
            page: page.read().clone(),
            now: now_ms(),
            on: move |act: Act| {
                let work = page.write().act(act);
                carry_out(work);
            },
        }
    }
}

#[cfg(test)]
#[path = "plugins_tests.rs"]
mod tests;
