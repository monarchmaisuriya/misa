//! The Models section: the runner and model each agent job uses, the speech
//! engine for Misa's next start, and the search-by-meaning model, which is
//! fixed. Each change goes to the running Misa, which saves it in
//! models.toml or store.bin.

use crate::controls::{action, choice, choices, failed_line, field_box, Look};
use crate::recorder::{self, JobModels, ModelsState};
use crate::sections::{group as group_heading, page, says, setting_row};
use crate::text_field::TextField;
use crate::theme::{Theme, Type};
use gpui::{div, prelude::*, AnyElement, Context, Div, Entity, SharedString, Task, Window};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use tokio::runtime::Handle;

/// The agent jobs, in the order the section lists them.
const JOBS: [&str; 3] = ["notes", "ask", "chat"];

pub struct Models {
    data_dir: PathBuf,
    background: Handle,
    shown: Shown,
    /// Misa's own words for the last refused change of each row, until the
    /// next successful read.
    refused: HashMap<&'static str, String>,
    /// One model field per job in `JOBS`.
    fields: [Entity<TextField>; 3],
    /// What each field last showed from Misa. A read fills a field only while
    /// its text still matches, so it never wipes a model being typed.
    filled: [String; 3],
}

#[derive(Debug, Clone, PartialEq)]
enum Shown {
    Reading,
    Live(ModelsState),
    NotRunning,
    Failed(String),
}

/// One thing that changes a choice when pressed. Drawing and pressing both
/// come from `picks`, so what is shown is what gets sent.
#[derive(Debug, Clone, PartialEq)]
struct Pick {
    id: String,
    label: String,
    /// The row whose refusal shows the answer.
    row: &'static str,
    route: &'static str,
    body: Value,
    picked: bool,
}

impl Models {
    pub fn new(data_dir: &Path, background: Handle, cx: &mut Context<Self>) -> Self {
        Self {
            data_dir: data_dir.to_path_buf(),
            background,
            shown: Shown::Reading,
            refused: HashMap::new(),
            fields: JOBS.map(|_| cx.new(|cx| TextField::new("The runner's default model", cx))),
            filled: Default::default(),
        }
    }

    /// Called each time the section opens, and after each accepted change.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let data_dir = self.data_dir.clone();
        self.away(async move { recorder::models(&data_dir).await }, cx, |this, read, cx| {
            this.shown = match read {
                Ok(Some(live)) => Shown::Live(live),
                Ok(None) => Shown::NotRunning,
                Err(error) => Shown::Failed(error.to_string()),
            };
            if let Shown::Live(live) = &this.shown {
                this.refused.clear();
                for ((field, filled), job) in this.fields.iter().zip(this.filled.iter_mut()).zip(JOBS) {
                    let saved = job_of(live, job).and_then(|job| job.chosen_model.clone()).unwrap_or_default();
                    if field.read(cx).text() == filled.as_str() {
                        field.update(cx, |field, cx| field.set_text(&saved, cx));
                    }
                    *filled = saved;
                }
            }
        })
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

    fn live(&self) -> Option<&ModelsState> {
        match &self.shown {
            Shown::Live(live) => Some(live),
            _ => None,
        }
    }

    /// Sends the pick with this id, unless it is already the choice.
    fn press(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(live) = self.live() else { return };
        let Some(pick) = picks(live).into_iter().find(|pick| pick.id == id) else { return };
        if !pick.picked {
            self.send(pick.row, pick.route, pick.body, cx);
        }
    }

    /// Saves the typed model for `job`, with the runner chosen for it. An
    /// empty field goes back to the runner's default model.
    fn save_model(&mut self, job: &'static str, cx: &mut Context<Self>) {
        let Some(chosen) = self.live().and_then(|live| job_of(live, job)).and_then(|job| job.chosen_runner.clone()) else {
            return;
        };
        let index = JOBS.iter().position(|&name| name == job).expect("job is one of JOBS");
        let typed = self.fields[index].read(cx).text().trim().to_string();
        let model = if typed.is_empty() { Value::Null } else { json!(typed) };
        self.send(job, "models", json!({ "job": job, "runner": chosen, "model": model }), cx);
    }

    /// Reads again after an accepted change; keeps Misa's words for a refused one.
    fn send(&mut self, row: &'static str, route: &'static str, body: Value, cx: &mut Context<Self>) {
        let data_dir = self.data_dir.clone();
        self.away(async move { recorder::change(&data_dir, route, body).await }, cx, move |this, sent, cx| match sent {
            Ok(()) => this.reload(cx),
            Err(error) => {
                this.refused.insert(row, error.to_string());
            }
        })
        .detach();
    }
}

fn job_of<'a>(live: &'a ModelsState, job: &str) -> Option<&'a JobModels> {
    live.jobs.iter().find(|each| each.job == job)
}

fn job_label(job: &str) -> &'static str {
    match job {
        "notes" => "Daily notes",
        "ask" => "Ask",
        _ => "Chat",
    }
}

pub(crate) fn runner_label(runner: &str) -> String {
    match runner {
        "opencode" => "OpenCode".into(),
        other => crate::sections::capitalised(other),
    }
}

/// What the job uses now, in words.
fn uses(job: &JobModels) -> String {
    let model = job.model.as_deref().unwrap_or("its default model");
    let mut line = format!("Uses {}, {model}.", runner_label(&job.runner));
    if job.runner_from_job_file {
        line.push_str(" The daily note's job.md names its runner, which wins over this choice.");
    }
    line
}

/// Every choice the section offers. Choosing another runner clears the
/// model, because a model name belongs to one runner.
fn picks(live: &ModelsState) -> Vec<Pick> {
    let mut picks = Vec::new();
    for job in JOBS {
        let Some(models) = job_of(live, job) else { continue };
        let row = job;
        picks.push(Pick {
            id: format!("{job}:runner:default"),
            label: "Default".into(),
            row,
            route: "models",
            body: json!({ "job": job, "runner": null, "model": null }),
            picked: models.chosen_runner.is_none(),
        });
        for runner in &live.runners {
            picks.push(Pick {
                id: format!("{job}:runner:{runner}"),
                label: runner_label(runner),
                row,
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
                    row,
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

/// An engine's name, with whether its file is on this Mac and whether
/// Misa suggests it, so a fast engine already downloaded is easy to find.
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

impl Models {
    fn choices_for(&self, live: &ModelsState, prefix: &str, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let items: Vec<_> = picks(live)
            .into_iter()
            .filter(|pick| pick.id.starts_with(prefix))
            .map(|pick| {
                let element = choice(SharedString::from(pick.id.clone()), pick.label.clone(), pick.picked, true, theme);
                let id = pick.id.clone();
                element.on_click(cx.listener(move |this, _, _, cx| this.press(&id, cx)))
            })
            .collect();
        choices("", items).into_any_element()
    }

    fn model_field(&self, job: &'static str, index: usize, can_save: bool, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let field = field_box(theme).flex_1().min_w_0().child(self.fields[index].clone());
        let save = action(SharedString::from(format!("{job}:model:save")), "Save", None, Look::Primary, can_save, theme).aria_label("Save model");
        let save = if can_save { save.on_click(cx.listener(move |this, _, _, cx| this.save_model(job, cx))) } else { save };
        let mut line = div().flex().items_center().gap_2().child(field).child(save);
        if !can_save {
            line = div()
                .flex()
                .flex_col()
                .gap_1()
                .child(line)
                .child(div().small().text_color(theme.muted).child("Choose a runner first; a model belongs to one runner."));
        }
        line.into_any_element()
    }
}

/// A label with its hint on the left, the control and any refusal on the right.
fn row(label: &'static str, hint: Option<String>, control: AnyElement, refused: Option<String>, theme: Theme) -> Div {
    let control = div()
        .flex()
        .flex_col()
        .gap_2()
        .child(control)
        .children(refused.map(|error| failed_line(SharedString::from(format!("refused:{label}")), error, theme)));
    setting_row(label, hint.map(SharedString::from), control, theme)
}

fn group(index: usize, title: &'static str, rows: Vec<Div>, theme: Theme) -> Div {
    div().flex().flex_col().child(group_heading(("group", index), title, theme)).children(rows)
}

impl Render for Models {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(window);
        let live = match &self.shown {
            Shown::Reading => return page("AI models", None::<Div>, says("Reading models", theme), theme),
            Shown::NotRunning => {
                return page("AI models", None::<Div>, says("Misa isn't running. Open Misa to see and change models.", theme), theme)
            }
            Shown::Failed(error) => return page("AI models", None::<Div>, says(error.clone(), theme), theme),
            Shown::Live(live) => live.clone(),
        };
        let mut job_rows = Vec::new();
        for (index, job) in JOBS.into_iter().enumerate() {
            let Some(models) = job_of(&live, job) else { continue };
            let control = div()
                .flex()
                .flex_col()
                .gap_2()
                .child(self.choices_for(&live, &format!("{job}:runner:"), theme, cx))
                .when(models.chosen_runner.as_deref() == Some("ollama") && !live.ollama_models.is_empty(), |line| {
                    line.child(self.choices_for(&live, &format!("{job}:ollama:"), theme, cx))
                })
                .child(self.model_field(job, index, models.chosen_runner.is_some(), theme, cx))
                .into_any_element();
            job_rows.push(row(job_label(job), Some(uses(models)), control, self.refused.get(job).cloned(), theme));
        }
        let speech = row(
            "Speech to text",
            Some("Misa uses the new engine after it restarts.".into()),
            self.choices_for(&live, "speech:", theme, cx),
            self.refused.get("speech").cloned(),
            theme,
        );
        let meaning = row(
            "Search by meaning",
            Some("Fixed: another model would need every moment indexed again.".into()),
            div().id("meaning-model").code().text_color(theme.muted).child(live.meaning_model.clone()).into_any_element(),
            None,
            theme,
        );
        let body = div()
            .id("models")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_8()
            .px_6()
            .pb_8()
            .child(group(0, "Agent jobs", job_rows, theme))
            .child(group(1, "Speech", vec![speech], theme))
            .child(group(2, "Search", vec![meaning], theme));
        page("AI models", None::<Div>, body, theme)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sections::harness::Shown as Window_;
    use std::sync::mpsc;
    use std::time::Duration;

    fn models_json() -> String {
        json!({
            "jobs": [
                { "job": "notes", "runner": "ollama", "model": "gemma4:12b", "chosen_runner": null, "chosen_model": null, "runner_from_job_file": true },
                { "job": "ask", "runner": "codex", "model": "gpt-5", "chosen_runner": "codex", "chosen_model": "gpt-5", "runner_from_job_file": false },
                { "job": "chat", "runner": "claude", "model": null, "chosen_runner": null, "chosen_model": null, "runner_from_job_file": false },
            ],
            "runners": ["ollama", "claude", "codex", "opencode"],
            "speech_engine": "whisper-large-v3-turbo",
            "speech_engines": ["whisper-large-v3-turbo", "parakeet"],
            "meaning_model": "granite-embedding",
            "speech_on_mac": ["whisper-large-v3-turbo"],
            "suggested_speech": "parakeet",
            "ollama_models": ["gemma4:12b", "llama3.3"],
        })
        .to_string()
    }

    fn live() -> ModelsState {
        serde_json::from_str(&models_json()).unwrap()
    }

    #[test]
    fn speech_choices_say_which_are_on_this_mac_and_which_is_suggested() {
        let labels: Vec<_> = picks(&live()).into_iter().filter(|pick| pick.row == "speech").map(|pick| pick.label).collect();
        assert_eq!(labels, ["whisper-large-v3-turbo (on this Mac)", "parakeet (suggested)"]);
    }

    #[test]
    fn a_job_on_ollama_offers_its_pulled_models_and_only_that_job_does() {
        let mut live = live();
        live.jobs[1].chosen_runner = Some("ollama".into());
        live.jobs[1].chosen_model = Some("llama3.3".into());
        let ollama: Vec<_> = picks(&live).into_iter().filter(|pick| pick.id.contains(":ollama:")).collect();
        let ids: Vec<_> = ollama.iter().map(|pick| pick.id.as_str()).collect();
        assert_eq!(ids, ["ask:ollama:gemma4:12b", "ask:ollama:llama3.3"]);
        assert_eq!(ollama[1].body, json!({ "job": "ask", "runner": "ollama", "model": "llama3.3" }));
        assert_eq!(ollama.iter().map(|pick| pick.picked).collect::<Vec<_>>(), [false, true]);
    }

    #[test]
    fn an_older_misa_without_the_new_lists_still_reads() {
        let mut old: Value = serde_json::from_str(&models_json()).unwrap();
        for key in ["speech_on_mac", "suggested_speech", "ollama_models"] {
            old.as_object_mut().unwrap().remove(key);
        }
        let live: ModelsState = serde_json::from_value(old).unwrap();
        let labels: Vec<_> = picks(&live).into_iter().filter(|pick| pick.row == "speech").map(|pick| pick.label).collect();
        assert_eq!(labels, ["whisper-large-v3-turbo", "parakeet"]);
    }

    /// A stand-in for the running Misa. Answers `/control/models`, keeps
    /// each POST as (route, body), and refuses any POST whose body contains
    /// `refuse`.
    fn fake_misa(folder: &Path, refuse: Option<&'static str>) -> mpsc::Receiver<(String, Value)> {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::fs::write(folder.join("config.toml"), format!("api_port = {port}\n")).unwrap();
        std::fs::write(folder.join("control-token"), "control\n").unwrap();
        let (sent, asked) = mpsc::channel();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut head = Vec::new();
                let mut byte = [0];
                while !head.ends_with(b"\r\n\r\n") {
                    if stream.read_exact(&mut byte).is_err() {
                        break;
                    }
                    head.push(byte[0]);
                }
                let head = String::from_utf8_lossy(&head).to_lowercase();
                let length = head
                    .lines()
                    .find_map(|line| line.strip_prefix("content-length: "))
                    .map_or(0, |n| n.trim().parse().unwrap());
                let mut body = vec![0; length];
                stream.read_exact(&mut body).unwrap();
                let body = String::from_utf8(body).unwrap();
                let (status, reply) = if let Some(route) = head.strip_prefix("post ") {
                    let route = route.split_whitespace().next().unwrap().to_string();
                    let refused = refuse.is_some_and(|word| body.contains(word));
                    let _ = sent.send((route, serde_json::from_str(&body).unwrap()));
                    if refused {
                        ("400 Bad Request", r#"{"error":"a model name has no spaces"}"#.to_string())
                    } else {
                        ("200 OK", r#"{"ok":true}"#.to_string())
                    }
                } else {
                    ("200 OK", models_json())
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

    struct Open {
        window: Window_<Models>,
        asked: mpsc::Receiver<(String, Value)>,
        _folder: tempfile::TempDir,
        _runtime: tokio::runtime::Runtime,
    }

    fn open(refuse: Option<&'static str>, running: bool) -> Open {
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();
        let folder = tempfile::tempdir().unwrap();
        let asked = if running {
            fake_misa(folder.path(), refuse)
        } else {
            // A port nothing listens on: Misa is not running.
            let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
            std::fs::write(folder.path().join("config.toml"), format!("api_port = {port}\n")).unwrap();
            std::fs::write(folder.path().join("control-token"), "control\n").unwrap();
            mpsc::channel().1
        };
        let (data_dir, background) = (folder.path().to_path_buf(), runtime.handle().clone());
        let mut window = Window_::new(move |_, cx| {
            let mut models = Models::new(&data_dir, background, cx);
            models.reload(cx);
            models
        });
        window.until("the models", |this| !matches!(this.shown, Shown::Reading));
        Open { window, asked, _folder: folder, _runtime: runtime }
    }

    impl Open {
        fn sent(&mut self) -> (String, Value) {
            self.asked.recv_timeout(Duration::from_secs(5)).unwrap()
        }

        fn nothing_sent(&mut self) {
            assert!(self.asked.recv_timeout(Duration::from_millis(300)).is_err(), "nothing should have been sent");
        }

        fn press(&mut self, id: &str) {
            let id = id.to_string();
            self.window.act(move |this, _, cx| this.press(&id, cx));
        }

        fn type_model(&mut self, job: &'static str, text: &'static str) {
            self.window.act(move |this, _, cx| {
                let index = JOBS.iter().position(|&name| name == job).unwrap();
                this.fields[index].update(cx, |field, cx| field.set_text(text, cx));
            });
        }
    }

    #[test]
    fn choosing_a_runner_sends_its_job_and_clears_the_model() {
        let mut open = open(None, true);
        open.press("ask:runner:claude");
        assert_eq!(open.sent(), ("/control/models".into(), json!({ "job": "ask", "runner": "claude", "model": null })));
        open.press("notes:runner:opencode");
        assert_eq!(open.sent(), ("/control/models".into(), json!({ "job": "notes", "runner": "opencode", "model": null })));
        open.press("ask:runner:default");
        assert_eq!(open.sent(), ("/control/models".into(), json!({ "job": "ask", "runner": null, "model": null })));
    }

    #[test]
    fn the_runner_already_chosen_sends_nothing() {
        let mut open = open(None, true);
        open.press("ask:runner:codex");
        open.press("chat:runner:default");
        open.nothing_sent();
    }

    #[test]
    fn each_field_shows_the_saved_model() {
        let mut open = open(None, true);
        let texts = open.window.act(|this, _, cx| this.fields.each_ref().map(|field| field.read(cx).text().to_string()));
        assert_eq!(texts, ["".to_string(), "gpt-5".to_string(), "".to_string()]);
    }

    #[test]
    fn a_typed_model_is_saved_with_the_chosen_runner_and_an_empty_one_goes_back_to_the_default() {
        let mut open = open(None, true);
        open.type_model("ask", " gpt-5.1 ");
        open.window.act(|this, _, cx| this.save_model("ask", cx));
        assert_eq!(open.sent(), ("/control/models".into(), json!({ "job": "ask", "runner": "codex", "model": "gpt-5.1" })));
        open.type_model("ask", "");
        open.window.act(|this, _, cx| this.save_model("ask", cx));
        assert_eq!(open.sent(), ("/control/models".into(), json!({ "job": "ask", "runner": "codex", "model": null })));
    }

    #[test]
    fn a_read_after_a_save_keeps_a_model_still_being_typed() {
        let mut open = open(None, true);
        open.window.until("the first read", |this| this.live().is_some());
        open.type_model("chat", "llama3.3");
        open.window.act(|this, _, cx| {
            this.shown = Shown::Reading;
            this.reload(cx);
        });
        open.window.until("the read", |this| this.live().is_some());
        let chat = open.window.act(|this, _, cx| this.fields[2].read(cx).text().to_string());
        assert_eq!(chat, "llama3.3");
    }

    #[test]
    fn a_model_is_not_sent_for_a_job_without_a_chosen_runner() {
        let mut open = open(None, true);
        open.type_model("chat", "sonnet");
        open.window.act(|this, _, cx| this.save_model("chat", cx));
        open.nothing_sent();
    }

    #[test]
    fn the_speech_engine_goes_to_its_own_route() {
        let mut open = open(None, true);
        open.press("speech:parakeet");
        assert_eq!(open.sent(), ("/control/models/speech".into(), json!({ "engine": "parakeet" })));
    }

    #[test]
    fn a_refused_change_shows_misas_words_under_its_row() {
        let mut open = open(Some("bad name"), true);
        open.type_model("ask", "bad name");
        open.window.act(|this, _, cx| this.save_model("ask", cx));
        open.sent();
        open.window.until("the refusal", |this| this.refused.contains_key("ask"));
        let refused = open.window.act(|this, _, _| this.refused.clone());
        assert_eq!(refused.get("ask").map(String::as_str), Some("a model name has no spaces"));
        assert_eq!(refused.len(), 1);
    }

    #[test]
    fn a_runner_named_in_job_md_is_said_in_the_hint() {
        let open = open(None, true);
        let live = open.window_live();
        assert!(uses(job_of(&live, "notes").unwrap()).contains("job.md names its runner"));
        assert!(!uses(job_of(&live, "ask").unwrap()).contains("job.md"));
        assert_eq!(uses(job_of(&live, "ask").unwrap()), "Uses Codex, gpt-5.");
        assert_eq!(uses(job_of(&live, "chat").unwrap()), "Uses Claude, its default model.");
    }

    impl Open {
        fn window_live(mut self) -> ModelsState {
            self.window.act(|this, _, _| this.live().cloned()).expect("models were read")
        }
    }

    #[test]
    fn without_misa_the_section_says_so_and_offers_nothing() {
        let mut open = open(None, false);
        assert_eq!(open.window.act(|this, _, _| this.shown.clone()), Shown::NotRunning);
        open.press("ask:runner:claude");
        open.nothing_sent();
    }

    #[test]
    fn draws_every_group() {
        let mut open = open(None, true);
        open.window.draw("models");
    }
}
