use crate::ui::button::{Button, ButtonVariant};
use dioxus::prelude::*;
use misa_config::{dictation::DictationPreferences, providers::Service};

use crate::parts::FIELD;

#[component]
pub fn ProviderSettings(mut value: Signal<DictationPreferences>, changed: EventHandler<()>) -> Element {
    let current = value.read().provider;
    let service = current.service;
    let name = service.label();
    let external = !matches!(service, Service::Ollama | Service::Apple);
    let base = value.read().rewrite.base.clone();
    let discovery = value.read().endpoint(true);
    let account = value.read().key_account();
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
        if service == Service::Custom {
            label { "Server API base"
                input { class: FIELD, r#type: "url", placeholder: "https://example.org/v1", value: "{base}",
                    oninput: move |evt| {
                        let mut draft = value.write();
                        draft.select_provider(Service::Custom);
                        draft.rewrite.base = evt.value().trim().to_owned();
                        drop(draft);
                        changed.call(());
                    }
                }
            }
            p { class: "text-muted-foreground", "Use an OpenAI-compatible base URL. HTTP works only on 127.0.0.1 or [::1] without a key." }
            if let Err(issue) = misa_config::providers::custom_base(&base) {
                p { role: "alert", "{issue}" }
            } else if base.starts_with("https://") {
                label { class: "flex items-start gap-2",
                    input { r#type: "checkbox", class: "mt-0.5 size-4 shrink-0", checked: value.read().rewrite.use_key,
                        onchange: move |evt| {
                            value.write().rewrite.use_key = evt.checked();
                            changed.call(());
                        }
                    }
                    "Use an API key for this address"
                }
            }
        }
        if external {
            label { class: "flex items-start gap-2",
                input { r#type: "checkbox", class: "mt-0.5 size-4 shrink-0", checked: current.consent == Some(service),
                    disabled: service == Service::Custom && misa_config::providers::custom_base(&base).is_err(),
                    onchange: move |evt| {
                        let mut draft = value.write();
                        if evt.checked() {
                            if let Err(e) = draft.allow_provider() { crate::app::action_failed(e); }
                        } else {
                            draft.select_provider(Service::Ollama);
                            draft.rewrite.shortcut.clear();
                        }
                        drop(draft);
                        changed.call(());
                    }
                }
                "Allow Misa to send transcripts selected for editing and rewriting instructions to {name}"
                if service == Service::Custom { span { class: "break-all", "{base}" } }
            }
            p { class: "text-muted-foreground", "Only text leaves this Mac. Provider fees may apply. Uncheck and save to stop sharing and turn off rewriting." }
            if value.read().rewrite.shortcut.is_empty() {
                p { class: "text-muted-foreground", "With a model and no separate shortcut, Misa sends every dictation to {name}." }
            }
            if let Ok(Some(id)) = account {
                for account_name in [id] {
                    KeyEditor { key: "{account_name}", account: account_name.clone(), name, draft: value }
                }
            }
        }
        if service == Service::Apple {
            p { class: "text-muted-foreground", "Uses the on-device model on macOS 26 or later. Turn on Apple Intelligence in System Settings." }
        } else {
            for address in [discovery.unwrap_or_default()] {
                ModelList { key: "{address}-{value.read().rewrite.use_key}", value, changed }
            }
            p { class: "text-muted-foreground", "Leave the model and rewrite shortcut blank to skip rewriting." }
        }
        label { "Separate rewrite shortcut"
            input { class: FIELD, placeholder: "Option+Shift+Space", value: value.read().rewrite.shortcut.clone(),
                oninput: move |evt| {
                    value.write().set_rewrite_shortcut(&evt.value());
                    changed.call(());
                }
            }
        }
        p { class: "text-muted-foreground",
            "Leave blank to edit every dictation with the selected model. Enter a different shortcut to edit only when you press it. The main dictation shortcut must be on."
        }
        if !value.read().post_model.trim().is_empty() {
            SavedPrompts { value, changed }
        }
    }
}

fn remove_prompt(draft: &mut DictationPreferences, label: &str) {
    draft.rewrite.prompts.remove(label);
}

#[component]
fn SavedPrompts(mut value: Signal<DictationPreferences>, changed: EventHandler<()>) -> Element {
    let mut name = use_signal(String::new);
    let mut message = use_signal(|| None::<Result<(), String>>);
    let prompts = value.read().rewrite.prompts.clone();
    rsx! {
        label { "Save current instructions as"
            input { class: FIELD, value: name(), placeholder: "Prompt name", maxlength: 100,
                oninput: move |evt| { name.set(evt.value()); message.set(None); } }
        }
        div { class: "flex flex-wrap gap-2",
            Button { variant: ButtonVariant::Outline, disabled: name.read().trim().is_empty(), onclick: move |_| {
                let result = value.write().save_prompt(&name.read());
                if result.is_ok() { name.set(String::new()); changed.call(()); }
                message.set(Some(result));
            }, "Add prompt" }
            if let Some(result) = message() {
                match result {
                    Ok(()) => rsx! { p { role: "status", "Added. Save dictation settings to keep it." } },
                    Err(e) => rsx! { p { role: "alert", "{e}" } },
                }
            }
        }
        for (label, text) in prompts {
            div { key: "{label}", class: "flex flex-wrap items-center gap-2",
                span { class: "min-w-0 flex-1 break-words", "{label}" }
                Button { variant: ButtonVariant::Outline, onclick: move |_| {
                    value.write().post_prompt = text.clone();
                    changed.call(());
                }, "Use prompt" }
                Button { variant: ButtonVariant::Ghost, aria_label: "Remove prompt {label} from draft", onclick: move |_| {
                    remove_prompt(&mut value.write(), &label);
                    message.set(None);
                    changed.call(());
                }, "Remove" }
            }
        }
    }
}

#[component]
fn ModelList(mut value: Signal<DictationPreferences>, changed: EventHandler<()>) -> Element {
    let mut busy = use_signal(|| false);
    let mut result = use_signal(|| None::<Result<Vec<String>, String>>);
    let available = value.read().endpoint(true).is_ok();
    let refresh = use_callback(move |manual: bool| {
        if busy() || (!manual && result.read().is_some()) { return; }
        let prefs = value();
        if prefs.endpoint(true).is_err() { return; }
        busy.set(true);
        result.set(None);
        spawn(async move {
            let response = discover(&prefs).await;
            result.set(Some(response));
            busy.set(false);
        });
    });
    rsx! {
        label { "Model name"
            input { class: FIELD, value: value.read().post_model.clone(),
                onfocusin: move |_| refresh.call(false),
                oninput: move |evt| {
                    value.write().post_model = evt.value();
                    changed.call(());
                }
            }
        }
        div { class: "flex flex-col items-start gap-2",
            if available {
                Button { variant: ButtonVariant::Outline, disabled: busy(), onclick: move |_| refresh.call(true),
                    if busy() { "Looking for models…" } else { "Find models" }
                }
            }
            if let Some(response) = result() {
                match response {
                    Ok(models) => rsx! {
                        label { class: "w-full min-w-0", "Available models"
                            select { class: FIELD, onchange: move |evt| {
                                if !evt.value().is_empty() {
                                    value.write().post_model = evt.value();
                                    changed.call(());
                                }
                            },
                                option { value: "", "Choose a model" }
                                for model in models {
                                    option { value: "{model}", selected: value.read().post_model == model, "{model}" }
                                }
                            }
                        }
                    },
                    Err(e) => rsx! { p { role: "alert", "{e}" } },
                }
            }
        }
    }
}

#[cfg(target_os = "macos")]
async fn discover(prefs: &DictationPreferences) -> Result<Vec<String>, String> {
    let endpoint = prefs.endpoint(true)?;
    let client = reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(15)).build().map_err(|_| "Cannot start model discovery.")?;
    let mut request = client.get(endpoint);
    if let Some(account) = prefs.key_account()? {
        let key = tokio::task::spawn_blocking(move || misa_secrets::dictation_keys::load(&account))
            .await.map_err(|_| "Cannot access Keychain.")??;
        request = if prefs.provider.service == Service::Anthropic {
            let mut secret = reqwest::header::HeaderValue::from_str(&key).map_err(|_| "Check the saved key.")?;
            secret.set_sensitive(true);
            request.header("x-api-key", secret).header("anthropic-version", "2023-06-01")
        } else {
            request.bearer_auth(key)
        };
    }
    let mut response = request.send().await.map_err(|_| "Could not reach the model list. Enter a model name instead.")?;
    if !response.status().is_success() {
        return Err(format!("Model list returned HTTP {}. Check access or enter a model name.", response.status().as_u16()));
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| "Incomplete model list.")? {
        if body.len() + chunk.len() > 4 * 1024 * 1024 { return Err("Model list too large. Enter a model name.".into()); }
        body.extend_from_slice(&chunk);
    }
    model_ids(&body, prefs.provider.service)
}

#[cfg(not(target_os = "macos"))]
async fn discover(_: &DictationPreferences) -> Result<Vec<String>, String> {
    Err("Model discovery requires macOS.".into())
}

fn model_ids(body: &[u8], service: Service) -> Result<Vec<String>, String> {
    let reply: serde_json::Value = serde_json::from_slice(body).map_err(|_| "The server did not return a model list.")?;
    let (list, field) = if service == Service::Ollama { ("models", "name") } else { ("data", "id") };
    let mut names = reply[list].as_array().into_iter().flatten().filter_map(|row| row[field].as_str())
        .filter(|s| !s.is_empty() && s.len() <= 256 && !s.contains(char::is_whitespace) && !s.contains(char::is_control))
        .map(str::to_owned).collect::<Vec<_>>();
    names.sort();
    names.dedup();
    if names.is_empty() { return Err("No models found. Enter a model name instead.".into()); }
    Ok(names)
}

#[cfg(target_os = "macos")]
#[derive(Clone, PartialEq)]
struct KeyReview {
    account: String,
    provider: &'static str,
    forget: bool,
    revision: u64,
    navigation: u64,
}

#[cfg(target_os = "macos")]
#[derive(Default)]
struct KeyChanges {
    revision: u64,
    pending: Option<KeyReview>,
}

#[cfg(target_os = "macos")]
impl KeyChanges {
    fn invalidate(&mut self) {
        self.revision += 1;
        self.pending = None;
    }

    fn request(&mut self, account: &str, provider: &'static str, forget: bool, navigation: u64) {
        self.invalidate();
        self.pending = Some(KeyReview { account: account.into(), provider, forget, revision: self.revision, navigation });
    }

    fn accept(&mut self, revision: u64, draft: &DictationPreferences, navigation: u64, eligible: bool) -> Option<KeyReview> {
        if self.revision != revision {
            return None;
        }
        let review = self.pending.take()?;
        (eligible && review.navigation == navigation && review.provider == draft.provider.service.label()
            && draft.key_account().ok().flatten().as_deref() == Some(review.account.as_str())).then_some(review)
    }
}

#[cfg(target_os = "macos")]
#[component]
fn KeyEditor(account: String, name: &'static str, draft: Signal<DictationPreferences>) -> Element {
    let mut key = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut changes = use_signal(KeyChanges::default);
    let shell = try_consume_context::<crate::app::Shell>();
    let navigation = shell.map_or(0, |shell| (shell.nav)().generation);
    use_effect(move || {
        if let Some(shell) = shell {
            let _ = (shell.nav)().generation;
            let _ = (shell.get_started)();
            changes.write().invalidate();
        }
    });
    let mut request = move |forget| {
        if !*busy.peek() && (forget || !key.peek().trim().is_empty()) {
            changes.write().request(&account, name, forget, navigation);
        }
    };
    let pending = changes.read().pending.clone();
    let mut status = use_signal(|| None::<Result<&'static str, String>>);
    let mut update = move |revision: u64| {
        let current = shell.map_or(0, |shell| shell.nav.peek().generation);
        let eligible = !*busy.peek() && !shell.is_some_and(|shell| *shell.get_started.peek());
        let Some(KeyReview { account, forget, .. }) = changes.write().accept(revision, &draft.peek(), current, eligible) else { return };
        if !forget && key.peek().trim().is_empty() {
            return;
        }
        busy.set(true);
        status.set(None);
        let entered = std::mem::take(&mut *key.write());
        spawn(async move {
            let saved = tokio::task::spawn_blocking(move || {
                use misa_secrets::dictation_keys;
                if forget {
                    dictation_keys::forget(&account).map(|_| "Key removed from Keychain.")
                } else {
                    dictation_keys::save(&account, entered.trim()).map(|_| "Key saved in Keychain.")
                }
            }).await.unwrap_or_else(|_| Err("Could not access Keychain.".into()));
            status.set(Some(saved));
            busy.set(false);
        });
    };
    let mut remove = request.clone();
    rsx! {
        label { "{name} API key"
            input { class: FIELD, r#type: "password", autocomplete: "off", value: key(), disabled: busy(),
                oninput: move |evt| {
                    key.set(evt.value());
                    status.set(None);
                    changes.write().invalidate();
                }
            }
        }
        p { class: "text-muted-foreground", "Saving may replace an existing {name} key in Keychain." }
        div { class: "flex flex-wrap gap-2",
            Button { id: "save-rewrite-key", variant: ButtonVariant::Outline, disabled: busy() || key.read().trim().is_empty(),
                onclick: move |_| request(false), "Save key in Keychain" }
            Button { id: "remove-rewrite-key", variant: ButtonVariant::Ghost, disabled: busy(),
                onclick: move |_| remove(true), "Remove key…" }
        }
        for review in pending {
            crate::parts::Confirm {
                key: "{review.revision}",
                question: if review.forget { format!("Remove the {name} key from Keychain? Rewriting may stop working.") }
                    else { format!("Save the {name} key in Keychain? This may replace the existing key.") },
                yes: if review.forget { format!("Remove {name} key") } else { format!("Save {name} key") },
                return_focus: if review.forget { "remove-rewrite-key" } else { "save-rewrite-key" },
                destructive: true,
                on_yes: move |_| update(review.revision),
                on_cancel: move |_| {
                    if changes.peek().revision == review.revision {
                        changes.write().invalidate();
                    }
                },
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
fn KeyEditor(account: String, name: &'static str, draft: Signal<DictationPreferences>) -> Element {
    let _ = (account, name, draft);
    rsx! { p { "External dictation rewriting requires macOS." } }
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn key_editor_warns_about_replacement_before_any_key_access() {
    fn sample() -> Element {
        let draft = use_signal(DictationPreferences::default);
        rsx! { KeyEditor { account: "example".to_string(), name: "Groq", draft } }
    }
    let mut dom = VirtualDom::new(sample);
    dom.rebuild_in_place();
    let page = dioxus_ssr::render(&dom);
    assert!(page.contains("may replace"), "missing key replacement warning");
    assert!(!page.contains("example"), "account exposed in key editor");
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
    assert!(page.contains("Model name"));
    assert!(!page.contains("Find models"));
    assert!(page.contains(r#"type="password""#));
    assert!(!page.contains(r#"checked="true""#));
}

#[cfg(test)]
#[test]
fn model_discovery_filters_unsafe_names_and_handles_both_formats() {
    let list = br#"{"data":[{"id":"z"},{"id":"a"},{"id":"z"},{"id":"no name"},{"id":"x\u0000"}]}"#;
    assert_eq!(model_ids(list, Service::Custom).unwrap(), ["a", "z"]);
    assert_eq!(model_ids(br#"{"models":[{"name":"tiny:latest"}]}"#, Service::Ollama).unwrap(), ["tiny:latest"]);
    assert!(model_ids(br#"{"data":[]}"#, Service::OpenAI).is_err());
}

#[cfg(all(test, target_os = "macos"))]
#[tokio::test]
async fn model_discovery_uses_only_a_get_and_refuses_redirects() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    for redirect in [false, true] {
        let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut prefs = DictationPreferences::default();
        prefs.select_provider(Service::Custom);
        prefs.rewrite.base = format!("http://{}/v1", socket.local_addr().unwrap());
        prefs.allow_provider().unwrap();
        let server = tokio::spawn(async move {
            let (mut conn, _) = socket.accept().await.unwrap();
            let mut data = [0; 8192];
            let count = conn.read(&mut data).await.unwrap();
            let req = std::str::from_utf8(&data[..count]).unwrap();
            assert!(req.starts_with("GET /v1/models HTTP/1.1"));
            assert!(!req.to_ascii_lowercase().contains("authorization"));
            let status = if redirect { "307 Temporary Redirect\r\nLocation: /other" } else { "200 OK" };
            let body = r#"{"data":[{"id":"demo"}]}"#;
            let response = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n{body}", body.len());
            conn.write_all(response.as_bytes()).await.unwrap();
        });
        let models = discover(&prefs).await;
        server.await.unwrap();
        if redirect {
            assert!(models.unwrap_err().contains("307"));
        } else {
            assert_eq!(models.unwrap(), ["demo"]);
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn key_review_checks_account_operation_revision_and_navigation_once() {
    let mut draft = DictationPreferences::default();
    draft.provider.service = Service::Groq;
    let account = draft.key_account().unwrap().unwrap();
    let mut changes = KeyChanges::default();
    for forget in [false, true] {
        changes.request(&account, "Groq", forget, 1);
        let id = changes.revision;
        changes.invalidate();
        assert!(changes.accept(id, &draft, 1, true).is_none());
        changes.request("other", "Groq", forget, 1);
        assert!(changes.accept(changes.revision, &draft, 1, true).is_none());
        changes.request(&account, "other", forget, 1);
        assert!(changes.accept(changes.revision, &draft, 1, true).is_none());
        changes.request(&account, "Groq", forget, 1);
        assert!(changes.accept(changes.revision, &draft, 2, true).is_none());
        changes.request(&account, "Groq", forget, 1);
        assert!(changes.accept(changes.revision, &draft, 1, false).is_none());
        changes.request(&account, "Groq", !forget, 1);
        let stale = changes.revision;
        changes.request(&account, "Groq", forget, 1);
        assert!(changes.accept(stale, &draft, 1, true).is_none());
        let id = changes.revision;
        let operation = changes.accept(id, &draft, 1, true).unwrap();
        assert_eq!((operation.account, operation.provider, operation.forget), (account.clone(), "Groq", forget));
        assert!(changes.accept(id, &draft, 1, true).is_none());
    }
}

#[cfg(test)]
#[test]
fn removing_a_prompt_only_edits_the_draft() {
    let mut saved = DictationPreferences::default();
    saved.rewrite.prompts.insert("First".into(), "Short".into());
    saved.rewrite.prompts.insert("Second".into(), "Long".into());
    let mut draft = saved.clone();
    remove_prompt(&mut draft, "First");
    assert!(!draft.rewrite.prompts.contains_key("First"));
    assert_eq!(draft.rewrite.prompts["Second"], "Long");
    assert_eq!(saved.rewrite.prompts["First"], "Short");
}
