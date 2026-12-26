use crate::ui::button::{Button, ButtonVariant};
use dioxus::prelude::*;

#[component]
pub fn LocalModels(kind: &'static str) -> Element {
    let (size, hint) = match kind {
        "parakeet" => ("731 MB", "Parakeet Unified English. Use en-US."),
        "nemotron" => ("751 MB", "Nemotron Streaming 3.5. Use a regional language code such as en-US or hi-IN."),
        "canary" => ("218 MB", "Canary 180M Flash. English, German, Spanish and French."),
        "cohere" => ("528 MB", "Cohere Transcribe 2 Nano. Supports English, French, Spanish and more."),
        _ => return rsx! { p { role: "alert", "Unknown speech model." } },
    };
    let mut busy = use_signal(|| false);
    let mut status = use_signal(|| None::<Result<bool, String>>);
    let mut run = move |install: bool| {
        busy.set(true);
        status.set(None);
        spawn(async move {
            let result = model_action(kind, install).await;
            if let Err(error) = &result { crate::app::action_failed(error.clone()); }
            busy.set(false);
            status.set(Some(result));
        });
    };
    let mut check = run.clone();
    rsx! {
        p { class: "text-muted-foreground", "{hint} Download from Hugging Face to use locally." }
        div { class: "flex flex-wrap items-center gap-2",
            Button { variant: ButtonVariant::Outline, disabled: busy(), onclick: move |_| check(false), "Check model" }
            Button { variant: ButtonVariant::Outline, disabled: busy(), onclick: move |_| run(true), "Download model · {size}" }
            if busy() {
                p { role: "status", "Preparing model… Keep these settings open." }
            }
            if let Some(result) = status() {
                match result {
                    Ok(true) => rsx! { p { role: "status", "Model verified and ready." } },
                    Ok(false) => rsx! { p { role: "status", "Download this model before dictating." } },
                    Err(error) => rsx! { p { role: "alert", "{error}" } },
                }
            }
        }
    }
}

async fn model_action(kind: &str, install: bool) -> Result<bool, String> {
    let helper = crate::cli::misa_program().map_err(|e| e.to_string())?.with_file_name("misa-model");
    let mut cmd = tokio::process::Command::new(helper);
    cmd.kill_on_drop(true).args([kind, "en-US", if install { "install" } else { "status" }]);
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
    for (kind, size) in [("parakeet", "731 MB"), ("nemotron", "751 MB"), ("canary", "218 MB"), ("cohere", "528 MB")] {
        let mut dom = VirtualDom::new_with_props(LocalModels, LocalModelsProps { kind });
        dom.rebuild_in_place();
        let page = crate::page::keep_sample(dioxus_ssr::render(&dom));
        assert!(page.contains(size) && page.contains("Check model") && page.contains("Hugging Face"));
    }
}
