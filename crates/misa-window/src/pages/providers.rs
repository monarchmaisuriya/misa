use crate::ui::button::{Button, ButtonVariant};
use dioxus::prelude::*;
use misa_config::{dictation::DictationPreferences, providers::Service};

const FIELD: &str = "mt-1 block w-full min-w-0 rounded-md border border-input bg-background p-2 text-sm focus-visible:ring-2";

#[component]
pub fn ProviderSettings(mut value: Signal<DictationPreferences>, changed: EventHandler<()>) -> Element {
    let current = value.read().provider;
    let service = current.service;
    let name = service.label();
    rsx! {
        label { "Rewrite with"
            select { class: FIELD, onchange: move |evt| {
                if let Some(next) = Service::ALL.into_iter().find(|s| s.label() == evt.value()) {
                    if next != service {
                        value.write().select_provider(next);
                        changed.call(());
                    }
                }
            },
                for option in Service::ALL {
                    option { value: option.label(), selected: service == option, "{option.label()}" }
                }
            }
        }
        if service == Service::Apple {
            p { class: "text-muted-foreground", "Uses the on-device model on macOS 26 or later. Turn on Apple Intelligence in System Settings." }
        } else {
        label { "Model name"
            input { class: FIELD, value: value.read().post_model.clone(), oninput: move |evt| value.write().post_model = evt.value() }
        }
        p { class: "text-muted-foreground", "Leave the model blank to skip rewriting." }
        }
        if !matches!(service, Service::Ollama | Service::Apple) {
            div { key: "{name}", class: "flex flex-col gap-3",
                label { class: "flex items-start gap-2",
                    input { r#type: "checkbox", class: "mt-0.5 size-4 shrink-0", checked: current.consent == Some(service),
                        onchange: move |evt| {
                            let mut draft = value.write();
                            if evt.checked() {
                                draft.provider.consent = Some(service);
                            } else {
                                draft.select_provider(Service::Ollama);
                            }
                            drop(draft);
                            changed.call(());
                        }
                    }
                    "Allow Misa to send each dictated transcript and rewriting instructions to {name}. Audio stays on this Mac. Provider fees may apply."
                }
                if current.consent.is_some() {
                    p { class: "text-muted-foreground", "To stop sharing, uncheck and save. This also turns off rewriting." }
                }
                KeyEditor { service }
            }
        }
    }
}

#[cfg(target_os = "macos")]
#[component]
fn KeyEditor(service: Service) -> Element {
    let mut key = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut confirm = use_signal(|| false);
    let mut status = use_signal(|| None::<Result<&'static str, String>>);
    let name = service.label();
    let mut update = move |forget: bool| {
        busy.set(true);
        confirm.set(false);
        status.set(None);
        let entered = std::mem::take(&mut *key.write());
        spawn(async move {
            let saved = tokio::task::spawn_blocking(move || {
                use misa_secrets::dictation_keys;
                if forget {
                    dictation_keys::forget(name).map(|_| "Key removed from Keychain.")
                } else {
                    dictation_keys::save(name, entered.trim()).map(|_| "Key saved in Keychain.")
                }
            }).await.unwrap_or_else(|_| Err("Could not access Keychain.".into()));
            status.set(Some(saved));
            busy.set(false);
        });
    };
    rsx! {
        label { "{name} API key"
            input { class: FIELD, r#type: "password", autocomplete: "off", value: key(), disabled: busy(),
                oninput: move |evt| {
                    key.set(evt.value());
                    status.set(None);
                    confirm.set(false);
                }
            }
        }
        div { class: "flex flex-wrap gap-2",
            Button { variant: ButtonVariant::Outline, disabled: busy() || key.read().trim().is_empty(),
                onclick: move |_| update(false), "Save key in Keychain" }
            if confirm() {
                Button { variant: ButtonVariant::Destructive, onclick: move |_| update(true), "Remove {name} key" }
                Button { variant: ButtonVariant::Ghost, onclick: move |_| confirm.set(false), "Cancel" }
            } else {
                Button { variant: ButtonVariant::Ghost, disabled: busy(), onclick: move |_| confirm.set(true), "Remove key…" }
            }
        }
        if busy() {
            p { role: "status", "Updating Keychain…" }
        }
        match status() {
            Some(Ok(message)) => rsx! { p { role: "status", "{message}" } },
            Some(Err(error)) => rsx! { p { role: "alert", "{error}" } },
            None => rsx! {},
        }
    }
}

#[cfg(not(target_os = "macos"))]
#[component]
fn KeyEditor(service: Service) -> Element {
    rsx! { p { "External dictation rewriting requires macOS." } }
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn external_selection_explains_consent_without_rendering_a_saved_secret() {
    fn sample() -> Element {
        let draft = use_signal(|| DictationPreferences {
            provider: misa_config::providers::Provider { service: Service::Groq, consent: None },
            ..Default::default()
        });
        rsx! { ProviderSettings { value: draft, changed: |_| {} } }
    }
    let mut dom = VirtualDom::new(sample);
    dom.rebuild_in_place();
    let page = dioxus_ssr::render(&dom);
    assert!(page.contains("rewriting instructions to Groq"));
    assert!(page.contains("Save key in Keychain"));
    assert!(page.contains(r#"type="password""#));
    assert!(!page.contains(r#"checked="true""#));
}
