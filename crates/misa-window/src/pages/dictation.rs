//! Native dictation controls. Device discovery starts only when the editor opens.
use crate::ui::button::{Button, ButtonVariant};
use crate::ui::switch::Switch;
use cpal::traits::{DeviceTrait, HostTrait};
use dioxus::prelude::*;
use misa_config::dictation::{DictationPreferences, Engine, Overlay};
use std::path::PathBuf;

#[component]
pub fn DictationSettings(data_dir: PathBuf) -> Element {
    let mut updated = use_signal(|| 0u64);
    let mut open = use_signal(|| false);
    rsx! {
        super::voice_setup::VoiceSetup { revision: updated(), data_dir: data_dir.clone() }
        crate::ui::textarea::Textarea { aria_label: "Try dictation", rows: 2, placeholder: "Your words appear here" }
        div { class: "flex min-w-0 flex-col gap-3 text-sm",
            button {
                class: "flex h-8 items-center gap-2 self-start font-medium hover:underline",
                r#type: "button",
                aria_expanded: open(),
                onclick: move |_| open.toggle(),
                if open() { "Hide dictation settings" } else { "Speech model, microphone and text settings" }
            }
            if open() {
                Editor { data_dir, saved: move |_| updated += 1 }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacement_editor_reports_line_and_retains_equals_in_output() {
        assert_eq!(parse_rules("get hub = GitHub\n\nequals = =").unwrap(),
            vec![("get hub".into(), "GitHub".into()), ("equals".into(), "=".into())]);
        for bad in ["wrong", "  = x", "x = ", "GET HUB = another"] {
            assert!(parse_rules(&format!("get hub = GitHub\n{bad}")).unwrap_err().contains("line 2"));
        }
    }

    #[test]
    fn editor_names_switches_and_keeps_unavailable_input_visible() {
        let dir = tempfile::tempdir().unwrap();
        DictationPreferences {
            microphone: Some("Disconnected synthetic input".into()),
            channel: Some(1),
            ..Default::default()
        }.save(dir.path()).unwrap();
        let mut dom = VirtualDom::new_with_props(Editor, EditorProps { data_dir: dir.path().to_owned(), saved: None });
        dom.rebuild_in_place();
        let html = crate::page::keep_sample(dioxus_ssr::render(&dom));
        assert!(html.contains("Apple Speech") && html.contains("Apple Dictation"));
        assert!(html.contains("Rewrite with"));
        for label in ["Speech detection", "Parakeet", "Nemotron", "Canary", "Cohere"] {
            assert!(html.contains(label), "{label}");
        }
        assert!(html.contains("Disconnected synthetic input (unavailable)"));
        assert!(html.contains("Choose an available input channel before saving."));
        assert!(!html.contains("Toggle switch"));
        assert!(html.contains(r#"aria-label="Recording sounds""#));
    }

    #[test]
    fn streaming_controls_are_available_without_whisper_or_a_cloud_account() {
        let dir = tempfile::tempdir().unwrap();
        DictationPreferences {
            engine: Engine::Dictation,
            locale: "en-GB".into(),
            ..Default::default()
        }.save(dir.path()).unwrap();
        let mut dom = VirtualDom::new_with_props(Editor, EditorProps { data_dir: dir.path().to_owned(), saved: None });
        dom.rebuild_in_place();
        let html = crate::page::keep_sample(dioxus_ssr::render(&dom));
        for label in ["en-GB", "Check language", "Download language", "Apple Intelligence"] {
            assert!(html.contains(label), "{label}");
        }
        assert!(!html.contains("voice-translate"));
        assert!(!html.contains("API key"));
    }

    #[test]
    fn model_catalog_displays_every_choice_without_opening_a_dropdown() {
        let dir = tempfile::tempdir().unwrap();
        let mut dom = VirtualDom::new_with_props(ModelPicker, ModelPickerProps {
            data_dir: dir.path().to_owned(), expanded: true,
        });
        dom.rebuild_in_place();
        let page = crate::page::keep_sample(dioxus_ssr::render(&dom));
        assert_eq!(page.matches(r#"type="radio""#).count(), ENGINES.len());
        for (_, label) in ENGINES { assert!(page.contains(label), "{label}"); }
        assert!(page.contains("Save dictation model"));
    }

    #[test]
    fn speech_engine_controls_fit_both_picker_modes() {
        #[component]
        fn Picker(expanded: bool) -> Element {
            let value = use_signal(|| DictationPreferences { engine: Engine::Whisper, ..Default::default() });
            rsx! { EngineSettings { value, expanded } }
        }
        for (name, expanded) in [("dictation-compact", false), ("dictation-expanded", true)] {
            let mut dom = VirtualDom::new_with_props(Picker, PickerProps { expanded });
            dom.rebuild_in_place();
            let body = dioxus_ssr::render(&dom);
            assert!(body.contains("Speech detection") && body.contains("Speech engine"));
            assert_eq!(body.matches(r#"type="radio""#).count(), if expanded { ENGINES.len() } else { 0 });
            crate::pages::settings::tests::sample(name, &body);
        }
    }

    #[test]
    fn channel_selection_only_offers_real_inputs() {
        let inputs = Inputs {
            default: Some(1),
            devices: vec![("Stereo".into(), 2)],
            problems: vec![],
        };
        assert_eq!(inputs.channels(None), Some(1));
        assert_eq!(inputs.channels(Some("Stereo")), Some(2));
        assert_eq!(inputs.channels(Some("Disconnected")), None);
    }
}

#[derive(Clone, Default)]
struct Inputs {
    default: Option<usize>,
    devices: Vec<(String, usize)>,
    problems: Vec<String>,
}

impl Inputs {
    fn discover() -> Self {
        let host = cpal::default_host();
        let mut list = Self::default();
        list.default = host.default_input_device()
            .and_then(|device| device.default_input_config().ok())
            .map(|config| usize::from(config.channels()));
        match host.input_devices() {
            Err(e) => list.problems.push(format!("Cannot list microphones: {e}")),
            Ok(devices) => {
                for device in devices {
                    match (device.name(), device.default_input_config()) {
                        (Ok(name), Ok(config)) => {
                            if list.devices.iter().any(|(n, _)| n == &name) {
                                list.problems.push(format!("Multiple inputs share the name {name}. Choose the system default to use your Mac’s selection."));
                            } else {
                                list.devices.push((name, usize::from(config.channels())));
                            }
                        }
                        (Err(e), _) => list.problems.push(format!("Cannot read an input name: {e}")),
                        (Ok(name), Err(e)) => list.problems.push(format!("Cannot use {name}: {e}")),
                    }
                }
            }
        }
        list
    }

    fn channels(&self, name: Option<&str>) -> Option<usize> {
        match name {
            None => self.default,
            Some(name) => self.devices.iter().find(|(n, _)| n == name).map(|(_, count)| *count),
        }
    }
}

fn parse_rules(text: &str) -> Result<Vec<(String, String)>, String> {
    let mut rules = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (i, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let (from, to) = line.split_once('=').unwrap_or_default();
        let (from, to) = (from.trim(), to.trim());
        if from.is_empty() || to.is_empty() {
            return Err(format!("On line {}, enter a phrase = replacement.", i + 1));
        }
        if !seen.insert(from.to_ascii_lowercase()) {
            return Err(format!("Remove the duplicate phrase on line {}.", i + 1));
        }
        rules.push((from.to_string(), to.to_string()));
    }
    Ok(rules)
}

use crate::parts::FIELD;
const ROW: &str = "flex items-center justify-between gap-3";

#[component]
fn Editor(data_dir: PathBuf, saved: Option<EventHandler<()>>) -> Element {
    let loaded = use_hook(|| DictationPreferences::load(&data_dir));
    let initial = match loaded {
        Ok(value) => value,
        Err(e) => return rsx! { p { role: "alert", "Cannot open dictation settings. {e} Fix the file and reopen this section." } },
    };
    let mut inputs = use_signal(Inputs::discover);
    let mut words = use_signal(|| initial.custom_words.join("\n"));
    let mut rules = use_signal(|| initial.replacements.iter()
        .map(|(a, b)| format!("{a} = {b}")).collect::<Vec<_>>().join("\n"));
    let original = use_signal(|| initial.clone());
    let mut draft = use_signal(|| initial);
    let mut result = use_signal(|| None::<Result<(), String>>);
    let current = draft();
    let list = inputs();
    let channels = list.channels(current.microphone.as_deref());
    let name = current.microphone.as_deref().unwrap_or_default();
    let bad_channel = current.channel.is_some_and(|n| n >= channels.unwrap_or_default());
    let mut saving = use_signal(|| false);
    let apply = move |_| {
        if saving() { return; }
        saving.set(true);
        result.set(None);
        let snapshot = (draft(), words(), rules());
        let mut prefs = snapshot.0.clone();
        prefs.custom_words = words.read().lines().map(str::trim)
            .filter(|line| !line.is_empty()).map(String::from).collect();
        prefs.post_model = prefs.post_model.trim().to_owned();
        let parsed = parse_rules(&rules.read());
        let dir = data_dir.clone();
        spawn(async move {
            let save = match parsed {
                Ok(rules) => {
                    prefs.replacements = rules;
                    save_model(dir, prefs, original).await
                }
                Err(e) => Err(e),
            };
            if save.is_ok() {
                if let Some(callback) = saved { callback.call(()); }
            }
            saving.set(false);
            if let Err(error) = &save { crate::app::action_failed(error.clone()); }
            if snapshot == (draft(), words(), rules()) { result.set(Some(save)); }
        });
    };
    rsx! {
        div {
            class: "flex min-w-0 flex-col gap-4",
            oninput: move |_| result.set(None),
            onchange: move |_| result.set(None),
            EngineSettings { value: draft }
            div { class: "flex min-w-0 flex-col gap-2",
                div { class: ROW,
                    label { r#for: "voice-input", class: "font-medium", "Microphone" }
                    Button { variant: ButtonVariant::Outline, onclick: move |_| inputs.set(Inputs::discover()), "Refresh inputs" }
                }
                select { id: "voice-input", class: FIELD, value: name,
                    onchange: move |evt| {
                        let selected = evt.value();
                        let mut prefs = draft.write();
                        prefs.microphone = (!selected.is_empty()).then_some(selected);
                        prefs.channel = None;
                    },
                    option { value: "", selected: name.is_empty(), "System default" }
                    if channels.is_none() && !name.is_empty() {
                        option { value: name, selected: true, "{name} (unavailable)" }
                    }
                    for (device, _) in &list.devices {
                        option { key: "{device}", value: "{device}", selected: device == name, "{device}" }
                    }
                }
                for problem in &list.problems {
                    p { role: "status", "{problem}" }
                }
                if channels.is_none() {
                    p { role: "status", "Input unavailable. Connect a microphone and refresh, or choose another input." }
                }
                if channels.unwrap_or_default() > 1 || current.channel.is_some() {
                    label { "Input channel"
                        select { class: FIELD,
                            onchange: move |evt| draft.write().channel = evt.value().parse().ok(),
                            option { value: "", selected: current.channel.is_none(), "Mix all channels" }
                            if bad_channel {
                                option { selected: true, disabled: true, "Saved channel unavailable" }
                            }
                            for channel in 0..channels.unwrap_or_default() {
                                option { value: "{channel}", selected: current.channel == Some(channel), "Channel {channel + 1}" }
                            }
                        }
                    }
                }
                label { "Hold time in Auto mode · {current.hold_ms} ms"
                    input { class: "block h-8 w-full", r#type: "range", min: "100", max: "2000", step: "1",
                        value: "{current.hold_ms}",
                        oninput: move |evt| {
                            if let Ok(ms) = evt.value().parse() {
                                draft.write().hold_ms = ms;
                            }
                        }
                    }
                }
            }
            div { class: "flex flex-col gap-3",
                label { "Recording overlay"
                    select { class: FIELD,
                        onchange: move |evt| draft.write().overlay = match evt.value().as_str() {
                            "top" => Overlay::Top,
                            "hidden" => Overlay::Hidden,
                            _ => Overlay::Bottom,
                        },
                        option { value: "bottom", selected: current.overlay == Overlay::Bottom, "Bottom" }
                        option { value: "top", selected: current.overlay == Overlay::Top, "Top" }
                        option { value: "hidden", selected: current.overlay == Overlay::Hidden, "Hidden" }
                    }
                }
                if current.overlay != Overlay::Hidden {
                    div { class: ROW,
                        label { r#for: "voice-live", "Preview recent speech while recording" }
                        Switch { id: "voice-live", aria_label: "Preview recent speech while recording", checked: current.live, onclick: move |_| {
                            draft.write().live ^= true;
                            result.set(None);
                        } }
                    }
                }
                div { class: ROW,
                    label { r#for: "voice-sounds", "Recording sounds" }
                    Switch { id: "voice-sounds", aria_label: "Recording sounds", checked: current.sounds, onclick: move |_| {
                        draft.write().sounds ^= true;
                        result.set(None);
                    } }
                }
                super::routing::RoutingSettings { value: draft, changed: move |_| result.set(None) }
                label { "After dictation"
                    select { class: FIELD, onchange: move |evt| draft.write().copy_only = evt.value() == "copy",
                        option { value: "paste", selected: !current.copy_only, "Paste in the focused field" }
                        option { value: "copy", selected: current.copy_only, "Copy to clipboard only" }
                    }
                }
                if current.engine == Engine::Whisper {
                div { class: ROW,
                    label { r#for: "voice-translate", "Translate into English with supported models" }
                    Switch { id: "voice-translate", aria_label: "Translate into English with supported models", checked: current.translate, onclick: move |_| {
                        draft.write().translate ^= true;
                        result.set(None);
                    } }
                }
                }
                div { class: ROW,
                    label { r#for: "voice-fillers", "Remove English fillers like “um” and “uh”" }
                    Switch { id: "voice-fillers", aria_label: "Remove English fillers like “um” and “uh”", checked: current.remove_fillers, onclick: move |_| {
                        draft.write().remove_fillers ^= true;
                        result.set(None);
                    } }
                }
                div { class: ROW,
                    label { r#for: "voice-space", "Add a space at the end" }
                    Switch { id: "voice-space", aria_label: "Add a space at the end", checked: current.trailing_space, onclick: move |_| {
                        draft.write().trailing_space ^= true;
                        result.set(None);
                    } }
                }
            }
            details {
                summary { class: "cursor-pointer font-medium", "Vocabulary and rewriting" }
                div { class: "mt-3 flex flex-col gap-3",
                    p { "Misa stores these preferences in plain text on this Mac. Keep sensitive information out." }
                    label { "Custom spellings, one per line"
                        textarea { class: FIELD, rows: 3, value: words(), oninput: move |evt| words.set(evt.value()) }
                    }
                    label { "Replacements, one per line (get hub = GitHub)"
                        textarea { class: FIELD, rows: 3, value: rules(), oninput: move |evt| rules.set(evt.value()) }
                    }
                    super::providers::ProviderSettings { value: draft, changed: move |_| result.set(None) }
                    if !current.post_model.trim().is_empty() {
                        label { "Rewriting instructions"
                            textarea { class: FIELD, rows: 3, value: current.post_prompt, oninput: move |evt| draft.write().post_prompt = evt.value() }
                        }
                    }
                }
            }
            div { class: "flex flex-wrap items-center gap-3",
                Button { onclick: apply, disabled: bad_channel || saving(), "Save dictation settings" }
                if bad_channel {
                    p { role: "alert", "Choose an available input channel before saving." }
                } else if let Some(saved) = result() {
                    match saved {
                        Ok(()) => rsx! { p { role: "status", "Saved for the next dictation." } },
                        Err(e) => rsx! { p { role: "alert", "Could not save. {e}" } },
                    }
                }
            }
        }
    }
}

pub(super) const ENGINES: &[(Engine, &str)] = &[
    (Engine::Whisper, "Whisper"),
    (Engine::Parakeet, "Parakeet Unified · English"),
    (Engine::ParakeetV2, "Parakeet TDT v2 · English"),
    (Engine::ParakeetV3, "Parakeet TDT v3 · 25 languages"),
    (Engine::Nemotron, "Nemotron Streaming"),
    (Engine::Canary, "Canary Flash"),
    (Engine::Cohere, "Cohere Transcribe 2 Nano"),
    (Engine::Speech, "Apple Speech · Continuous"),
    (Engine::Dictation, "Apple Dictation · Continuous"),
];

async fn save_model(dir: PathBuf, prefs: DictationPreferences, mut original: Signal<DictationPreferences>) -> Result<(), String> {
    let baseline = original();
    if let Some(kind) = prefs.engine.helper_arg().filter(|_| prefs.engine.uses_model_runner()) {
        if !super::local_models::model_action(kind, &prefs.locale, false).await? {
            return Err("Download the selected model before saving.".into());
        }
    }
    prefs.save_checked(&dir, Some(&baseline))?;
    original.set(prefs);
    Ok(())
}

#[component]
pub fn ModelPicker(data_dir: PathBuf, expanded: bool) -> Element {
    let loaded = use_hook(|| DictationPreferences::load(&data_dir));
    let initial = match loaded {
        Ok(prefs) => prefs,
        Err(error) => return rsx! { p { role: "alert", "{error}" } },
    };
    let original = use_signal(|| initial.clone());
    let draft = use_signal(|| initial);
    let mut result = use_signal(|| None::<Result<(), String>>);
    let mut busy = use_signal(|| false);
    rsx! {
        div { class: "flex min-w-0 flex-col gap-3 text-sm",
            oninput: move |_| result.set(None),
            onchange: move |_| result.set(None),
            EngineSettings { value: draft, expanded }
            div { class: "flex flex-wrap items-center gap-3",
                Button { disabled: busy() || draft() == original(), onclick: move |_| {
                    if busy() { return; }
                    let dir = data_dir.clone();
                    let prefs = draft();
                    result.set(None);
                    busy.set(true);
                    spawn(async move {
                        let outcome = save_model(dir, prefs.clone(), original).await;
                        if let Err(e) = &outcome { crate::app::action_failed(e.clone()); }
                        if prefs == draft() { result.set(Some(outcome)); }
                        busy.set(false);
                    });
                }, if busy() { "Checking model…" } else { "Save dictation model" } }
                match result() {
                    Some(Ok(())) => rsx! { p { role: "status", "Saved for the next dictation." } },
                    Some(Err(e)) => rsx! { p { role: "alert", "{e}" } },
                    None => rsx! {},
                }
            }
        }
    }
}

#[component]
fn EngineSettings(mut value: Signal<DictationPreferences>, #[props(default)] expanded: bool) -> Element {
    let engine = value.read().engine;
    let locale = value.read().locale.clone();
    let mut choose = move |selected: Engine| {
        let mut prefs = value.write();
        prefs.engine = selected;
        if selected != Engine::Whisper { prefs.translate = false; }
    };
    rsx! {
        div { class: "flex min-w-0 flex-col gap-2",
            if expanded {
                fieldset { class: "grid min-w-0 grid-cols-1 gap-1 sm:grid-cols-2",
                    legend { class: "mb-2 font-medium", "Speech engine" }
                    for &(item, name) in ENGINES {
                        label { class: "flex min-w-0 cursor-pointer items-center gap-2 rounded-md p-2 hover:bg-accent",
                            input { r#type: "radio", name: "dictation-engine", checked: engine == item,
                                onchange: move |_| choose(item) }
                            span { class: "min-w-0 wrap-break-word", "{name}" }
                        }
                    }
                }
            } else {
                label { "Speech engine"
                    select { class: FIELD, onchange: move |evt| {
                        if let Some((item, _)) = ENGINES.iter().find(|(e, _)| e.helper_arg().unwrap_or("whisper") == evt.value()) {
                            choose(*item);
                        }
                    },
                        for &(item, name) in ENGINES {
                            option { value: item.helper_arg().unwrap_or("whisper"), selected: item == engine, "{name}" }
                        }
                    }
                }
            }
            if let Some(kind) = engine.helper_arg() {
                if !engine.uses_model_runner() {
                    p { class: "text-muted-foreground", "On-device streaming on macOS 26 or later. English translation requires Whisper." }
                }
                label { "Spoken language"
                    input { class: FIELD, value: "{locale}", placeholder: "en-US", maxlength: 48,
                        oninput: move |evt| value.write().locale = evt.value().trim().to_owned() }
                }
                p { class: "text-muted-foreground", "Use a language code such as en-US, en-GB or hi-IN. Availability varies by engine." }
                if engine.uses_model_runner() {
                    for tag in [kind] {
                        super::local_models::LocalModels { key: "{tag}", kind: tag, locale: locale.clone() }
                    }
                } else {
                    for tag in [locale.clone()] { LanguagePack { key: "{kind}-{tag}", kind, locale: tag.clone() } }
                }
            }
            label { "Speech detection"
                select { class: FIELD, onchange: move |event| value.write().speech_detection = match event.value().as_str() {
                    "on" => Some(true), "off" => Some(false), _ => None,
                },
                    option { value: "auto", selected: value.read().speech_detection.is_none(), "Automatic" }
                    option { value: "on", selected: value.read().speech_detection == Some(true), "Check every recording" }
                    option { value: "off", selected: value.read().speech_detection == Some(false), "Off · Let the model decide" }
                }
            }
            p { class: "text-muted-foreground", "Automatic checks quiet speech in Whisper. Other engines use their own detection. Dictation finishes automatically at 30 minutes."
            }
        }
    }
}

#[component]
fn LanguagePack(kind: &'static str, locale: String) -> Element {
    let mut busy = use_signal(|| false);
    let mut status = use_signal(|| None::<Result<bool, String>>);
    let mut check = move |install: bool| {
        let tag = locale.clone();
        busy.set(true);
        status.set(None);
        spawn(async move {
            let result = language_pack(kind, &tag, install).await;
            status.set(Some(result));
            busy.set(false);
        });
    };
    let mut inspect = check.clone();
    rsx! {
        div { class: "flex flex-wrap items-center gap-2",
            Button { variant: ButtonVariant::Outline, disabled: busy(), onclick: move |_| inspect(false), "Check language" }
            Button { variant: ButtonVariant::Outline, disabled: busy(), onclick: move |_| check(true), "Download language" }
            if busy() { p { role: "status", "Preparing language…" } }
            if let Some(result) = status() {
                match result {
                    Ok(true) => rsx! { p { role: "status", "Language ready." } },
                    Ok(false) => rsx! { p { role: "status", "Download this language before dictating." } },
                    Err(error) => rsx! { p { role: "alert", "{error}" } },
                }
            }
        }
    }
}

async fn language_pack(kind: &str, locale: &str, install: bool) -> Result<bool, String> {
    let program = crate::cli::misa_program().map_err(|e| e.to_string())?.with_file_name("misa-speech");
    let mut cmd = tokio::process::Command::new(program);
    cmd.kill_on_drop(true).args([kind, locale, if install { "install" } else { "status" }]);
    let output = tokio::time::timeout(std::time::Duration::from_secs(if install { 600 } else { 15 }), cmd.output())
        .await.map_err(|_| "Language check timed out. Check the connection.")?
        .map_err(|e| format!("Cannot start Apple speech. Open the installed Misa app. {e}"))?;
    if !output.status.success() {
        return Err(format!("Apple speech unavailable. {}", String::from_utf8_lossy(&output.stderr).trim()));
    }
    serde_json::from_slice::<serde_json::Value>(&output.stdout).ok()
        .and_then(|v| v["ready"].as_bool()).ok_or_else(|| "Missing language status.".into())
}
