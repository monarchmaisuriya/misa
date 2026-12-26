//! Assist uses its own grants and credentials. Only the session owner can apply an action.
use crate::assist::{Action, Drawing, Mode, Point, Request};
use crate::assist_control::Frame;
use futures::future::BoxFuture;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{atomic::AtomicBool, Arc};
use std::time::Duration;

mod audio;
mod live;
pub(crate) use live::NO_REPLY;
mod planner;
#[cfg(test)]
mod tests;

pub const KEY_FILE: &str = "assist-keys.json";
const RESTORE: &str = "Cannot read Assist keys. Restore the original encrypted file and matching data key.";
const LIMIT: usize = 16 * 1024;
const TIMEOUT: Duration = Duration::from_secs(30);
const STOPPED: &str = "Session stopped";

#[derive(Clone)]
pub struct Io {
    pub capture: Arc<dyn Fn() -> BoxFuture<'static, Result<(u64, Frame), String>> + Send + Sync>,
    pub emit: Arc<dyn Fn(u64, Action) -> BoxFuture<'static, Result<String, String>> + Send + Sync>,
    pub status: Arc<dyn Fn(String) + Send + Sync>,
    pub transcript: Arc<dyn Fn(String) + Send + Sync>,
    pub audio: Arc<dyn Fn(&[u8]) + Send + Sync>,
    pub stopped: Arc<dyn Fn() -> bool + Send + Sync>,
}

impl Io {
    fn check(&self) -> Result<(), String> {
        if (self.stopped)() { Err(STOPPED.into()) } else { Ok(()) }
    }

    async fn revoked(&self) {
        while !(self.stopped)() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

#[derive(Clone, Serialize)]
pub struct ProviderInfo {
    pub id: String,
    pub label: String,
    pub model: String,
    pub cloud: bool,
    pub live: bool,
    pub ready: bool,
    pub key_set: bool,
}

const PROVIDERS: &[(&str, &str, &str)] = &[
    ("demo", "Practice", "demo"),
    ("ollama", "Ollama (local)", "gemma4:12b"),
    ("openai", "OpenAI", "gpt-4.1-mini"),
    ("gemini", "Google Gemini", "gemini-3.5-flash-lite"),
    ("anthropic", "Anthropic", "claude-haiku-4-5-20251001"),
    ("openrouter", "OpenRouter + OpenAI", "openai/gpt-4.1-mini"),
    ("deepseek", "DeepSeek", "deepseek-flash"),
    ("openai-live", "OpenAI Live", "gpt-realtime-2.1-mini"),
    ("gemini-live", "Google Gemini Live", "gemini-live-1"),
];

fn cloud(id: &str) -> bool {
    !matches!(id, "demo" | "ollama")
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Keys {
    version: u8,
    keys: BTreeMap<String, String>,
}

fn valid_key(id: &str, key: &str, allow_clear: bool) -> bool {
    cloud(id) && PROVIDERS.iter().any(|p| p.0 == id)
        && (allow_clear || !key.is_empty()) && key.len() <= 8192 && key.bytes().all(|b| b.is_ascii_graphic())
}

fn read_keys(dir: &Path) -> Result<Keys, String> {
    use std::io::{ErrorKind, Read};
    use std::os::unix::fs::OpenOptionsExt;
    if !misa_db::has_data_key() {
        return Err("Unlock Misa before using Assist keys".into());
    }
    let file = match std::fs::OpenOptions::new().read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(dir.join(KEY_FILE)) {
        Ok(file) if file.metadata().is_ok_and(|m| m.is_file()) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Keys { version: 1, keys: BTreeMap::new() }),
        _ => return Err(RESTORE.into()),
    };
    let mut bytes = Vec::new();
    file.take(131073).read_to_end(&mut bytes).map_err(|_| RESTORE)?;
    if bytes.len() > 131072 { return Err(RESTORE.into()); }
    let data = misa_db::sealed::unseal_data(&bytes).map_err(|_| RESTORE)?;
    let value: Keys = serde_json::from_slice(&data).map_err(|_| RESTORE)?;
    if value.version != 1 || !value.keys.iter().all(|(id, key)| valid_key(id, key, false)) {
        return Err(RESTORE.into());
    }
    Ok(value)
}

pub fn set_key(dir: &Path, provider: &str, key: &str) -> Result<(), String> {
    if !valid_key(provider, key, true) {
        return Err("Choose a cloud service and enter an API key without whitespace".into());
    }
    misa_config::with_lock(dir, "assist-keys.lock", || {
        let mut data = read_keys(dir)?;
        if key.is_empty() {
            data.keys.remove(provider);
        } else {
            data.keys.insert(provider.into(), key.into());
        }
        let bytes = serde_json::to_vec(&data).map_err(|_| "Could not encode Assist keys")?;
        misa_db::sealed::write_data_file(&dir.join(KEY_FILE), &bytes)
            .map_err(|_| "Could not save Assist keys".into())
    })
}

pub fn providers(dir: &Path) -> Vec<ProviderInfo> {
    let keys = read_keys(dir);
    PROVIDERS.iter().map(|&(id, label, model)| {
        let key_set = keys.as_ref().is_ok_and(|data| data.keys.contains_key(id));
        ProviderInfo {
            id: id.into(), label: label.into(), model: model.into(), cloud: cloud(id),
            live: id.ends_with("-live"), ready: !cloud(id) || key_set, key_set,
        }
    }).collect()
}

fn authorize(dir: &Path, req: &Request) -> Result<String, String> {
    let id = req.provider.as_str();
    let (_, _, model) = PROVIDERS.iter().find(|p| p.0 == id).ok_or("Unknown Assist provider")?;
    if req.live != id.ends_with("-live") || req.mic != req.live {
        return Err("Only Live sessions can stream microphone audio. Choose a matching provider.".into());
    }
    if req.live && req.mode != Mode::Guide {
        return Err("Live can only guide. Stop and start a separate supervised task to act.".into());
    }
    if req.text.len() > LIMIT || (!req.live && req.text.trim().is_empty()) {
        return Err("Enter a task up to 16 KiB".into());
    }
    if id == "demo" {
        if req.screen || req.record || req.target.is_some() || !matches!(req.mode, Mode::Guide | Mode::DryRun) {
            return Err("Practice needs no window, recording or control".into());
        }
        return Ok(String::new());
    }
    if req.screen != req.target.is_some() || (!req.screen && matches!(req.mode, Mode::Drive | Mode::Background)) {
        return Err("Choose one window for screen guidance or control".into());
    }
    if id == "ollama" {
        if req.model.is_empty() || req.model.len() > 160 || req.model.to_lowercase().contains("cloud")
            || !req.model.bytes().all(|b| b.is_ascii_alphanumeric() || b".:/_-".contains(&b)) {
            return Err("Choose an installed local Ollama model".into());
        }
        return Ok(String::new());
    }
    if req.model != *model || !req.consent_text || !req.consent_results
        || (req.screen && !req.consent_screen) || (req.mic && !req.consent_mic) {
        return Err("Review this provider, model, instructions, tool results and media before starting".into());
    }
    read_keys(dir)?.keys.remove(id).ok_or_else(|| "Save a separate API key for this Assist provider".into())
}

pub fn validate(dir: &Path, request: &Request) -> Result<(), String> {
    authorize(dir, request).map(|_| ())
}

pub async fn run(dir: &Path, request: &Request, io: Io) -> Result<(), String> {
    io.check()?;
    let key = authorize(dir, request)?;
    tokio::select! {
        biased;
        _ = io.revoked() => Err(STOPPED.into()),
        result = async {
            if request.provider == "demo" {
                practice(&io, &request.text).await
            } else if request.live {
                live::run(request, &io, &key).await
            } else {
                planner::run(request, &io, &key).await
            }
        } => result,
    }
}

async fn practice(io: &Io, text: &str) -> Result<(), String> {
    let chart = text.to_lowercase().contains("chart");
    let steps = if chart { &["Select", "Chart", "Highlight"][..] } else { &["Scroll down"][..] };
    for (i, step) in steps.iter().enumerate() {
        io.check()?;
        (io.status)(format!("Practice: {step}"));
        let point = Point { x: 0.5, y: 0.25 + i as f64 * 0.2 };
        let action = if chart {
            Action::Draw { drawing: Drawing { kind: "label".into(), label: step.to_string(), points: vec![point] } }
        } else {
            Action::Scroll { dy: 400 }
        };
        (io.emit)(0, action).await?;
        tokio::time::sleep(Duration::from_millis(650)).await;
    }
    io.check()?;
    (io.emit)(0, Action::Answer { text: "Practice finished. No app was changed.".into() }).await?;
    Ok(())
}

pub async fn transcribe(_dir: &Path, held: Arc<AtomicBool>) -> Result<String, String> {
    audio::transcribe(held).await
}
