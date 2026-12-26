//! Shortcut audio overrides. Keep disconnected choices visible until explicitly changed.
use crate::ui::button::{Button, ButtonVariant};
use crate::ui::switch::Switch;
#[cfg(not(test))]
use cpal::traits::{DeviceTrait, HostTrait};
use dioxus::prelude::*;
use misa_config::dictation::DictationPreferences;

// Mounting a picker in a test must never enumerate the host's devices.
#[cfg(test)]
fn devices(output: bool) -> Result<Vec<String>, String> {
    Ok(vec![if output { "Synthetic output" } else { "Synthetic input" }.into()])
}

#[cfg(not(test))]
fn devices(output: bool) -> Result<Vec<String>, String> {
    let host = cpal::default_host();
    let devices = if output { host.output_devices() } else { host.input_devices() }
        .map_err(|e| format!("Cannot list audio devices: {e}"))?;
    let mut names = devices.map(|d| d.name()).collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("Cannot read an audio device name: {e}"))?;
    names.sort();
    Ok(names)
}

#[component]
fn DevicePicker(output: bool, selected: Option<String>, onpick: EventHandler<Option<String>>) -> Element {
    let mut list = use_signal(|| devices(output));
    let (label, id, default) = if output {
        ("Recording sound output", "voice-output", "System default")
    } else {
        ("Microphone with lid closed", "voice-lid-input", "Same as above")
    };
    let current = selected.unwrap_or_default();
    let result = list();
    let names = result.as_deref().unwrap_or_default();
    let available = names.iter().filter(|n| n.as_str() == current).count() == 1;
    rsx! {
        div { class: "flex items-center justify-between gap-3",
            label { r#for: id, "{label}" }
            Button { variant: ButtonVariant::Outline, onclick: move |_| list.set(devices(output)), "Refresh" }
        }
        select { id, class: "block w-full min-w-0 rounded-md border border-input bg-background p-2 text-sm focus-visible:ring-2",
            onchange: move |evt| {
                let name = evt.value();
                onpick.call((!name.is_empty()).then_some(name));
            },
            option { value: "", selected: current.is_empty(), "{default}" }
            if !current.is_empty() && !available {
                option { value: "{current}", selected: true, disabled: true, "{current} (unavailable)" }
            }
            for name in names.iter().filter(|n| names.iter().filter(|m| m == n).count() == 1) {
                option { key: "{name}", value: "{name}", selected: *name == current, "{name}" }
            }
        }
        if let Err(error) = &result {
            p { role: "alert", "{error}" }
        }
        if names.windows(2).any(|pair| pair[0] == pair[1]) {
            p { role: "status", "Devices with duplicate names are hidden. Rename one or use the default." }
        }
    }
}

#[component]
pub fn RoutingSettings(mut value: Signal<DictationPreferences>, changed: EventHandler<()>) -> Element {
    let current = value.read();
    let routing = &current.routing;
    rsx! {
        div { class: "flex items-center justify-between gap-3",
            label { r#for: "voice-reuse", "Keep microphone open for 30 seconds" }
            Switch { id: "voice-reuse", aria_label: "Keep microphone open for 30 seconds", checked: routing.reuse_mic,
                onclick: move |_| {
                    value.write().routing.reuse_mic ^= true;
                    changed.call(());
                }
            }
        }
        p { class: "text-muted-foreground", "Starts the next dictation faster. Misa discards idle audio. The microphone indicator stays on and Bluetooth sound quality may drop." }
        div { class: "flex items-center justify-between gap-3",
            label { r#for: "voice-airpods", "AirPods mode" }
            Switch { id: "voice-airpods", aria_label: "AirPods mode", checked: routing.airpods,
                onclick: move |_| {
                    value.write().routing.airpods ^= true;
                    changed.call(());
                }
            }
        }
        if routing.airpods {
            p { class: "text-muted-foreground", "When you use a Bluetooth microphone, Misa plays silence on the paired headset during dictation. This can interrupt audio on your phone." }
        }
        if current.sounds {
            DevicePicker {
                output: true,
                selected: routing.output.clone(),
                onpick: move |name| value.write().routing.output = name,
            }
            label { "Recording sound volume · {routing.volume}%"
                input { class: "block h-8 w-full", r#type: "range", min: "0", max: "100", step: "1",
                    value: "{routing.volume}",
                    oninput: move |evt| {
                        if let Ok(volume) = evt.value().parse() { value.write().routing.volume = volume; }
                    }
                }
            }
        }
        div { class: "flex items-center justify-between gap-3",
            label { r#for: "voice-mute", "Mute default output while recording" }
            Switch { id: "voice-mute", aria_label: "Mute default output while recording", checked: routing.mute,
                onclick: move |_| {
                    value.write().routing.mute ^= true;
                    changed.call(());
                }
            }
        }
        DevicePicker {
            output: false,
            selected: routing.closed_lid_input.clone(),
            onpick: move |name| value.write().routing.closed_lid_input = name,
        }
        if routing.closed_lid_input.is_some() {
            p { class: "text-muted-foreground", "With the lid closed, Misa mixes all channels on this microphone." }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editor() -> Element {
        let value = use_signal(|| {
            let mut prefs = DictationPreferences::default();
            prefs.sounds = true;
            prefs.routing.output = Some("Disconnected synthetic output".into());
            prefs.routing.volume = 43;
            prefs
        });
        rsx! {
            div { class: "flex min-w-0 flex-1 flex-col gap-3",
                RoutingSettings { value, changed: move |_| {} }
            }
        }
    }

    #[test]
    fn disconnected_output_remains_visible_and_volume_is_labelled() {
        let mut dom = VirtualDom::new(editor);
        dom.rebuild_in_place();
        let html = dioxus_ssr::render(&dom);
        assert!(html.contains("Synthetic input") && html.contains("Synthetic output"));
        assert!(html.contains("Disconnected synthetic output (unavailable)"));
        crate::pages::settings::tests::sample("routing-disconnected", &html);
        assert!(html.contains("Recording sound volume · 43%"));
        assert!(html.contains(r#"aria-label="Mute default output while recording""#));
        assert!(html.contains("Microphone with lid closed"));
        assert!(html.contains(r#"aria-label="Keep microphone open for 30 seconds""#));
        assert!(html.contains(r#"aria-label="AirPods mode""#));
        assert!(html.contains("Misa discards idle audio"));
    }
}
