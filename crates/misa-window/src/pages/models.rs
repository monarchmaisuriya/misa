//! The AI models page: the runner and model each agent job uses, the speech
//! engine for Misa's next start, and the search-by-meaning model, which is
//! fixed. Each change goes to the running Misa, which saves it in
//! models.toml or store.bin.

use dioxus::prelude::*;
use icons::Check;
use serde_json::{json, Value};
use std::collections::BTreeMap;

use crate::app::{Section, Shell, Start};
use crate::parts::{capitalised, Failed, Group, Page, Row, Says, TOGGLE};
use crate::recorder::{self, JobModels, ModelsState};
use crate::ui::button::{Button, ButtonSize};
use crate::ui::input::Input;

/// The agent jobs, in the order the page lists them.
pub const JOBS: [&str; 3] = ["notes", "ask", "chat"];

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
    pub typed: [String; 3],
    /// What each field last showed from Misa. A read fills a field only while
    /// its text still matches, so it never wipes a model being typed.
    filled: [String; 3],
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
            let saved = job_of(live, job).and_then(|job| job.chosen_model.clone()).unwrap_or_default();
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
            // The typed model goes with the runner chosen for the job. An
            // empty field goes back to the runner's default model.
            Act::Save(job) => {
                let chosen = job_of(self.live()?, job)?.chosen_runner.clone()?;
                let typed = self.typed[index_of(job)?].trim();
                let model = if typed.is_empty() { Value::Null } else { json!(typed) };
                Some(Send { row: job, route: "models", body: json!({ "job": job, "runner": chosen, "model": model }) })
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

fn job_label(job: &str) -> &'static str {
    match job {
        "notes" => "Daily notes",
        "ask" => "Ask",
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
    let model = job.model.as_deref().unwrap_or("its default model");
    let mut line = format!("Uses {}, {model}.", runner_label(&job.runner));
    if job.runner_from_job_file {
        line.push_str(" The daily note's job.md names its runner, which wins over this choice.");
    }
    line
}

/// Every choice the page offers. Choosing another runner clears the model,
/// because a model name belongs to one runner.
pub fn picks(live: &ModelsState) -> Vec<Pick> {
    let mut picks = Vec::new();
    for job in JOBS {
        let Some(models) = job_of(live, job) else { continue };
        picks.push(Pick {
            id: format!("{job}:runner:default"),
            label: "Default".into(),
            row: job,
            route: "models",
            body: json!({ "job": job, "runner": null, "model": null }),
            picked: models.chosen_runner.is_none(),
        });
        for runner in &live.runners {
            picks.push(Pick {
                id: format!("{job}:runner:{runner}"),
                label: runner_label(runner),
                row: job,
                route: "models",
                body: json!({ "job": job, "runner": runner, "model": null }),
                picked: models.chosen_runner.as_ref() == Some(runner),
            });
        }
        if models.chosen_runner.as_deref() == Some("ollama") {
            for model in &live.ollama_models {
                picks.push(Pick {
                    id: format!("{job}:ollama:{model}"),
                    label: model.clone(),
                    row: job,
                    route: "models",
                    body: json!({ "job": job, "runner": "ollama", "model": model }),
                    picked: models.chosen_model.as_ref() == Some(model),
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
    let on_ollama = state.chosen_runner.as_deref() == Some("ollama") && !live.ollama_models.is_empty();
    let can_save = state.chosen_runner.is_some();
    let typed = index_of(job).map(|index| models.typed[index].clone()).unwrap_or_default();
    let refused = models.refused.get(job).cloned();
    rsx! {
        Row {
            label,
            hint: uses(state),
            below: rsx! {
                div { class: "flex flex-col gap-2",
                    Choices { name: "{label} runner", picks: starting(&all, &format!("{job}:runner:")), on }
                    if on_ollama {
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
                            placeholder: "The runner's default model",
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
                            "Save"
                        }
                    }
                    if !can_save {
                        p { class: "text-sm text-muted-foreground", "Choose a runner first; a model belongs to one runner." }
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
            Group { title: "Agent jobs",
                for job in JOBS {
                    JobRow { key: "{job}", job, models: models.clone(), on }
                }
            }
            Group { title: "Speech",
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
            Group { title: "Search",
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
