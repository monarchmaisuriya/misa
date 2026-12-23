//! Asks the running Misa whether it is recording, through the control token
//! that only the window and the menu hold.

use anyhow::Result;
use serde::Deserialize;
use std::path::Path;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct RecorderState {
    pub paused: bool,
    /// The menu's status line, when the menu bar is running.
    pub status: Option<String>,
    pub login_item: Option<String>,
    pub last_note_failure: Option<String>,
    /// The running config; `None` until Misa has loaded it.
    pub settings: Option<SettingsState>,
    /// Whether Ask can answer now; `None` from a Misa without a recorder.
    pub ask: Option<AskState>,
}

/// Whether Ask can answer, and the runner it sends text to. Misa decides
/// this with the same check Ask itself makes.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct AskState {
    pub runner: String,
    /// Misa's reason Ask would refuse now.
    pub blocked: Option<String>,
}

/// `Ok(None)` when Misa is not running.
pub async fn state(data_dir: &Path) -> Result<Option<RecorderState>> {
    read_state(data_dir).await
}

/// The running config, with the names and values `/control/settings` takes.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SettingsState {
    pub capture_mode: String,
    /// Days, or "forever".
    pub keep_media_days: serde_json::Value,
    pub keep_text_days: serde_json::Value,
    pub transcript_language: String,
    /// A built-in icon name, or the full path of an image.
    pub menu_bar_icon_active: String,
    pub menu_bar_icon_inactive: String,
    pub start_at_login: bool,
    pub notes_runner: String,
    pub spoken_languages: Vec<String>,
    /// The built-in password managers plus the user's own list.
    pub excluded_apps: Vec<String>,
    /// The part of `excluded_apps` that cannot be removed.
    pub built_in_excluded_apps: Vec<String>,
    pub continuous_interval_seconds: u32,
    pub search_by_meaning: bool,
    pub api_port: u16,
}

/// `Ok(None)` when Misa is not running, or has not loaded its config yet.
pub async fn settings(data_dir: &Path) -> Result<Option<SettingsState>> {
    #[derive(Deserialize)]
    struct WithSettings {
        settings: Option<SettingsState>,
    }
    Ok(read_state::<WithSettings>(data_dir).await?.and_then(|state| state.settings))
}

/// Changes one setting, as the menu does. `kind` and `value` are the names
/// and values `/control/settings` takes.
pub async fn set_setting(data_dir: &Path, kind: &str, value: serde_json::Value) -> Result<()> {
    change(data_dir, "settings", serde_json::json!({ "kind": kind, "value": value })).await
}

/// The menu's "Choose image..." for one state ("active" or "inactive").
pub async fn use_icon_image(data_dir: &Path, state: &str, source_path: &Path) -> Result<()> {
    change(data_dir, "menu-icon-image", serde_json::json!({ "state": state, "source_path": source_path })).await
}

/// The menu's Quit Misa.
pub async fn quit(data_dir: &Path) -> Result<()> {
    change(data_dir, "quit", serde_json::json!({})).await
}

async fn read_state<T: serde::de::DeserializeOwned>(data_dir: &Path) -> Result<Option<T>> {
    let port = crate::local_api::port(data_dir)?;
    let Some(token) = crate::local_api::token(data_dir, "control-token")? else { return Ok(None) };
    let sent = crate::local_api::client(Duration::from_secs(5))?
        .get(format!("http://127.0.0.1:{port}/control/state"))
        .bearer_auth(token)
        .send()
        .await;
    let response = match sent {
        Err(error) if error.is_connect() => return Ok(None),
        sent => sent?.error_for_status()?,
    };
    Ok(Some(response.json().await?))
}

/// Starts (`on`) or stops recording, as the menu's Start/Stop does.
pub async fn set_recording(data_dir: &Path, on: bool) -> Result<()> {
    change(data_dir, "recording", serde_json::json!({ "on": on })).await
}

/// Sends one change to `/control/<route>`. Misa's own words come back as the
/// error when it refuses.
pub async fn change(data_dir: &Path, route: &str, body: serde_json::Value) -> Result<()> {
    let port = crate::local_api::port(data_dir)?;
    let Some(token) = crate::local_api::token(data_dir, "control-token")? else { anyhow::bail!(NOT_RUNNING) };
    let sent = crate::local_api::client(Duration::from_secs(30))?
        .post(format!("http://127.0.0.1:{port}/control/{route}"))
        .bearer_auth(token)
        .json(&body)
        .send()
        .await;
    let response = match sent {
        Err(error) if error.is_connect() => anyhow::bail!(NOT_RUNNING),
        sent => sent?,
    };
    if response.status().is_success() {
        return Ok(());
    }
    let status = response.status();
    #[derive(Deserialize)]
    struct Refused {
        error: String,
    }
    match response.json::<Refused>().await {
        Ok(refused) => anyhow::bail!(refused.error),
        Err(_) => anyhow::bail!("Misa answered {status}"),
    }
}

const NOT_RUNNING: &str = "Misa isn't running";

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_state_is_read_with_the_control_token() {
        use std::io::{Read, Write};
        let dir = tempfile::tempdir().unwrap();
        let misa = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        std::fs::write(dir.path().join("token"), "agent\n").unwrap();
        std::fs::write(dir.path().join("control-token"), "control\n").unwrap();
        let port = misa.local_addr().unwrap().port();
        std::fs::write(dir.path().join("config.toml"), format!("api_port = {port}\n")).unwrap();
        let served = std::thread::spawn(move || {
            let (mut stream, _) = misa.accept().unwrap();
            let mut asked = Vec::new();
            while !asked.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                stream.read_exact(&mut byte).unwrap();
                asked.push(byte[0]);
            }
            let body = r#"{"paused":true,"status":"Stopped","login_item":"on","last_note_failure":null}"#;
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            String::from_utf8(asked).unwrap()
        });
        let state = state(dir.path()).await.unwrap();
        assert_eq!(
            state,
            Some(RecorderState {
                paused: true,
                status: Some("Stopped".into()),
                login_item: Some("on".into()),
                last_note_failure: None,
                settings: None,
                ask: None,
            })
        );
        let asked = served.join().unwrap();
        assert!(asked.starts_with("GET /control/state "), "{asked}");
        assert!(asked.contains("authorization: Bearer control\r\n"), "{asked}");
    }

    #[tokio::test]
    async fn starting_and_stopping_send_the_choice_with_the_control_token() {
        use std::io::{Read, Write};
        let dir = tempfile::tempdir().unwrap();
        let misa = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        std::fs::write(dir.path().join("control-token"), "control\n").unwrap();
        let port = misa.local_addr().unwrap().port();
        std::fs::write(dir.path().join("config.toml"), format!("api_port = {port}\n")).unwrap();
        let served = std::thread::spawn(move || {
            let mut asked = Vec::new();
            for _ in 0..2 {
                let (mut stream, _) = misa.accept().unwrap();
                let mut request = Vec::new();
                let mut byte = [0];
                while !request.ends_with(b"}") {
                    stream.read_exact(&mut byte).unwrap();
                    request.push(byte[0]);
                }
                write!(stream, "HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n").unwrap();
                asked.push(String::from_utf8(request).unwrap());
            }
            asked
        });
        set_recording(dir.path(), false).await.unwrap();
        set_recording(dir.path(), true).await.unwrap();
        let asked = served.join().unwrap();
        for (request, body) in asked.iter().zip([r#"{"on":false}"#, r#"{"on":true}"#]) {
            assert!(request.starts_with("POST /control/recording "), "{request}");
            assert!(request.contains("authorization: Bearer control\r\n"), "{request}");
            assert!(request.ends_with(body), "{request}");
        }
    }

    #[tokio::test]
    async fn starting_without_misa_says_misa_is_not_running() {
        let dir = tempfile::tempdir().unwrap();
        let error = set_recording(dir.path(), true).await.unwrap_err();
        assert_eq!(error.to_string(), "Misa isn't running");
    }

    #[tokio::test]
    async fn a_stopped_misa_is_not_an_error() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(state(dir.path()).await.unwrap(), None);
        std::fs::write(dir.path().join("control-token"), "t").unwrap();
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        std::fs::write(dir.path().join("config.toml"), format!("api_port = {port}\n")).unwrap();
        assert_eq!(state(dir.path()).await.unwrap(), None);
    }
}
