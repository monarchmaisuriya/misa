//! Only the finished shortcut transcript reaches the selected rewrite service.
use anyhow::{bail, ensure, Result};
use misa_config::{dictation::DictationPreferences, providers::Service};
use reqwest::{Client, RequestBuilder};
use serde_json::{json, Value};

fn client() -> Result<Client> {
    Ok(Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(30)).build()?)
}

async fn send(request: RequestBuilder) -> Result<Value> {
    let mut response = request.send().await.map_err(|e| if e.is_timeout() {
        anyhow::anyhow!("Rewriting timed out")
    } else {
        anyhow::anyhow!("Could not reach the rewriting service")
    })?;
    ensure!(response.status().is_success(), "Rewriting service returned HTTP {}", response.status().as_u16());
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(body.len() + chunk.len() <= 4 * 1024 * 1024, "Rewriting response too large");
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body).map_err(|_| anyhow::anyhow!("Invalid rewriting response"))
}

fn external(request: RequestBuilder, prefs: &DictationPreferences, text: &str, key: &str) -> Result<RequestBuilder> {
    let service = prefs.provider.service;
    ensure!(!matches!(service, Service::Ollama | Service::Apple), "Expected an external service");
    prefs.validate_provider().map_err(anyhow::Error::msg)?;
    let keyed = prefs.key_account().map_err(anyhow::Error::msg)?.is_some();
    ensure!(keyed == !key.is_empty(), "Check this provider’s API key setting");
    let mut credential = reqwest::header::HeaderValue::from_str(&if service == Service::Anthropic {
        key.to_owned()
    } else {
        format!("Bearer {key}")
    })?;
    credential.set_sensitive(true);
    let user = json!({"role":"user","content":text});
    Ok(if service == Service::Anthropic {
        request.header("x-api-key", credential).header("anthropic-version", "2023-06-01")
            .json(&json!({"model":prefs.post_model,"max_tokens":4096,
                "system":prefs.post_prompt,"messages":[user]}))
    } else {
        let request = if keyed { request.header(reqwest::header::AUTHORIZATION, credential) } else { request };
        request.json(&json!({"model":prefs.post_model,
                "messages":[{"role":"system","content":prefs.post_prompt}, user]}))
    })
}

fn output(service: Service, reply: &Value) -> Result<String> {
    let value = match service {
        Service::Ollama => {
            ensure!(reply["done"] == true && reply["done_reason"] != "length", "Incomplete model response");
            &reply["message"]["content"]
        }
        Service::Anthropic => {
            ensure!(reply["stop_reason"] == "end_turn", "Incomplete model response");
            let text = reply["content"].as_array().into_iter().flatten()
                .filter(|block| block["type"] == "text")
                .filter_map(|block| block["text"].as_str()).collect::<String>();
            ensure!(!text.trim().is_empty(), "Empty model response");
            return Ok(text.trim().to_owned());
        }
        _ => {
            let choice = &reply["choices"][0];
            ensure!(choice["finish_reason"] == "stop" && choice["message"]["refusal"].is_null(),
                "Incomplete or declined model response");
            &choice["message"]["content"]
        }
    };
    let text = value.as_str().unwrap_or_default().trim();
    ensure!(!text.is_empty(), "Empty model response");
    Ok(text.to_owned())
}

fn confirm_sharing(prefs: &DictationPreferences, dir: &std::path::Path) -> Result<()> {
    let saved = DictationPreferences::load(dir).map_err(anyhow::Error::msg)?;
    ensure!(saved.provider == prefs.provider && saved.post_model == prefs.post_model
        && saved.rewrite.shortcut == prefs.rewrite.shortcut
        && saved.rewrite.base == prefs.rewrite.base && saved.rewrite.use_key == prefs.rewrite.use_key
        && saved.post_prompt == prefs.post_prompt, "Rewriting settings changed. Nothing was sent");
    Ok(())
}

pub fn rewrite(prefs: &DictationPreferences, text: &str, active: impl Fn() -> bool, dir: &std::path::Path) -> Result<String> {
    prefs.validate_provider().map_err(anyhow::Error::msg)?;
    if !active() { bail!("Cancelled"); }
    let service = prefs.provider.service;
    tokio::runtime::Builder::new_current_thread().enable_all().build()?.block_on(async {
        if service == Service::Apple {
            use tokio::io::AsyncWriteExt;
            use std::process::Stdio;
            let program = std::env::current_exe()?.with_file_name("misa-speech");
            let mut child = tokio::process::Command::new(program).arg("rewrite")
                .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
                .kill_on_drop(true).spawn()?;
            let input = serde_json::to_vec(&json!({"prompt": prefs.post_prompt, "text": text}))?;
            let edit = async move {
                let mut pipe = child.stdin.take().ok_or_else(|| std::io::Error::other("Missing model input"))?;
                pipe.write_all(&input).await?;
                drop(pipe);
                child.wait_with_output().await
            };
            let result = tokio::time::timeout(std::time::Duration::from_secs(30), edit).await??;
            ensure!(result.status.success(), "Check Apple Intelligence availability and language in System Settings");
            let response: Value = serde_json::from_slice(&result.stdout)?;
            let edited = response["text"].as_str().unwrap_or_default().trim();
            ensure!(!edited.is_empty(), "Empty model response");
            return Ok(edited.to_owned());
        }
        let client = client()?;
        let request = client.post(prefs.endpoint(false).map_err(anyhow::Error::msg)?);
        let model = &prefs.post_model;
        let request = if service == Service::Ollama {
            let info = send(client.post("http://127.0.0.1:11434/api/show").json(&json!({"model":model}))).await?;
            if !info["model_info"].is_object() || !info["remote_model"].is_null() || !info["remote_host"].is_null() {
                bail!("Choose an installed local Ollama model");
            }
            request.json(&json!({
                "model":model,"stream":false,"think":false,"truncate":false,"shift":false,
                "messages":[{"role":"system","content":prefs.post_prompt},{"role":"user","content":text}]
            }))
        } else {
            let key = match prefs.key_account().map_err(anyhow::Error::msg)? {
                Some(account) => misa_secrets::dictation_keys::load(&account).map_err(anyhow::Error::msg)?,
                None => String::new(),
            };
            // Permission can change during recording or while Keychain waits for approval.
            confirm_sharing(prefs, dir)?;
            external(request, prefs, text, &key)?
        };
        if !active() { bail!("Cancelled"); }
        output(service, &send(request).await?)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{http::HeaderMap, routing::post, Json, Router};
    use misa_config::providers::Provider;

    fn preferences(service: Service) -> DictationPreferences {
        DictationPreferences {
            provider: Provider { service, consent: Some(service) },
            post_prompt: "Correct spelling.".into(),
            post_model: "synthetic".into(),
            ..Default::default()
        }
    }

    #[test]
    fn missing_consent_stops_before_keychain_or_request() {
        let mut prefs = preferences(Service::Groq);
        prefs.provider.consent = None;
        let result = rewrite(&prefs, "Synthetic", || true, tempfile::tempdir().unwrap().path());
        assert!(result.unwrap_err().to_string().contains("Allow sharing"));
    }

    #[test]
    fn revocation_while_recording_blocks_submission() {
        let dir = tempfile::tempdir().unwrap();
        let original = preferences(Service::Groq);
        original.save(dir.path()).unwrap();
        confirm_sharing(&original, dir.path()).unwrap();
        let mut draft = DictationPreferences::load(dir.path()).unwrap();
        draft.set_rewrite_shortcut("Option+Shift+Space");
        draft.save(dir.path()).unwrap();
        assert!(confirm_sharing(&original, dir.path()).is_err());
        draft.select_provider(Service::Ollama);
        draft.rewrite.shortcut.clear();
        draft.save(dir.path()).unwrap();
        let disabled = DictationPreferences::load(dir.path()).unwrap();
        assert!(disabled.post_model.is_empty());
        assert_eq!(disabled.provider, Provider::default());
        assert!(confirm_sharing(&original, dir.path()).is_err());
    }

    #[test]
    fn cancellation_stops_before_keychain_or_request() {
        let result = rewrite(&preferences(Service::Groq), "Synthetic", || false, tempfile::tempdir().unwrap().path());
        assert_eq!(result.unwrap_err().to_string(), "Cancelled");
    }

    #[tokio::test]
    async fn custom_no_key_sends_no_authorization_and_a_changed_server_blocks_submissions() {
        let dir = tempfile::tempdir().unwrap();
        let mut prefs = preferences(Service::Custom);
        prefs.rewrite.base = "http://127.0.0.1:4321/v1".into();
        prefs.allow_provider().unwrap();
        prefs.save(dir.path()).unwrap();
        let req = external(client().unwrap().post(prefs.endpoint(false).unwrap()), &prefs, "Test", "").unwrap().build().unwrap();
        assert!(!req.headers().contains_key("Authorization"));
        assert_eq!(req.url().path(), "/v1/chat/completions");
        let mut next = prefs.clone();
        next.rewrite.base = "https://example.org/v1".into();
        next.allow_provider().unwrap();
        next.save(dir.path()).unwrap();
        assert!(confirm_sharing(&prefs, dir.path()).is_err());
    }

    #[tokio::test]
    async fn compatible_service_receives_only_prompt_text_and_model() {
        let router = Router::new().route("/", post(|headers: HeaderMap, Json(body): Json<Value>| async move {
            assert_eq!(headers["authorization"], "Bearer dummy");
            assert_eq!(body, json!({"model":"synthetic","messages":[
                {"role":"system","content":"Correct spelling."},{"role":"user","content":"Helo."}
            ]}));
            Json(json!({"choices":[{"message":{"content":"Hello."},"finish_reason":"stop"}]}))
        }));
        let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", socket.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(socket, router).await.unwrap() });
        let request = external(client().unwrap().post(url), &preferences(Service::Groq), "Helo.", "dummy").unwrap();
        assert_eq!(output(Service::Groq, &send(request).await.unwrap()).unwrap(), "Hello.");
        server.abort();
    }

    #[tokio::test]
    async fn redirects_never_forward_text_or_credentials() {
        let router = Router::new()
            .route("/", post(|| async { axum::response::Redirect::temporary("/other") }))
            .route("/other", post(|| async { Json(json!({})) }));
        let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", socket.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(socket, router).await.unwrap() });
        let request = external(client().unwrap().post(url), &preferences(Service::Groq), "Helo.", "dummy").unwrap();
        assert_eq!(send(request).await.unwrap_err().to_string(), "Rewriting service returned HTTP 307");
        server.abort();
    }

    #[tokio::test]
    async fn anthropic_uses_messages_and_returns_text_blocks_only() {
        let req = external(client().unwrap().post(preferences(Service::Anthropic).endpoint(false).unwrap()),
            &preferences(Service::Anthropic), "Helo.", "dummy").unwrap().build().unwrap();
        assert_eq!(req.headers()["x-api-key"], "dummy");
        assert!(req.headers()["x-api-key"].is_sensitive());
        let body: Value = serde_json::from_slice(req.body().unwrap().as_bytes().unwrap()).unwrap();
        assert_eq!(body["system"], "Correct spelling.");
        assert_eq!(body["messages"], json!([{"role":"user","content":"Helo."}]));
        let response = json!({"stop_reason":"end_turn","content":[
            {"type":"thinking","thinking":"hidden"},{"type":"text","text":"Hello."}
        ]});
        assert_eq!(output(Service::Anthropic, &response).unwrap(), "Hello.");
    }

    #[test]
    fn incomplete_or_declined_text_cannot_be_pasted() {
        assert!(output(Service::OpenAI, &json!({"choices":[
            {"finish_reason":"length","message":{"content":"Partial"}}
        ]})).is_err());
        assert!(output(Service::OpenAI, &json!({"choices":[
            {"finish_reason":"stop","message":{"content":"Partial","refusal":"No"}}
        ]})).is_err());
        assert!(output(Service::Anthropic, &json!({"stop_reason":"max_tokens","content":[
            {"type":"text","text":"Partial"}
        ]})).is_err());
        assert!(output(Service::Ollama, &json!({"done":true,"message":{"content":" "}})).is_err());
        assert_eq!(output(Service::Ollama, &json!({"done":true,"message":{"content":"  Hello. "}})).unwrap(), "Hello.");
    }
}
