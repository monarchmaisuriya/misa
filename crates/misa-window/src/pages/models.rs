//! The AI models page: the runner and model each agent job uses, the speech
//! engine for Misa's next start, and the search-by-meaning model, which is
//! fixed. Each change goes to the running Misa, which saves it in
//! models.toml or store.bin.

use dioxus::prelude::*;
use icons::Check;
use serde_json::{json, Value};
use std::collections::BTreeMap;

use crate::app::{Section, Shell, Start};
use crate::parts::{IconType, capitalised, Confirm, Failed, Group, Page, Row, SaveStatus, Says, Sends, TOGGLE};
use crate::recorder::{self, JobModels, ModelsState};
use crate::ui::input::Input;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use super::voice_setup::{Speech, DOWNLOAD};

/// The agent jobs, in the order the page lists them.
pub const JOBS: [&str; 4] = ["notes", "ask", "chat", "writing"];

#[derive(Debug, Clone, PartialEq, Default)]
pub enum Shown {
    #[default]
    Reading,
    Live(ModelsState),
    NotRunning,
    Failed(String),
}

/// One thing that changes a choice when pressed. Drawing and pressing both
/// come from `picks`, so what is shown is what gets sent.
#[derive(Debug, Clone, PartialEq)]
pub struct Pick {
    pub id: String,
    pub label: String,
    /// The row whose refusal shows the answer.
    pub row: &'static str,
    pub route: &'static str,
    pub body: Value,
    pub picked: bool,
}

/// A change for the running Misa: POST `/control/<route>` with `body`.
#[derive(Debug, Clone, PartialEq)]
pub struct Send {
    pub row: &'static str,
    pub route: &'static str,
    pub body: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Act {
    Press(String),
    Rescan,
    Download(String, bool),
    ReviewRemoval(String),
    RemoveConfirmed(String, u64),
    CancelRemoval(u64),
    FilterChanged,
    Type(&'static str, String),
    /// The job's model field was left, or Enter was pressed in it.
    Save(&'static str),
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Models {
    removing: Option<String>,
    read_version: u64,
    reading: bool,
    review_id: u64,
    pub shown: Shown,
    pub speech: Option<Result<Speech, String>>,
    /// Misa's own words for the last refused change of each row, until the
    /// next successful read.
    pub refused: BTreeMap<&'static str, String>,
    /// The model typed for each job in `JOBS`.
    pub typed: [String; 4],
    /// What each field last showed from Misa. A read fills a field only while
    /// its text still matches, so it never wipes a model being typed.
    filled: [String; 4],
    /// The changes on their way to Misa, one at a time.
    pub sends: Sends<Send>,
}

#[derive(Clone, Copy, PartialEq)]
struct Scan {
    visit: u64,
    refresh: u64,
}

impl Scan {
    fn matches(self, visit: u64, refresh: u64) -> bool {
        self == Self { visit, refresh }
    }
}

impl Models {
    fn begin_read(&mut self, visit: u64) -> Scan {
        self.removing = None;
        self.reading = true;
        self.read_version += 1;
        Scan { visit, refresh: self.read_version }
    }

    fn finish_read(&mut self, scan: Scan, visit: u64, read: anyhow::Result<Option<ModelsState>>) {
        if scan.matches(visit, self.read_version) {
            self.reading = false;
            self.read(read);
        }
    }

    pub fn live(&self) -> Option<&ModelsState> {
        match &self.shown {
            Shown::Live(live) => Some(live),
            _ => None,
        }
    }

    /// Takes what Misa answered when asked for the models.
    pub fn read(&mut self, read: anyhow::Result<Option<ModelsState>>) {
        self.removing = None;
        self.shown = match read {
            Ok(Some(live)) => Shown::Live(live),
            Ok(None) => Shown::NotRunning,
            Err(error) => Shown::Failed(error.to_string()),
        };
        let Shown::Live(live) = &self.shown else { return };
        self.refused.clear();
        for (index, job) in JOBS.into_iter().enumerate() {
            let saved = job_of(live, job).and_then(saved_model).unwrap_or_default();
            if self.typed[index] == self.filled[index] {
                self.typed[index] = saved.clone();
            }
            self.filled[index] = saved;
        }
    }

    fn can_remove(&self, engine: &str) -> bool {
        !self.reading && self.sends.state() != crate::parts::SaveState::Saving && self.live().is_some_and(|live| {
            live.speech_engines.iter().any(|item| item == engine)
                && self.speech.as_ref().and_then(|read| read.as_ref().ok())
                    .is_some_and(|status| status.removable(engine, &live.speech_engine))
        })
    }

    /// What to send for `act`, if anything.
    pub fn act(&mut self, act: Act) -> Option<Send> {
        if matches!(act, Act::CancelRemoval(id) if id != self.review_id) {
            return None;
        }
        if !matches!(act, Act::RemoveConfirmed(..)) {
            self.removing = None;
        }
        match act {
            Act::Rescan | Act::FilterChanged | Act::CancelRemoval(_) => None,
            Act::ReviewRemoval(engine) => {
                if self.can_remove(&engine) {
                    self.review_id += 1;
                    self.removing = Some(engine);
                }
                None
            }
            Act::RemoveConfirmed(engine, id) => {
                if id != self.review_id || self.removing.take()? != engine || !self.can_remove(&engine) {
                    return None;
                }
                Some(Send { row: "speech", route: "models/remove", body: json!({ "engine": engine, "confirmed": true }) })
            }
            Act::Download(engine, cancel) => {
                let status = self.speech.as_ref()?.as_ref().ok()?;
                if !self.live()?.speech_engines.contains(&engine) || engine == "disabled"
                    || status.local.contains(&engine)
                    || status.transfers.get(&engine).is_some_and(|t| t.active) != cancel {
                    return None;
                }
                Some(Send { row: "speech", route: DOWNLOAD, body: json!({ "engine": engine, "cancel": cancel }) })
            }
            Act::Type(job, text) => {
                self.typed[index_of(job)?] = text;
                None
            }
            // The pick already in force sends nothing.
            Act::Press(id) => {
                let pick = picks(self.live()?).into_iter().find(|pick| pick.id == id)?;
                (!pick.picked).then_some(Send { row: pick.row, route: pick.route, body: pick.body })
            }
            // The typed model goes with the runner the job uses now. An empty
            // field clears a saved model. The model already saved sends nothing.
            Act::Save(job) => {
                let state = job_of(self.live()?, job)?;
                let typed = self.typed[index_of(job)?].trim();
                if state.runner == "none" || typed == saved_model(state).unwrap_or_default() {
                    return None;
                }
                let model = if typed.is_empty() { Value::Null } else { json!(typed) };
                Some(Send { row: job, route: "models", body: json!({ "job": job, "runner": state.runner, "model": model }) })
            }
        }
    }

    /// Takes Misa's answer to a change. True when the page should read again.
    pub fn sent(&mut self, row: &'static str, sent: anyhow::Result<()>) -> bool {
        match sent {
            Ok(()) => true,
            Err(error) => {
                self.refused.insert(row, error.to_string());
                false
            }
        }
    }
}

fn index_of(job: &str) -> Option<usize> {
    JOBS.iter().position(|&name| name == job)
}

pub fn job_of<'a>(live: &'a ModelsState, job: &str) -> Option<&'a JobModels> {
    live.jobs.iter().find(|each| each.job == job)
}

/// The model saved for the runner the job uses now. A model saved for another
/// runner is not in force, so the field does not show it.
fn saved_model(job: &JobModels) -> Option<String> {
    (job.chosen_runner.as_deref() == Some(job.runner.as_str())).then(|| job.chosen_model.clone()).flatten()
}

/// Whether the job cannot run until a model is chosen.
pub fn needs_model(job: &JobModels) -> bool {
    job.runner == "ollama" && job.model.is_none()
}

fn job_label(job: &str) -> &'static str {
    match job {
        "notes" => "Notes, call summaries and memory",
        "ask" => "Ask",
        "writing" => "Actions on selected text",
        _ => "Chat",
    }
}

pub fn runner_label(runner: &str) -> String {
    match runner {
        "opencode" => "OpenCode".into(),
        other => capitalised(other),
    }
}

/// What the job uses now, in words.
pub fn uses(job: &JobModels) -> String {
    if job.runner == "none" {
        return "Off. Choose a program to switch it on.".into();
    }
    let model = job.model.as_deref().unwrap_or(if needs_model(job) { "no model chosen" } else { "its default model" });
    let mut line = format!("Uses {}, {model}.", runner_label(&job.runner));
    if job.runner_from_job_file {
        line.push_str(" The daily note's job.md names its runner, which wins over this choice.");
    }
    line
}

/// Every choice the page offers. The notes row sets the same notes runner as
/// Settings, so the two pages cannot disagree; the other jobs keep their own
/// choice, and "Default" follows the notes runner. A model is offered for the
/// runner the job uses now.
pub fn picks(live: &ModelsState) -> Vec<Pick> {
    let mut picks = Vec::new();
    for job in JOBS {
        let Some(models) = job_of(live, job) else { continue };
        let notes = job == "notes";
        let notes_runner = |runner: &str| json!({ "kind": "notes_runner", "value": runner });
        picks.push(if notes {
            Pick {
                id: format!("{job}:runner:none"),
                label: "Off".into(),
                row: job,
                route: "settings",
                body: notes_runner("none"),
                picked: models.runner == "none",
            }
        } else {
            Pick {
                id: format!("{job}:runner:default"),
                label: "Default".into(),
                row: job,
                route: "models",
                body: json!({ "job": job, "runner": null, "model": null }),
                picked: models.chosen_runner.is_none(),
            }
        });
        for runner in &live.runners {
            let (route, body, picked) = if notes {
                ("settings", notes_runner(runner), models.runner == *runner)
            } else {
                ("models", json!({ "job": job, "runner": runner, "model": null }), models.chosen_runner.as_ref() == Some(runner))
            };
            picks.push(Pick { id: format!("{job}:runner:{runner}"), label: runner_label(runner), row: job, route, body, picked });
        }
        if models.runner == "ollama" {
            for model in &live.ollama_models {
                picks.push(Pick {
                    id: format!("{job}:ollama:{model}"),
                    label: model.clone(),
                    row: job,
                    route: "models",
                    body: json!({ "job": job, "runner": "ollama", "model": model }),
                    picked: models.model.as_ref() == Some(model),
                });
            }
        }
    }
    for engine in &live.speech_engines {
        picks.push(Pick {
            id: format!("speech:{engine}"),
            label: speech_label(live, engine),
            row: "speech",
            route: "models/speech",
            body: json!({ "engine": engine }),
            picked: *engine == live.speech_engine,
        });
    }
    picks
}

/// An engine's name, with whether its file is on this Mac and whether Misa
/// suggests it, so a fast engine already downloaded is easy to find.
fn speech_label(live: &ModelsState, engine: &str) -> String {
    let notes: Vec<&str> = [
        live.speech_on_mac.iter().any(|each| each == engine).then_some("on this Mac"),
        (live.suggested_speech.as_deref() == Some(engine)).then_some("suggested"),
    ]
    .into_iter()
    .flatten()
    .collect();
    if notes.is_empty() {
        engine.to_string()
    } else {
        format!("{engine} ({})", notes.join(", "))
    }
}

/// The picks whose id starts with `prefix`, as one row of toggles.
#[component]
fn Choices(name: String, picks: Vec<Pick>, on: EventHandler<Act>) -> Element {
    rsx! {
        div { role: "group", "aria-label": name, class: "flex flex-wrap gap-2",
            for pick in picks {
                button {
                    key: "{pick.id}",
                    r#type: "button",
                    class: TOGGLE,
                    "data-pick": "{pick.id}",
                    "data-state": if pick.picked { "on" } else { "off" },
                    "aria-pressed": "{pick.picked}",
                    onclick: {
                        let id = pick.id.clone();
                        move |_| on.call(Act::Press(id.clone()))
                    },
                    if pick.picked {
                        Check { class: "size-3.5" }
                    }
                    "{pick.label}"
                }
            }
        }
    }
}

fn starting(all: &[Pick], prefix: &str) -> Vec<Pick> {
    all.iter().filter(|pick| pick.id.starts_with(prefix)).cloned().collect()
}

#[component]
fn JobRow(job: &'static str, models: Models, on: EventHandler<Act>) -> Element {
    let Some(live) = models.live() else { return rsx! {} };
    let Some(state) = job_of(live, job) else { return rsx! {} };
    let all = picks(live);
    let label = job_label(job);
    let on_ollama = state.runner == "ollama";
    let listed = !live.ollama_models.is_empty();
    let can_save = state.runner != "none";
    let in_use = state.model.clone().unwrap_or_else(|| if on_ollama { "A model's name" } else { "The runner's default model" }.into());
    let typed = index_of(job).map(|index| models.typed[index].clone()).unwrap_or_default();
    let refused = models.refused.get(job).cloned();
    rsx! {
        Row {
            label,
            label_for: "{job}-model",
            hint: uses(state),
            below: rsx! {
                div { class: "flex flex-col gap-2",
                    Choices { name: "{label} runner", picks: starting(&all, &format!("{job}:runner:")), on }
                    if needs_model(state) {
                        Failed { "Ollama needs a model. Pick one below or type its name." }
                    }
                    if on_ollama && !listed {
                        p { class: "text-sm text-muted-foreground", "Ollama isn't answering, so its models can't be listed. Type the model's name." }
                    }
                    if on_ollama && listed {
                        Choices { name: "{label} Ollama model", picks: starting(&all, &format!("{job}:ollama:")), on }
                    }
                    Input {
                        id: "{job}-model",
                        class: "h-8 font-mono",
                        placeholder: in_use,
                        value: typed,
                        disabled: !can_save,
                        oninput: move |event: FormEvent| on.call(Act::Type(job, event.value())),
                        oncommit: move |_| on.call(Act::Save(job)),
                    }
                    if let Some(words) = refused {
                        Failed { "{words}" }
                    }
                }
            },
        }
    }
}

fn model_hint(engine: &str) -> &'static str {
    match engine {
        "whisper-tiny" | "whisper-tiny-quantized" => "Multilingual · Favors speed",
        "whisper-large" | "whisper-large-quantized" => "Multilingual · Favors accuracy",
        "whisper-large-v3-turbo" | "whisper-large-v3-turbo-quantized" => "Multilingual · Balances speed and accuracy",
        "disabled" => "Turn off speech recognition for calls and Whisper dictation",
        _ => "Language coverage unknown",
    }
}

#[component]
fn SpeechCatalog(models: Models, on: EventHandler<Act>) -> Element {
    let mut local_only = use_signal(|| false);
    let review_id = models.review_id;
    let Some(live) = models.live() else { return rsx! {} };
    let status = models.speech.as_ref().and_then(|result| result.as_ref().ok());
    let local = status.map_or(&live.speech_on_mac, |speech| &speech.local);
    let visible = live.speech_engines.iter().filter(|name| !local_only() || local.contains(name));
    rsx! {
        Group { title: "Speech", icon: IconType::AudioLines,
            Row {
                label: "Speech to text",
                hint: "For calls and Whisper dictation. Restart Misa after changing this model.",
                below: rsx! {
                    if let Some(speech) = status {
                        Says { "Now using {speech.active} · {speech.languages()}" }
                    }
                    if let Some(Err(error)) = models.speech.as_ref() {
                        Failed { "{error}" }
                    }
                    if let Some(error) = models.refused.get("speech") {
                        Failed { "{error}" }
                    }
                    if local_only() && local.is_empty() {
                        Says { "No local models. Turn off On this Mac to see available downloads." }
                    }
                },
                button {
                    r#type: "button", class: TOGGLE,
                    "data-state": if local_only() { "on" } else { "off" },
                    "aria-pressed": "{local_only()}",
                    onclick: move |_| { on.call(Act::FilterChanged); local_only.toggle(); },
                    "On this Mac"
                }
                Button { variant: ButtonVariant::Outline, size: ButtonSize::Sm, onclick: move |_| on.call(Act::Rescan), "Rescan" }
            }
            for engine in visible {
                {
                    let picked = *engine == live.speech_engine;
                    let installed = local.contains(engine);
                    let transfer = status.and_then(|s| s.transfers.get(engine));
                    let active = transfer.is_some_and(|t| t.active);
                    let mut hint = model_hint(engine).to_string();
                    if live.suggested_speech.as_ref() == Some(engine) { hint.push_str(" · Suggested for this Mac"); }
                    if installed { hint.push_str(" · On this Mac"); }
                    let id = format!("speech:{engine}");
                    let name = engine.clone();
                    let can_download = status.is_some() && engine != "disabled" && !installed;
                    let label = if active { "Cancel" } else { "Download" };
                    let removable = status.is_some_and(|s| s.removable(engine, &live.speech_engine));
                    if installed && status.is_some_and(|s| !s.managed.contains(engine)) {
                        hint.push_str(" · Protected file (shared or unverified)");
                    }
                    let confirm = engine.clone();
                    rsx! {
                        Row {
                            key: "{engine}",
                            label: engine.clone(),
                            hint,
                            below: rsx! {
                                for remove in models.removing.iter().filter(|pending| removable && *pending == engine).cloned() {
                                    Confirm {
                                        key: "{review_id}",
                                        question: "Delete {engine} from this Mac? You will need to download it again before use.",
                                        yes: "Delete model", destructive: true,
                                        return_focus: "remove-model-{engine}",
                                        yes_name: "Delete {engine}",
                                        on_cancel: move |_| on.call(Act::CancelRemoval(review_id)),
                                        on_yes: move |_| on.call(Act::RemoveConfirmed(remove.clone(), review_id)),
                                    }
                                }
                                if let Some(task) = transfer.filter(|_| !installed) {
                                    if task.active {
                                        Says { "{task.progress()}" }
                                    } else if task.cancelled {
                                        Says { "Download cancelled. Download again to start over." }
                                    } else if let Some(error) = &task.error {
                                        Failed { "{error}" }
                                    }
                                }
                            },
                            if removable {
                                Button {
                                    id: "remove-model-{engine}",
                                    disabled: !models.can_remove(engine),
                                    variant: ButtonVariant::Ghost, size: ButtonSize::Sm,
                                    aria_label: "Delete {engine}",
                                    onclick: move |_| on.call(Act::ReviewRemoval(confirm.clone())),
                                    "Delete"
                                }
                            }
                            if can_download {
                                Button {
                                    variant: ButtonVariant::Outline, size: ButtonSize::Sm,
                                    aria_label: "{label} {engine}",
                                    disabled: active && transfer.is_some_and(|t| t.cancelled),
                                    onclick: move |_| on.call(Act::Download(name.clone(), active)),
                                    "{label}"
                                }
                            }
                            button {
                                r#type: "button", class: TOGGLE, "data-pick": "{id}",
                                "aria-pressed": "{picked}", "aria-label": if picked { "Selected {engine}" } else { "Use {engine}" },
                                "data-state": if picked { "on" } else { "off" },
                                disabled: can_download && !picked,
                                onclick: move |_| on.call(Act::Press(id.clone())),
                                if picked { Check { class: "size-3.5" } "Selected" } else { "Use" }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[component]
pub fn ModelsView(models: Models, on: EventHandler<Act>) -> Element {
    let live = match &models.shown {
        Shown::Reading => return rsx! { Page { title: "AI models", Says { "Reading models" } } },
        Shown::NotRunning => {
            return rsx! { Page { title: "AI models", Says { "Misa isn't running. Open Misa to see and change models." } } }
        }
        Shown::Failed(error) => return rsx! { Page { title: "AI models", Failed { "{error}" } } },
        Shown::Live(live) => live,
    };
    // The shell keeps Models mounted while other settings can change dictation.
    let visible = try_consume_context::<Shell>().is_none_or(|shell| (shell.nav)().open == Section::Models);
    rsx! {
        Page { title: "AI models", action: rsx! { SaveStatus { state: models.sends.state() } },
            if let Some(start) = try_consume_context::<Start>().filter(|_| visible) {
                Group { title: "Dictation", icon: IconType::AudioLines,
                    Row {
                        label: "Chat and dictation shortcut",
                        hint: "Select a model, download it if needed, then save. Audio stays on this Mac.",
                        below: rsx! { super::dictation::ModelPicker { data_dir: start.data_dir, expanded: true } },
                    }
                }
            }
            SpeechCatalog { models: models.clone(), on }
            Group { title: "Agent jobs", icon: IconType::Bot,
                for job in JOBS {
                    JobRow { key: "{job}", job, models: models.clone(), on }
                }
            }
            Group { title: "Search", icon: IconType::Search,
                Row { label: "Search by meaning", hint: "Fixed: another model would need every moment indexed again.",
                    span { id: "meaning-model", class: "font-mono text-sm text-muted-foreground", "{live.meaning_model}" }
                }
            }
        }
    }
}

/// The page with its state: reads when it opens and after each accepted change.
#[component]
pub fn ModelsPage() -> Element {
    let start = use_context::<Start>();
    let shell = use_context::<Shell>();
    let mut models = use_signal(Models::default);
    let visit = (shell.nav)().generation;
    use_effect(move || {
        let _ = (shell.nav)().generation;
        let _ = (shell.get_started)();
        models.write().removing = None;
    });
    let data_dir = use_signal(|| start.data_dir.clone());

    let mut refresh = use_signal(|| 0_u64);
    use_effect(move || {
        if (shell.nav)().open != Section::Models { return; }
        let scan = Scan { visit: (shell.nav)().generation, refresh: refresh() };
        models.write().speech = None;
        spawn(async move {
            let dir = data_dir.peek().clone();
            loop {
                let status = Speech::read(&dir).await;
                if !scan.matches(shell.nav.peek().generation, *refresh.peek()) || shell.nav.peek().open != Section::Models { break; }
                let busy = status.as_ref().is_ok_and(|s| s.transfers.values().any(|t| t.active));
                if models.peek().speech.as_ref() != Some(&status) {
                    let mut state = models.write();
                    state.removing = None;
                    state.speech = Some(status);
                }
                if !busy { break; }
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            }
        });
    });
    let reload = move || {
        let mut models = models;
        let scan = models.write().begin_read(shell.nav.peek().generation);
        spawn(async move {
            let read = recorder::models(&data_dir.peek().clone()).await;
            models.write().finish_read(scan, shell.nav.peek().generation, read);
        });
    };
    use_effect(move || {
        if (shell.nav)().open == Section::Models {
            reload();
        }
    });

    rsx! {
        ModelsView {
            models: models.read().clone(),
            on: move |act: Act| {
                if shell.nav.peek().generation != visit || *shell.get_started.peek() {
                    return;
                }
                if act == Act::Rescan {
                    models.write().act(act);
                    refresh += 1;
                    reload();
                    return;
                }
                let Some(send) = models.write().act(act) else { return };
                let Some(first) = models.write().sends.start(send) else { return };
                spawn(async move {
                    let mut next = Some(first);
                    while let Some(send) = next {
                        let sent = recorder::change(&data_dir.peek().clone(), send.route, send.body).await;
                        let kept = models.write().sent(send.row, sent);
                        if matches!(send.route, DOWNLOAD | "models/remove") {
                            models.write().speech = None;
                            refresh += 1;
                            if kept { models.write().refused.remove("speech"); }
                        } else if kept {
                            reload();
                        }
                        next = models.write().sends.ended(kept);
                    }
                });
            },
        }
    }
}

#[cfg(test)]
#[path = "models_tests.rs"]
mod tests;
