//! The Get started page: shown in place of the open page until setup is
//! marked done. It offers the speech model suggested for this Mac and the
//! way to the AI models page. Once neither is left to do, setup is marked
//! done without the Done button.
//!
//! `Speech` holds what the page knows, `GetStartedView` draws it, and
//! `GetStartedPage` reads Misa's models and writes the setup marker.

use std::path::Path;

use dioxus::prelude::*;
use icons::Cpu;
use serde_json::json;

use crate::app::{Section, Shell, Start};
use crate::parts::{IconType, Failed, Group, Page, Row, Says};
use crate::recorder::{self, ModelsState};
use crate::ui::button::{Button, ButtonSize, ButtonVariant};

/// The file in the data folder that says setup is done.
pub const MARKER: &str = "setup-done";

/// Marks setup done, so the page does not open at the next start.
pub fn mark_setup_done(data_dir: &Path) -> std::io::Result<()> {
    std::fs::write(data_dir.join(MARKER), b"")
}

/// Whether nothing the page lists is left to do: the suggested speech model
/// is in use, and every job has a model to run with.
pub fn nothing_left(models: &ModelsState) -> bool {
    Speech::from(Ok(Some(models.clone()))).offer().is_none() && !models.jobs.iter().any(crate::pages::models::needs_model)
}

/// What is known about the speech model.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Speech {
    #[default]
    Reading,
    NotRunning,
    Failed(String),
    /// The engine Misa uses from its next start, and the one it suggests.
    Live { engine: String, suggested: Option<String> },
}

impl Speech {
    pub fn from(read: anyhow::Result<Option<ModelsState>>) -> Self {
        match read {
            Ok(Some(models)) => Self::Live { engine: models.speech_engine, suggested: models.suggested_speech },
            Ok(None) => Self::NotRunning,
            Err(error) => Self::Failed(format!("Misa's models could not be read: {error}")),
        }
    }

    /// The engine to offer: the suggested one, unless it is already in use.
    pub fn offer(&self) -> Option<&str> {
        match self {
            Self::Live { engine, suggested: Some(suggested) } if suggested != engine => Some(suggested),
            _ => None,
        }
    }

    /// The line that says where the speech model stands, when there is no offer.
    pub fn line(&self) -> Option<String> {
        match self {
            Self::Reading => Some("Reading Misa's models".into()),
            Self::NotRunning => Some("Start Misa to see the speech model suggested for this Mac.".into()),
            Self::Failed(_) => None,
            Self::Live { engine, suggested: None } => Some(format!("Misa uses {engine} to turn speech into text.")),
            Self::Live { engine, suggested: Some(suggested) } if suggested == engine => {
                Some(format!("{engine} is in use, the model suggested for this Mac."))
            }
            Self::Live { .. } => None,
        }
    }
}

/// Asks Misa to use `engine` for speech, then reads the models again.
/// The text is why the change failed.
pub async fn use_engine(data_dir: &Path, engine: &str) -> (Option<String>, Speech) {
    let changed = recorder::change(data_dir, "models/speech", json!({ "engine": engine })).await;
    (changed.err().map(|error| format!("{error:#}")), Speech::from(recorder::models(data_dir).await))
}

#[component]
pub fn GetStartedView(
    speech: Speech,
    /// Why the last change or the Done button failed.
    failed: Option<String>,
    on_use: EventHandler<String>,
    on_models: EventHandler<()>,
    on_done: EventHandler<()>,
) -> Element {
    rsx! {
        Page {
            title: "Get started",
            about: "Two choices worth a look before Misa records your day.",
            if let Some(failed) = failed {
                Failed { "{failed}" }
            }
            Group { title: "Speech", icon: IconType::AudioLines,
                if let Speech::Failed(error) = &speech {
                    Failed { "{error}" }
                }
                if let Some(line) = speech.line() {
                    Says { "{line}" }
                }
                if let Some(engine) = speech.offer().map(str::to_string) {
                    Row {
                        label: "Use {engine} for speech",
                        hint: "Suggested for this Mac's memory. It takes effect when Misa starts again.",
                        Button {
                            variant: ButtonVariant::Outline,
                            size: ButtonSize::Sm,
                            onclick: move |_| on_use.call(engine.clone()),
                            icons::Check {}
                            "Use"
                        }
                    }
                }
            }
            Group { title: "AI models", icon: IconType::Cpu,
                Row {
                    label: "Notes and chat",
                    hint: "Choose which agent and model write notes and answer in chat.",
                    Button { variant: ButtonVariant::Outline, size: ButtonSize::Sm, onclick: move |_| on_models.call(()),
                        Cpu { class: "size-4" }
                        "Open Models"
                    }
                }
            }
            div { class: "flex justify-end",
                Button { id: "finish-setup", size: ButtonSize::Sm, onclick: move |_| on_done.call(()),
                    icons::Check {}
                    "Done"
                }
            }
        }
    }
}

/// The page, joined to Misa and to the setup marker.
#[component]
pub fn GetStartedPage() -> Element {
    let start = use_context::<Start>();
    let mut shell = use_context::<Shell>();
    let mut speech = use_signal(Speech::default);
    let mut failed = use_signal(|| None::<String>);
    let data_dir = use_signal(|| start.data_dir.clone());
    // Whether every job had a model when the page read Misa's models.
    let mut jobs_ready = use_signal(|| false);
    // Setup with nothing left to do is marked done, and the page goes.
    let mut leave_when_done = move |nothing_left: bool| {
        if nothing_left && mark_setup_done(&data_dir.peek()).is_ok() {
            shell.get_started.set(false);
        }
    };

    use_future(move || async move {
        let dir = data_dir.peek().clone();
        let read = recorder::models(&dir).await;
        if let Ok(Some(models)) = &read {
            jobs_ready.set(!models.jobs.iter().any(crate::pages::models::needs_model));
            leave_when_done(nothing_left(models));
        }
        speech.set(Speech::from(read));
    });

    rsx! {
        GetStartedView {
            speech: speech.read().clone(),
            failed: failed.read().clone(),
            on_use: move |engine: String| {
                spawn(async move {
                    let dir = data_dir.peek().clone();
                    let (error, read) = use_engine(&dir, &engine).await;
                    leave_when_done(error.is_none() && matches!(read, Speech::Live { .. }) && read.offer().is_none() && jobs_ready());
                    failed.set(error);
                    speech.set(read);
                });
            },
            on_models: move |_| shell.show(Section::Models),
            on_done: move |_| match mark_setup_done(&data_dir.peek()) {
                Ok(()) => shell.get_started.set(false),
                Err(error) => failed.set(Some(format!("Couldn't save that setup is done: {error}"))),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake_misa::FakeMisa;
    use std::sync::Arc;

    fn html(speech: Speech, failed: Option<String>) -> String {
        #[component]
        fn Shown(speech: Speech, failed: Option<String>) -> Element {
            rsx! { GetStartedView { speech, failed, on_use: |_| {}, on_models: |_| {}, on_done: |_| {} } }
        }
        let mut dom = VirtualDom::new_with_props(Shown, ShownProps { speech, failed });
        dom.rebuild_in_place();
        crate::page::keep_sample(dioxus_ssr::render(&dom))
    }

    fn live(engine: &str, suggested: Option<&str>) -> Speech {
        Speech::Live { engine: engine.into(), suggested: suggested.map(Into::into) }
    }

    fn models(engine: &str, suggested: &str) -> String {
        json!({
            "jobs": [], "runners": [], "speech_engine": engine, "speech_engines": [engine, suggested],
            "meaning_model": "m", "suggested_speech": suggested
        })
        .to_string()
    }

    #[test]
    fn first_use_orders_speech_and_models_before_done() {
        let body = html(live("whisper-small", Some("whisper-large")), None);
        crate::pages::settings::tests::sample("setup-speech", &body);
        crate::pages::settings::tests::sample("setup-offline", &html(Speech::NotRunning, None));
        let speech = body.find("Speech").unwrap();
        let models = body.find("AI models").unwrap();
        let done = body.find("Done").unwrap();
        assert!(speech < models && models < done, "Done appears before setup choices");
    }

    #[test]
    fn each_speech_state_reads_in_its_own_words() {
        let page = html(Speech::Reading, None);
        assert!(page.contains(">Get started<") && page.contains(">Done<") && page.contains("Open Models"));
        assert!(page.contains("Reading Misa&#39;s models"));
        assert!(html(Speech::NotRunning, None).contains("Start Misa to see the speech model suggested for this Mac."));
        assert!(html(Speech::from(Err(anyhow::anyhow!("refused"))), None).contains("Misa&#39;s models could not be read: refused"));
        assert!(html(live("whisper-small", None), None).contains("Misa uses whisper-small to turn speech into text."));
        assert!(html(live("whisper-small", Some("whisper-small")), None)
            .contains("whisper-small is in use, the model suggested for this Mac."));
    }

    #[test]
    fn the_use_row_shows_only_when_the_suggestion_differs_from_the_engine_in_use() {
        let offered = html(live("whisper-small", Some("whisper-large")), None);
        assert!(offered.contains("Use whisper-large for speech") && offered.contains(">Use<"));
        assert!(offered.contains("It takes effect when Misa starts again."));
        assert!(!offered.contains("Misa uses"));
        for speech in [Speech::Reading, Speech::NotRunning, live("a", None), live("a", Some("a"))] {
            assert!(!html(speech, None).contains(">Use<"));
        }
        assert!(html(Speech::Reading, Some("no room".into())).contains("no room"));
    }

    #[test]
    fn nothing_is_left_once_the_suggested_speech_model_is_in_use_and_every_job_has_a_model() {
        let read = |engine: &str, job_model: serde_json::Value| -> ModelsState {
            let mut models: serde_json::Value = serde_json::from_str(&models(engine, "whisper-large")).unwrap();
            models["jobs"] = json!([{ "job": "notes", "runner": "ollama", "model": job_model, "chosen_runner": null, "chosen_model": null, "runner_from_job_file": false }]);
            serde_json::from_value(models).unwrap()
        };
        assert!(nothing_left(&read("whisper-large", json!("gemma4:12b"))));
        assert!(!nothing_left(&read("whisper-small", json!("gemma4:12b"))), "the suggested speech model is still offered");
        assert!(!nothing_left(&read("whisper-large", json!(null))), "notes cannot run without a model");
    }

    #[test]
    fn done_writes_the_setup_marker() {
        let folder = tempfile::tempdir().unwrap();
        assert!(!folder.path().join("setup-done").exists());
        mark_setup_done(folder.path()).unwrap();
        assert!(folder.path().join("setup-done").exists());
        assert!(mark_setup_done(&folder.path().join("missing")).is_err());
    }

    #[tokio::test]
    async fn use_sends_the_engine_to_misa_and_reads_the_models_again() {
        let misa = FakeMisa::running(Arc::new(|method, _, _| match method {
            "post" => (200, "{}".into()),
            _ => (200, models("whisper-large", "whisper-large")),
        }));
        let (error, speech) = use_engine(&misa.data_dir(), "whisper-large").await;
        assert_eq!(error, None);
        let (method, route, body) = misa.sent();
        assert_eq!((method.as_str(), route.ends_with("/control/models/speech"), body), ("post", true, json!({ "engine": "whisper-large" })));
        assert_eq!(speech, live("whisper-large", Some("whisper-large")));

        let refusing = FakeMisa::running(Arc::new(|method, _, _| match method {
            "post" => (500, "{}".into()),
            _ => (200, models("whisper-small", "whisper-large")),
        }));
        let (error, speech) = use_engine(&refusing.data_dir(), "whisper-large").await;
        assert!(error.is_some());
        assert_eq!(speech.offer(), Some("whisper-large"));
        assert_eq!(Speech::from(recorder::models(&FakeMisa::stopped().data_dir()).await), Speech::NotRunning);
    }
}
