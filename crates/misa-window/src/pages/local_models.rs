use crate::ui::button::{Button, ButtonVariant};
use dioxus::prelude::*;

#[component]
pub fn LocalModels(kind: &'static str, locale: String) -> Element {
    let (size, hint) = match kind {
        "parakeet" => ("731 MB", "Parakeet Unified English. Use en-US."),
        "parakeet-v2" => ("730 MB", "Parakeet TDT v2. English only. Use en-US or en-GB."),
        "parakeet-v3" => ("740 MB", "Parakeet TDT v3. Supports 25 European languages, including English, German and French. Use en-US, de-DE or fr-FR, for example."),
        "nemotron" => ("751 MB", "Nemotron Streaming 3.5. Use a regional language code such as en-US or hi-IN."),
        "canary" => ("218 MB", "Canary 180M Flash. English, German, Spanish and French."),
        "cohere" => ("528 MB", "Cohere Transcribe 2 Nano. Supports English, French, Spanish and more."),
        _ => return rsx! { p { role: "alert", "Unknown speech model." } },
    };
    let mut busy = use_signal(|| false);
    let mut status = use_signal(|| None::<(String, Result<bool, String>)>);
    let selected = locale.clone();
    let run = use_callback(move |(install, manual): (bool, bool)| {
        let locale = selected.clone();
        busy.set(true);
        status.set(None);
        spawn(async move {
            let result = model_action(kind, &locale, install).await;
            if manual {
                if let Err(error) = &result { crate::app::action_failed(error.clone()); }
            }
            busy.set(false);
            status.set(Some((locale, result)));
        });
    });
    use_effect(move || run.call((false, false)));
    let checked = status().filter(|(tag, _)| tag == &locale).map(|(_, result)| result);
    rsx! {
        p { class: "text-muted-foreground", "{hint} Download from Hugging Face to use locally." }
        div { class: "flex flex-wrap items-center gap-2",
            Button { variant: ButtonVariant::Outline, disabled: busy(), onclick: move |_| run.call((false, true)), "Check model" }
            if checked != Some(Ok(true)) {
                Button { variant: ButtonVariant::Outline, disabled: busy(), onclick: move |_| run.call((true, true)), "Download model · {size}" }
            }
            if busy() {
                p { role: "status", "Preparing model… Keep these settings open." }
            }
            if let Some(result) = checked {
                match result {
                    Ok(true) => rsx! { p { role: "status", "On this Mac · Verified." } },
                    Ok(false) => rsx! { p { role: "status", "Download this model before dictating." } },
                    Err(error) => rsx! { p { role: "alert", "{error}" } },
                }
            }
        }
    }
}

pub(super) async fn model_action(kind: &str, locale: &str, install: bool) -> Result<bool, String> {
    let helper = crate::cli::misa_program().map_err(|e| e.to_string())?.with_file_name("misa-model");
    let mut cmd = tokio::process::Command::new(helper);
    cmd.kill_on_drop(true).args([kind, locale, if install { "install" } else { "status" }]);
    let output = tokio::time::timeout(std::time::Duration::from_secs(if install { 930 } else { 30 }), cmd.output())
        .await.map_err(|_| "Speech model operation timed out.")?
        .map_err(|e| format!("Cannot start speech helper. Open the installed Misa app. {e}"))?;
    if !output.status.success() {
        return Err(format!("Could not prepare model. {}", String::from_utf8_lossy(&output.stderr).trim()));
    }
    serde_json::from_slice::<serde_json::Value>(&output.stdout).ok()
        .and_then(|v| v["ready"].as_bool()).ok_or_else(|| "Missing model status.".into())
}

#[cfg(test)]
#[test]
fn model_downloads_are_explicit_and_show_their_size() {
    for (kind, size) in [("parakeet", "731 MB"), ("parakeet-v2", "730 MB"), ("parakeet-v3", "740 MB"), ("nemotron", "751 MB"), ("canary", "218 MB"), ("cohere", "528 MB")] {
        let mut dom = VirtualDom::new_with_props(LocalModels, LocalModelsProps { kind, locale: "en-US".into() });
        dom.rebuild_in_place();
        let page = crate::page::keep_sample(dioxus_ssr::render(&dom));
        assert!(page.contains(size) && page.contains("Check model") && page.contains("Hugging Face"));
    }
}
