//! Checks come from the recorder, which owns the shortcut and microphone.
use dioxus::prelude::*;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use crate::app::{Reading, Section, Shell};
use crate::parts::{capitalised, Failed, Says};
use crate::recorder::{self, SettingsState};
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use super::settings::{shortcut_check, ShortcutCheck};

pub const DOWNLOAD: &str = "models/download";

#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
pub struct Transfer {
    pub active: bool,
    pub cancelled: bool,
    pub written: u64,
    pub total: u64,
    pub error: Option<String>,
}

impl Transfer {
    pub fn progress(&self) -> String {
        if self.cancelled {
            return "Cancelling".into();
        }
        if self.total == 0 {
            return "Connecting".into();
        }
        format!("Downloading {}%", self.written.saturating_mul(100) / self.total)
    }
}

#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
pub struct Speech {
    pub active: String,
    pub languages: Vec<String>,
    pub microphone: bool,
    pub accessibility: bool,
    pub local: Vec<String>,
    #[serde(default)]
    pub managed: Vec<String>,
    pub transfers: BTreeMap<String, Transfer>,
}

impl Speech {
    pub async fn read(dir: &Path) -> Result<Self, String> {
        recorder::read(dir, DOWNLOAD).await.map_err(|e| format!("Could not check speech models. {e}"))?
            .ok_or_else(|| "Open Misa to check dictation.".into())
    }

    pub fn languages(&self) -> String {
        if self.languages.is_empty() {
            return "Automatic language detection".into();
        }
        self.languages.iter().map(|name| capitalised(name)).collect::<Vec<_>>().join(", ")
    }

    pub fn removable(&self, engine: &str, selected: &str) -> bool {
        self.active != engine && selected != engine && engine != "disabled"
            && self.local.iter().any(|name| name == engine)
            && self.managed.iter().any(|name| name == engine)
            && !self.transfers.get(engine).is_some_and(|transfer| transfer.active)
    }

    fn guidance(&self, settings: &SettingsState, whisper: bool) -> String {
        if !self.microphone || !self.accessibility {
            let missing = match (self.microphone, self.accessibility) {
                (false, false) => "Microphone and Accessibility",
                (false, _) => "Microphone",
                _ => "Accessibility",
            };
            return format!("Allow Misa under {missing} in System Settings > Privacy & Security. Then check again.");
        }
        let key = &settings.voice.shortcut;
        match shortcut_check(key, true, &settings.shortcut_status.dictation) {
            ShortcutCheck::Quiet if key.eq_ignore_ascii_case("off") => return "Choose a dictation shortcut above.".into(),
            ShortcutCheck::Checking | ShortcutCheck::Quiet => return "Waiting for Misa to confirm the shortcut.".into(),
            ShortcutCheck::Broken(why) => return format!("{why} Choose another dictation shortcut above."),
            ShortcutCheck::Works => {}
        }
        if whisper && self.active == "disabled" {
            return "Speech is off. Choose a model in AI models and restart Misa.".into();
        }
        if whisper && !self.local.contains(&self.active) {
            if let Some(transfer) = self.transfers.get(&self.active).filter(|t| t.active) {
                return format!("{} for {}. You can cancel in AI models.", transfer.progress(), self.active);
            }
            return format!("Download {} in AI models, or choose another model and restart Misa.", self.active);
        }
        use misa_config::DictationMode;
        let how = match settings.voice.mode {
            DictationMode::Auto => format!("Hold {key} while speaking, or tap it once to start and again to finish."),
            DictationMode::Hold => format!("Hold {key} while speaking. Release to finish."),
            DictationMode::Toggle => format!("Tap {key} to start and tap again to finish."),
        };
        format!("Click the field below. {how} Try saying “This is my first note.” If no words appear, check the microphone selection.")
    }
}

#[component]
pub fn VoiceSetup(data_dir: PathBuf, revision: u64) -> Element {
    let shell = use_context::<Shell>();
    let dir = use_signal(|| data_dir.clone());
    let native = use_memo(use_reactive((&revision,), move |(revision,)| {
        let _ = revision;
        misa_config::dictation::DictationPreferences::load(&data_dir).ok()
            .and_then(|p| p.engine.helper_arg().and_then(|_| super::dictation::ENGINES.iter().find(|(engine, _)| *engine == p.engine).map(|(_, name)| format!("{name} · {}", p.locale))))
    }));
    let native = native();
    let mut status = use_signal(|| None::<Result<Speech, String>>);
    let mut refresh = use_signal(|| 0_u64);
    use_effect(move || {
        let generation = refresh();
        status.set(None);
        spawn(async move {
            let dir = dir.peek().clone();
            loop {
                let read = Speech::read(&dir).await;
                if *refresh.peek() != generation { break; }
                let busy = read.as_ref().is_ok_and(|s| s.transfers.get(&s.active).is_some_and(|t| t.active));
                status.set(Some(read));
                if !busy { break; }
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            }
        });
    });
    let Reading::Running(state) = (shell.reading)() else { return rsx! { Says { "Waiting for the recorder." } } };
    let Some(settings) = state.settings else { return rsx! { Says { "Checking dictation settings." } } };
    if state.plugins_off.iter().any(|id| id == "models") {
        return rsx! { Says { "Enable AI models in Plugins to check the speech model." } };
    }
    rsx! {
        div { class: "flex flex-col gap-2",
            match status() {
                None => rsx! { Says { "Checking microphone, Accessibility and speech model." } },
                Some(Err(error)) => rsx! { Failed { "{error}" } },
                Some(Ok(speech)) => rsx! {
                    if let Some(name) = &native {
                        p { class: "text-sm font-medium", "{name}" }
                    } else {
                        p { class: "text-sm font-medium wrap-break-word", "{speech.active} · {speech.languages()}" }
                    }
                    Says { "{speech.guidance(&settings, native.is_none())}" }
                },
            }
            div { class: "flex flex-wrap gap-2",
                Button { variant: ButtonVariant::Outline, size: ButtonSize::Sm, onclick: move |_| shell.show(Section::Models), "AI models" }
                Button { variant: ButtonVariant::Ghost, size: ButtonSize::Sm, disabled: status().is_none(), onclick: move |_| refresh += 1, "Check again" }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pages::settings::from_file;

    fn setup() -> (Speech, SettingsState) {
        let mut settings = from_file(&misa_config::UserConfig::default());
        settings.voice.shortcut = "Option+Space".into();
        settings.shortcut_status.dictation = recorder::ShortcutStatusState {
            key: settings.voice.shortcut.clone(), state: "ok".into(), message: String::new(),
        };
        (Speech {
            active: "whisper-tiny".into(), languages: vec!["hindi".into(), "english".into()],
            microphone: true, accessibility: true, local: vec!["whisper-tiny".into()],
            managed: Vec::new(), transfers: BTreeMap::new(),
        }, settings)
    }

    #[test]
    fn declined_permissions_identify_what_to_allow_before_practice() {
        let (mut speech, settings) = setup();
        speech.microphone = false;
        assert!(speech.guidance(&settings, true).contains("Microphone in System Settings"));
        speech.accessibility = false;
        assert!(speech.guidance(&settings, true).contains("Microphone and Accessibility"));
        speech.microphone = true;
        assert!(speech.guidance(&settings, true).contains("Accessibility in System Settings"));
    }

    #[test]
    fn another_local_model_does_not_make_the_active_model_ready() {
        let (mut speech, settings) = setup();
        speech.local = vec!["whisper-large".into()];
        assert!(speech.guidance(&settings, true).contains("Download whisper-tiny"));
        speech.active = "disabled".into();
        assert!(speech.guidance(&settings, true).contains("Speech is off"));
        assert!(!speech.guidance(&settings, false).contains("Speech is off"));
    }

    #[test]
    fn practice_uses_the_confirmed_key_and_live_languages() {
        let (mut speech, mut settings) = setup();
        assert_eq!(speech.languages(), "Hindi, English");
        speech.languages.clear();
        assert_eq!(speech.languages(), "Automatic language detection");
        settings.voice.mode = misa_config::DictationMode::Toggle;
        assert!(speech.guidance(&settings, true).contains("Tap Option+Space"));
        settings.voice.shortcut = "Control+Space".into();
        assert!(speech.guidance(&settings, true).contains("Waiting"));
        settings.voice.shortcut = "off".into();
        assert!(speech.guidance(&settings, true).contains("Choose a dictation shortcut"));
    }
}
