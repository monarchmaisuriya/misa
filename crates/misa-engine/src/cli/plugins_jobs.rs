//! `misa plugins` and `misa jobs`: read-only lists from the running Misa,
//! through the control routes the window uses.

use crate::api_token::read_control_token;
use crate::local_api_client::{not_running_message, resolve_api_port};
use anyhow::{bail, Context, Result};
use serde_json::Value;
use std::path::Path;
use std::time::Duration;

async fn control_get(data_dir: &Path, port: u16, route: &str) -> Result<Value> {
    let token = read_control_token(data_dir)?;
    let client = reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(10))
        .build()?;
    let response = client
        .get(format!("http://127.0.0.1:{port}{route}"))
        .bearer_auth(token)
        .send()
        .await
        .map_err(|e| if e.is_connect() { anyhow::anyhow!(not_running_message(port)) } else { e.into() })?;
    let status = response.status();
    let body: Value = response.json().await.with_context(|| format!("reading {route}"))?;
    if !status.is_success() {
        bail!("{route} answered {status}: {}", body["error"].as_str().unwrap_or("no reason given"));
    }
    Ok(body)
}

fn port_for(data_dir: &Path, port: Option<u16>) -> u16 {
    port.unwrap_or_else(|| resolve_api_port(data_dir, None).unwrap_or(misa_config::DEFAULT_API_PORT))
}

/// One line per plugin: id, state, kind, and what it may use.
pub fn plugin_lines(body: &Value) -> Vec<String> {
    let plugins = body["plugins"].as_array().cloned().unwrap_or_default();
    plugins
        .iter()
        .map(|p| {
            let mut line = format!(
                "{:<22} {:<12} {}",
                p["id"].as_str().unwrap_or("?"),
                p["state"].as_str().unwrap_or("?"),
                p["kind"].as_str().unwrap_or("?"),
            );
            if let Some(error) = p["error"].as_str() {
                line.push_str(&format!("  error: {error}"));
            }
            if let Some(by) = p["by"].as_str() {
                line.push_str(&format!("  turned off by {by}"));
            }
            let uses: Vec<&str> = p["requires"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            if !uses.is_empty() {
                line.push_str(&format!("  uses: {}", uses.join(", ")));
            }
            line
        })
        .collect()
}

/// One line per job: id, state, kind, attempts, and the last error.
pub fn job_lines(body: &Value) -> Vec<String> {
    let jobs = body["jobs"].as_array().cloned().unwrap_or_default();
    jobs.iter()
        .map(|j| {
            let mut line = format!(
                "{:<6} {:<10} {:<20} {}/{}",
                j["id"],
                j["state"].as_str().unwrap_or("?"),
                j["kind"].as_str().unwrap_or("?"),
                j["attempts"],
                j["max_attempts"],
            );
            if let Some(error) = j["last_error"].as_str() {
                line.push_str(&format!("  last error: {error}"));
            }
            line
        })
        .collect()
}

pub async fn handle_plugins_command(data_dir: &Path, port: Option<u16>) -> Result<()> {
    let body = control_get(data_dir, port_for(data_dir, port), "/control/plugins").await?;
    for line in plugin_lines(&body) {
        println!("{line}");
    }
    Ok(())
}

pub async fn handle_jobs_command(data_dir: &Path, port: Option<u16>, failed: bool) -> Result<()> {
    let route = if failed { "/control/jobs?state=failed" } else { "/control/jobs" };
    let body = control_get(data_dir, port_for(data_dir, port), route).await?;
    let lines = job_lines(&body);
    if lines.is_empty() {
        println!("{}", if failed { "no failed jobs" } else { "no jobs" });
    }
    for line in lines {
        println!("{line}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_failed_plugin_shows_its_error_and_an_outside_one_what_it_uses() {
        let body = json!({ "plugins": [
            { "id": "notes", "state": "failed", "kind": "built_in", "error": "no runner", "requires": [] },
            { "id": "tester", "state": "disabled", "kind": "outside", "by": "config", "requires": ["search"] },
        ]});
        let lines = plugin_lines(&body);
        assert!(lines[0].contains("failed") && lines[0].contains("error: no runner"), "{}", lines[0]);
        assert!(lines[1].contains("turned off by config") && lines[1].contains("uses: search"), "{}", lines[1]);
    }

    #[test]
    fn a_failed_job_shows_its_runs_and_last_error() {
        let body = json!({ "jobs": [
            { "id": 7, "state": "failed", "kind": "daily-note", "attempts": 3, "max_attempts": 3, "last_error": "runner timed out" },
        ]});
        let line = &job_lines(&body)[0];
        assert!(line.contains("3/3") && line.contains("last error: runner timed out"), "{line}");
    }
}
