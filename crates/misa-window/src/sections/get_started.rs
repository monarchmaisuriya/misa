//! The Get started page: shown when the window opens until the owner presses
//! Done, which writes `setup-done` in Misa's folder. It offers the speech model
//! suggested for this Mac and a way to the Models page. It changes no recording.

use crate::controls::{action, failed_line, Look};
use crate::recorder::{self, ModelsState};
use crate::sections::{page, says, setting_row};
use crate::theme::Theme;
use gpui::{div, prelude::*, Context, EventEmitter, Task, Window};
use serde_json::json;
use std::path::{Path, PathBuf};
use tokio::runtime::Handle;

const MARKER: &str = "setup-done";

/// True until the owner has pressed Done once.
pub fn needs_setup(data_dir: &Path) -> bool {
    !data_dir.join(MARKER).exists()
}

pub fn mark_setup_done(data_dir: &Path) -> std::io::Result<()> {
    std::fs::write(data_dir.join(MARKER), b"")
}

/// The speech engine Misa suggests for this Mac, and whether it is already the choice.
#[derive(Debug, Clone, PartialEq)]
struct SpeechOffer {
    engine: String,
    in_use: bool,
}

fn speech_offer(live: &ModelsState) -> Option<SpeechOffer> {
    let engine = live.suggested_speech.clone()?;
    Some(SpeechOffer { in_use: engine == live.speech_engine, engine })
}

/// What the page asks the window to do.
pub enum Leave {
    /// Done was pressed and the marker is written.
    Done,
    OpenModels,
}

impl EventEmitter<Leave> for GetStarted {}

pub struct GetStarted {
    data_dir: PathBuf,
    background: Handle,
    shown: Shown,
    /// Why the last press failed, until the next one.
    failed: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
enum Shown {
    Reading,
    Live(ModelsState),
    NotRunning,
    Failed(String),
}

impl GetStarted {
    pub fn new(data_dir: &Path, background: Handle) -> Self {
        Self { data_dir: data_dir.to_path_buf(), background, shown: Shown::Reading, failed: None }
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let data_dir = self.data_dir.clone();
        self.away(async move { recorder::models(&data_dir).await }, cx, |this, read, _| {
            this.shown = match read {
                Ok(Some(live)) => Shown::Live(live),
                Ok(None) => Shown::NotRunning,
                Err(error) => Shown::Failed(format!("{error:#}")),
            };
        })
        .detach();
    }

    /// Runs `work` away from the window, then `then` with its result.
    fn away<T: Send + 'static>(
        &self,
        work: impl std::future::Future<Output = T> + Send + 'static,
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

    fn use_speech(&mut self, engine: String, cx: &mut Context<Self>) {
        let data_dir = self.data_dir.clone();
        let body = json!({ "engine": engine });
        self.away(async move { recorder::change(&data_dir, "models/speech", body).await }, cx, |this, sent, cx| match sent {
            Ok(_) => {
                this.failed = None;
                this.reload(cx);
            }
            Err(error) => this.failed = Some(format!("{error:#}")),
        })
        .detach();
    }

    pub(crate) fn press_done(&mut self, cx: &mut Context<Self>) {
        match mark_setup_done(&self.data_dir) {
            Ok(()) => cx.emit(Leave::Done),
            Err(error) => {
                self.failed = Some(format!("Couldn't save that setup is done: {error}"));
                cx.notify();
            }
        }
    }
}

impl Render for GetStarted {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(window);
        let speech = match &self.shown {
            Shown::Reading => says("Reading Misa's models", theme).px_0().into_any_element(),
            Shown::NotRunning => says("Start Misa to see the speech model suggested for this Mac.", theme).px_0().into_any_element(),
            Shown::Failed(error) => {
                failed_line("speech-failed", format!("Misa's models could not be read: {error}"), theme).into_any_element()
            }
            Shown::Live(live) => match speech_offer(live) {
                None => says(format!("Misa uses {} to turn speech into text.", live.speech_engine), theme).px_0().into_any_element(),
                Some(offer) if offer.in_use => {
                    says(format!("{} is in use, the model suggested for this Mac.", offer.engine), theme).px_0().into_any_element()
                }
                Some(offer) => {
                    let engine = offer.engine.clone();
                    setting_row(
                        format!("Use {} for speech", offer.engine),
                        Some("Suggested for this Mac's memory. It takes effect when Misa starts again.".into()),
                        action("use-speech", "Use", None, Look::Secondary, true, theme)
                            .on_click(cx.listener(move |this, _, _, cx| this.use_speech(engine.clone(), cx))),
                        theme,
                    )
                    .into_any_element()
                }
            },
        };
        let body = div()
            .id("get-started")
            .size_full()
            .overflow_y_scroll()
            .px_6()
            .pb_6()
            .flex()
            .flex_col()
            .gap_3()
            .child(speech)
            .child(setting_row(
                "Notes and chat",
                Some("Choose which agent and model write notes and answer in chat.".into()),
                action("open-models", "Open Models", Some("cpu"), Look::Secondary, true, theme)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(Leave::OpenModels))),
                theme,
            ))
            .when_some(self.failed.clone(), |body, failed| body.child(failed_line("get-started-failed", failed, theme)));
        let done = action("setup-done", "Done", None, Look::Primary, true, theme).on_click(cx.listener(|this, _, _, cx| this.press_done(cx)));
        page("Get started", Some(done), body, theme)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn live(engine: &str, suggested: Option<&str>) -> ModelsState {
        serde_json::from_value(serde_json::json!({
            "jobs": [],
            "runners": [],
            "meaning_model": "m",
            "speech_engine": engine,
            "speech_engines": ["whisper-large-v3-turbo", "whisper-tiny"],
            "suggested_speech": suggested,
        }))
        .unwrap()
    }

    #[test]
    fn setup_is_needed_until_done_writes_the_marker() {
        let folder = tempfile::tempdir().unwrap();
        assert!(needs_setup(folder.path()));
        mark_setup_done(folder.path()).unwrap();
        assert!(!needs_setup(folder.path()));
        assert!(folder.path().join("setup-done").is_file());
    }

    #[test]
    fn the_suggested_speech_model_is_offered_and_says_when_it_is_already_in_use() {
        assert_eq!(
            speech_offer(&live("whisper-large-v3-turbo", Some("whisper-tiny"))),
            Some(SpeechOffer { engine: "whisper-tiny".into(), in_use: false })
        );
        assert_eq!(
            speech_offer(&live("whisper-tiny", Some("whisper-tiny"))),
            Some(SpeechOffer { engine: "whisper-tiny".into(), in_use: true })
        );
        assert_eq!(speech_offer(&live("whisper-tiny", None)), None);
    }
}
