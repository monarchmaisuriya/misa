//! `/control/writing*`: the writing helper's settings, actions, add-ons,
//! counts and pause, for the Misa window.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use misa_writing::settings::WritingSettings;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::server::{json_error, AppState};
use crate::writing::actions::{self, Fault, Outcome, Tools};
use crate::writing::extensions::{self, Programs};
use crate::writing::Hub;

/// How long the popup that asked gets to close, so the app it covered is in
/// front again before Misa pastes.
const PASTE_AFTER: Duration = Duration::from_millis(400);
const LONGEST_PAUSE_MINUTES: u64 = 24 * 60;

fn hub_of(state: &AppState) -> Result<Arc<Hub>, Response> {
    match &state.recorder_control {
        Some(control) => Ok(crate::writing::hub(&control.data_dir)),
        None => Err(json_error(StatusCode::SERVICE_UNAVAILABLE, "this program has no writing helper")),
    }
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T, Response> {
    tokio::task::spawn_blocking(work).await.map_err(|e| json_error(StatusCode::INTERNAL_SERVER_ERROR, &format!("the writing helper stopped: {e}")))
}

fn whole(hub: &Hub) -> Value {
    let status = hub.status();
    let learned = hub.learned();
    let (input_monitoring, accessibility) = crate::writing::permissions();
    let (runner, _, _) = actions::model_choice(hub);
    json!({
        "settings": &*hub.settings(),
        "status": {
            "running": status.running,
            "reason": status.reason,
            "input_monitoring": input_monitoring,
            "accessibility": accessibility,
            "paused_until_ms": hub.paused_until_ms(),
            "learned": { "phrases": learned.phrases.len(), "names": learned.names.len() },
            "cloud_notice": actions::cloud_notice(runner),
        },
        "key_names": misa_writing::keys::key_names().collect::<Vec<_>>(),
    })
}

/// `GET /control/writing`: every setting, and whether the helper runs.
pub async fn read(State(state): State<Arc<AppState>>) -> Response {
    let hub = match hub_of(&state) {
        Ok(hub) => hub,
        Err(response) => return response,
    };
    match blocking(move || whole(&hub)).await {
        Ok(body) => Json(body).into_response(),
        Err(response) => response,
    }
}

#[derive(Deserialize)]
pub struct SettingsRequest {
    pub settings: Value,
}

/// `PUT /control/writing`: replaces the settings. A value out of range saves
/// nothing. Which add-ons are on changes only through their own routes, so a
/// settings save cannot switch on a script nobody looked at.
pub async fn replace(State(state): State<Arc<AppState>>, Json(request): Json<SettingsRequest>) -> Response {
    let hub = match hub_of(&state) {
        Ok(hub) => hub,
        Err(response) => return response,
    };
    let mut settings: WritingSettings = match serde_json::from_value(request.settings) {
        Ok(settings) => settings,
        Err(e) => return json_error(StatusCode::BAD_REQUEST, &format!("these settings cannot be read: {e}")),
    };
    let saved = blocking(move || {
        hub.update(|current| {
            settings.extensions.allowed = std::mem::take(&mut current.extensions.allowed);
            *current = settings;
        })
        .map(|_| whole(&hub))
    })
    .await;
    match saved {
        Ok(Ok(body)) => Json(body).into_response(),
        Ok(Err(reason)) => json_error(StatusCode::BAD_REQUEST, &reason),
        Err(response) => response,
    }
}

/// `GET /control/writing/actions`: the actions offered on selected text.
pub async fn list_actions(State(state): State<Arc<AppState>>) -> Response {
    let hub = match hub_of(&state) {
        Ok(hub) => hub,
        Err(response) => return response,
    };
    match blocking(move || actions::list(&hub)).await {
        Ok(found) => Json(json!({ "actions": found })).into_response(),
        Err(response) => response,
    }
}

#[derive(Deserialize)]
pub struct RunRequest {
    pub id: String,
    pub text: String,
    #[serde(default)]
    pub paste: bool,
}

/// The text as it is pasted into the app in front: on one line in a
/// terminal, where a pasted line break runs a command.
fn pasted_text<'a>(settings: &WritingSettings, app_id: &str, text: &'a str) -> std::borrow::Cow<'a, str> {
    if misa_writing::rules::is_terminal(settings, app_id) && text.contains(['\n', '\r']) {
        std::borrow::Cow::Owned(misa_writing::clean::clean_for_insert(text, false))
    } else {
        std::borrow::Cow::Borrowed(text)
    }
}

fn later(work: impl FnOnce() -> anyhow::Result<()> + Send + 'static) {
    std::thread::spawn(move || {
        std::thread::sleep(PASTE_AFTER);
        if let Err(e) = work() {
            tracing::warn!("writing: {e}");
        }
    });
}

/// `POST /control/writing/run`: runs one action on the text. With `paste`, a
/// new text replaces the selection in the app in front.
pub async fn run(State(state): State<Arc<AppState>>, Json(request): Json<RunRequest>) -> Response {
    let hub = match hub_of(&state) {
        Ok(hub) => hub,
        Err(response) => return response,
    };
    let runners = state.recorder_control.as_ref().map(|control| control.runner_programs.clone()).unwrap_or_default();
    let tools = Tools { programs: Programs::default(), runners };
    let outcome = match actions::run(&hub, &tools, &request.id, &request.text).await {
        Ok(outcome) => outcome,
        Err(fault) => {
            let status = match fault {
                Fault::Refused(_) => StatusCode::BAD_REQUEST,
                Fault::Unavailable(_) => StatusCode::SERVICE_UNAVAILABLE,
                Fault::Failed(_) => StatusCode::BAD_GATEWAY,
            };
            return json_error(status, fault.message());
        }
    };
    let (kind, text, pasting) = match outcome {
        Outcome::Replace(text) => {
            let paster = if request.paste { crate::snippets::paster() } else { None };
            if let Some(paster) = paster {
                let pasted = text.clone();
                let settings = hub.settings();
                later(move || paster(&pasted_text(&settings, &misa_a11y::typing::front_app_id(), &pasted)));
            }
            ("replace", text, paster.is_some())
        }
        Outcome::Show(text) => ("show", text, false),
        Outcome::Cut => {
            let remover = if request.paste { actions::remover() } else { None };
            if let Some(remover) = remover {
                later(remover);
            }
            ("done", String::new(), remover.is_some())
        }
        Outcome::Done => ("done", String::new(), false),
    };
    Json(json!({ "kind": kind, "text": text, "pasting": pasting })).into_response()
}

fn add_ons(hub: &Hub) -> Value {
    let settings = hub.settings();
    json!({
        "enabled": settings.extensions.enabled,
        "folder": extensions::folder(&hub.data_dir).display().to_string(),
        "extensions": extensions::list(&hub.data_dir, &settings),
    })
}

/// `GET /control/writing/extensions`: the add-on folders and their state.
pub async fn list_extensions(State(state): State<Arc<AppState>>) -> Response {
    let hub = match hub_of(&state) {
        Ok(hub) => hub,
        Err(response) => return response,
    };
    match blocking(move || add_ons(&hub)).await {
        Ok(body) => Json(body).into_response(),
        Err(response) => response,
    }
}

/// `POST /control/writing/extensions/:identifier/on|off`.
pub async fn switch_extension(State(state): State<Arc<AppState>>, Path((identifier, action)): Path<(String, String)>) -> Response {
    let hub = match hub_of(&state) {
        Ok(hub) => hub,
        Err(response) => return response,
    };
    let on = match action.as_str() {
        "on" => true,
        "off" => false,
        _ => return json_error(StatusCode::NOT_FOUND, "an add-on can be switched on or off"),
    };
    match blocking(move || extensions::switch(&hub, &identifier, on).map(|()| add_ons(&hub))).await {
        Ok(Ok(body)) => Json(body).into_response(),
        Ok(Err(reason)) => json_error(StatusCode::BAD_REQUEST, &reason),
        Err(response) => response,
    }
}

fn counts(day: &misa_writing::stats::Day) -> serde_json::Map<String, Value> {
    let mut map = serde_json::Map::new();
    for (name, count) in [
        ("shown", day.shown),
        ("accepted", day.accepted),
        ("words_accepted", day.words_accepted),
        ("typos_fixed", day.typos_fixed),
        ("snippets_expanded", day.snippets_expanded),
        ("emoji_inserted", day.emoji_inserted),
        ("actions_run", day.actions_run),
    ] {
        map.insert(name.into(), count.into());
    }
    map
}

fn stats_body(hub: &Hub) -> Value {
    let stats = hub.stats();
    let days: Vec<Value> = stats
        .days
        .iter()
        .map(|(day, count)| {
            let mut map = counts(count);
            map.insert("day".into(), day.clone().into());
            Value::Object(map)
        })
        .collect();
    json!({
        "enabled": hub.settings().stats.enabled,
        "total": counts(&stats.total()),
        "average_wait_ms": stats.average_wait_ms(),
        "days": days,
    })
}

/// `GET /control/writing/stats`: the counts kept on this Mac, by day.
pub async fn read_stats(State(state): State<Arc<AppState>>) -> Response {
    match hub_of(&state) {
        Ok(hub) => Json(stats_body(&hub)).into_response(),
        Err(response) => response,
    }
}

/// `DELETE /control/writing/stats`: forgets the counts.
pub async fn clear_stats(State(state): State<Arc<AppState>>) -> Response {
    let hub = match hub_of(&state) {
        Ok(hub) => hub,
        Err(response) => return response,
    };
    match blocking(move || hub.clear_stats().map(|()| stats_body(&hub))).await {
        Ok(Ok(body)) => Json(body).into_response(),
        Ok(Err(reason)) => json_error(StatusCode::INTERNAL_SERVER_ERROR, &reason),
        Err(response) => response,
    }
}

#[derive(Deserialize)]
pub struct PauseRequest {
    pub minutes: u64,
}

/// `POST /control/writing/pause`: pauses the helper in every app; 0 resumes.
pub async fn pause(State(state): State<Arc<AppState>>, Json(request): Json<PauseRequest>) -> Response {
    let hub = match hub_of(&state) {
        Ok(hub) => hub,
        Err(response) => return response,
    };
    if request.minutes > LONGEST_PAUSE_MINUTES {
        return json_error(StatusCode::BAD_REQUEST, "a pause is at most 24 hours; switch the helper off for longer");
    }
    Json(json!({ "paused_until_ms": hub.pause(request.minutes) })).into_response()
}

/// `DELETE /control/writing/learned`: forgets the learned phrases and names.
pub async fn clear_learned(State(state): State<Arc<AppState>>) -> Response {
    let hub = match hub_of(&state) {
        Ok(hub) => hub,
        Err(response) => return response,
    };
    match blocking(move || hub.clear_learned()).await {
        Ok(Ok(())) => Json(json!({ "phrases": 0, "names": 0 })).into_response(),
        Ok(Err(reason)) => json_error(StatusCode::INTERNAL_SERVER_ERROR, &reason),
        Err(response) => response,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_result_pasted_into_a_terminal_is_on_one_line() {
        let mut settings = WritingSettings::default();
        settings.privacy.terminal_apps = vec!["com.example.term".into()];
        assert_eq!(pasted_text(&settings, "com.example.term", "ls\nrm x"), "ls rm x");
        assert_eq!(pasted_text(&settings, "com.example.notes", "one\ntwo"), "one\ntwo");
        assert_eq!(pasted_text(&settings, "com.example.term", "one line"), "one line");
    }
}
