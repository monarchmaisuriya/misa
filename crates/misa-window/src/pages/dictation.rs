//! Native dictation controls. Device discovery starts only when the editor opens.
use crate::ui::button::{Button, ButtonVariant};
use crate::ui::switch::Switch;
use cpal::traits::{DeviceTrait, HostTrait};
use dioxus::prelude::*;
use misa_config::dictation::{DictationPreferences, Overlay};
use std::path::PathBuf;

#[component]
pub fn DictationSettings(data_dir: PathBuf) -> Element {
    let mut open = use_signal(|| false);
    rsx! {
        div { class: "flex min-w-0 flex-col gap-3 text-sm",
            button {
                class: "flex h-8 items-center gap-2 self-start font-medium hover:underline",
                r#type: "button",
                aria_expanded: open(),
                onclick: move |_| open.toggle(),
                if open() { "Hide dictation settings" } else { "Microphone, feedback and text settings" }
            }
            if open() {
                Editor { data_dir }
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
        let mut dom = VirtualDom::new_with_props(Editor, EditorProps { data_dir: dir.path().to_owned() });
        dom.rebuild_in_place();
        let html = dioxus_ssr::render(&dom);
        assert!(html.contains("Disconnected synthetic input (unavailable)"));
        assert!(html.contains("Choose an available input channel before saving."));
        assert!(!html.contains("Toggle switch"));
        assert!(html.contains(r#"aria-label="Recording sounds""#));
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

const FIELD: &str = "mt-1 block w-full min-w-0 rounded-md border border-input bg-background p-2 text-sm focus-visible:ring-2";
const ROW: &str = "flex items-center justify-between gap-3";

#[component]
fn Editor(data_dir: PathBuf) -> Element {
    let loaded = use_hook(|| DictationPreferences::load(&data_dir));
    let initial = match loaded {
        Ok(value) => value,
        Err(e) => return rsx! { p { role: "alert", "Cannot open dictation settings. {e} Fix the file and reopen this section." } },
    };
    let mut inputs = use_signal(Inputs::discover);
    let mut words = use_signal(|| initial.custom_words.join("\n"));
    let mut rules = use_signal(|| initial.replacements.iter()
        .map(|(a, b)| format!("{a} = {b}")).collect::<Vec<_>>().join("\n"));
    let mut draft = use_signal(|| initial);
    let mut result = use_signal(|| None::<Result<(), String>>);
    let current = draft();
    let list = inputs();
    let channels = list.channels(current.microphone.as_deref());
    let name = current.microphone.as_deref().unwrap_or_default();
    let bad_channel = current.channel.is_some_and(|n| n >= channels.unwrap_or_default());
    let apply = move |_| {
        let mut prefs = draft();
        prefs.custom_words = words.read().lines().map(str::trim)
            .filter(|line| !line.is_empty()).map(String::from).collect();
        prefs.post_model = prefs.post_model.trim().to_owned();
        let save = parse_rules(&rules.read()).and_then(|parsed| {
            prefs.replacements = parsed;
            prefs.save(&data_dir)
        });
        result.set(Some(save));
    };
    rsx! {
        div {
            class: "flex min-w-0 flex-col gap-4",
            oninput: move |_| result.set(None),
            onchange: move |_| result.set(None),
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
                label { "After dictation"
                    select { class: FIELD, onchange: move |evt| draft.write().copy_only = evt.value() == "copy",
                        option { value: "paste", selected: !current.copy_only, "Paste in the focused field" }
                        option { value: "copy", selected: current.copy_only, "Copy to clipboard only" }
                    }
                }
                div { class: ROW,
                    label { r#for: "voice-translate", "Translate into English with supported models" }
                    Switch { id: "voice-translate", aria_label: "Translate into English with supported models", checked: current.translate, onclick: move |_| {
                        draft.write().translate ^= true;
                        result.set(None);
                    } }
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
                summary { class: "cursor-pointer font-medium", "Vocabulary and local rewriting" }
                div { class: "mt-3 flex flex-col gap-3",
                    p { "Misa stores these preferences in plain text on this Mac. Keep sensitive information out." }
                    label { "Custom spellings, one per line"
                        textarea { class: FIELD, rows: 3, value: words(), oninput: move |evt| words.set(evt.value()) }
                    }
                    label { "Replacements, one per line (get hub = GitHub)"
                        textarea { class: FIELD, rows: 3, value: rules(), oninput: move |evt| rules.set(evt.value()) }
                    }
                    label { "Ollama model"
                        input { class: FIELD, value: current.post_model, oninput: move |evt| draft.write().post_model = evt.value() }
                    }
                    p { "Leave blank to skip rewriting. Enter a local model name to send each transcript to Ollama on this Mac." }
                    if !current.post_model.trim().is_empty() {
                        label { "Rewriting instructions"
                            textarea { class: FIELD, rows: 3, value: current.post_prompt, oninput: move |evt| draft.write().post_prompt = evt.value() }
                        }
                    }
                }
            }
            div { class: "flex flex-wrap items-center gap-3",
                Button { onclick: apply, disabled: bad_channel, "Save dictation settings" }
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
