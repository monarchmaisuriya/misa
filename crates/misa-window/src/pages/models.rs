//! The AI models page: the runner and model each agent job uses, the speech
//! engine for Misa's next start, and the search-by-meaning model, which is
//! fixed. Each change goes to the running Misa, which saves it in
//! models.toml or store.bin.

use dioxus::prelude::*;
use icons::Check;
use serde_json::{json, Value};
use std::collections::BTreeMap;

use crate::app::{Section, Shell, Start};
use crate::parts::{IconType, capitalised, Failed, Group, Page, Row, Says, TOGGLE};
use crate::recorder::{self, JobModels, ModelsState};
use crate::ui::button::{Button, ButtonSize};
use crate::ui::input::Input;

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
    Type(&'static str, String),
    Save(&'static str),
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Models {
    pub shown: Shown,
    /// Misa's own words for the last refused change of each row, until the
    /// next successful read.
    pub refused: BTreeMap<&'static str, String>,
    /// The model typed for each job in `JOBS`.
    pub typed: [String; 4],
    /// What each field last showed from Misa. A read fills a field only while
    /// its text still matches, so it never wipes a model being typed.
    filled: [String; 4],
}

impl Models {
    pub fn live(&self) -> Option<&ModelsState> {
        match &self.shown {
            Shown::Live(live) => Some(live),
            _ => None,
        }
    }

    /// Takes what Misa answered when asked for the models.
    pub fn read(&mut self, read: anyhow::Result<Option<ModelsState>>) {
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

    /// What to send for `act`, if anything.
    pub fn act(&mut self, act: Act) -> Option<Send> {
        match act {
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
            // field clears a saved model, and sends nothing when none is saved.
            Act::Save(job) => {
                let state = job_of(self.live()?, job)?;
                let typed = self.typed[index_of(job)?].trim();
                if state.runner == "none" || (typed.is_empty() && saved_model(state).is_none()) {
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
                    form {
                        class: "flex items-center gap-2",
                        onsubmit: move |event| {
                            event.prevent_default();
                            on.call(Act::Save(job));
                        },
                        Input {
                            id: "{job}-model",
                            class: "h-8 flex-1 font-mono",
                            placeholder: in_use,
                            value: typed,
                            disabled: !can_save,
                            oninput: move |event: FormEvent| on.call(Act::Type(job, event.value())),
                        }
                        Button {
                            id: "{job}-model-save",
                            size: ButtonSize::Sm,
                            button_type: "submit",
                            aria_label: "Save {label} model",
                            disabled: !can_save,
                            icons::Save {}
                            "Save"
                        }
                    }
                    if let Some(words) = refused {
                        Failed { "{words}" }
                    }
                }
            },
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
    let speech = starting(&picks(live), "speech:");
    let speech_refused = models.refused.get("speech").cloned();
    rsx! {
        Page { title: "AI models",
            Group { title: "Agent jobs", icon: IconType::Bot,
                for job in JOBS {
                    JobRow { key: "{job}", job, models: models.clone(), on }
                }
            }
            Group { title: "Speech", icon: IconType::AudioLines,
                Row {
                    label: "Speech to text",
                    hint: "Misa uses the new engine after it restarts.",
                    below: rsx! {
                        div { class: "flex flex-col gap-2",
                            Choices { name: "Speech to text", picks: speech, on }
                            if let Some(words) = speech_refused {
                                Failed { "{words}" }
                            }
                        }
                    },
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
    let data_dir = use_signal(|| start.data_dir.clone());

    let reload = move || {
        spawn(async move {
            let read = recorder::models(&data_dir.peek().clone()).await;
            models.write().read(read);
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
                let Some(send) = models.write().act(act) else { return };
                spawn(async move {
                    let sent = recorder::change(&data_dir.peek().clone(), send.route, send.body).await;
                    if models.write().sent(send.row, sent) {
                        reload();
                    }
                });
            },
        }
    }
}

#[cfg(test)]
#[path = "models_tests.rs"]
mod tests;
