//! Client for the running misa's local API, shared by `misa search`,
//! `misa timeline` and `misa mcp`.
//!
//! Every query goes through the `/search` and `/timeline` routes, so the
//! command line, the MCP tools and the HTTP API return the same results from
//! one query path. The token is read from `<data dir>/token` on each request,
//! so a client started before misa works once misa is up.

use crate::api_token::{read_token, token_path};
use crate::routes::search::SearchResponse;
use crate::routes::time::parse_flexible_datetime;
use anyhow::{anyhow, bail, ensure, Context, Result};
use misa_time::{DateTime, Utc};
use futures::future::BoxFuture;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Results returned when no limit is given.
pub const DEFAULT_RESULT_LIMIT: u32 = 20;
/// Largest limit a caller may ask for.
pub const MAX_RESULT_LIMIT: u32 = 200;

/// Which recordings a query covers. `None` in a filter means both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MomentKind {
    /// Text read from the screen (accessibility first, OCR second).
    Screen,
    /// Transcribed speech.
    Audio,
}

/// The filters `misa search`, `misa timeline` and the MCP tools share.
#[derive(Debug, Clone, PartialEq)]
pub struct MomentFilter {
    pub since: Option<DateTime<Utc>>,
    pub until: Option<DateTime<Utc>>,
    pub app: Option<String>,
    pub kind: Option<MomentKind>,
    pub limit: u32,
}

impl MomentFilter {
    /// Checks filter values typed by a person or an agent. Times accept ISO
    /// 8601, relative (`1h ago`) and local clock forms (`today`, `9am`).
    pub fn from_text(
        since: Option<&str>,
        until: Option<&str>,
        app: Option<&str>,
        kind: Option<&str>,
        limit: Option<u32>,
    ) -> Result<Self> {
        let limit = limit.unwrap_or(DEFAULT_RESULT_LIMIT);
        if !(1..=MAX_RESULT_LIMIT).contains(&limit) {
            bail!("limit must be 1 to {MAX_RESULT_LIMIT}, not {limit}");
        }
        let kind = match kind {
            None => None,
            Some("screen") => Some(MomentKind::Screen),
            Some("audio") => Some(MomentKind::Audio),
            Some(other) => bail!("type must be screen or audio, not '{other}'"),
        };
        let time = |name: &str, raw: Option<&str>| {
            raw.map(|s| parse_flexible_datetime(s).map_err(|e| anyhow!("{name}: {e}")))
                .transpose()
        };
        Ok(Self {
            since: time("since", since)?,
            until: time("until", until)?,
            app: app.filter(|a| !a.is_empty()).map(String::from),
            kind,
            limit,
        })
    }
}

/// The port of the running Misa: the flag when given, else `api_port` from
/// `<data dir>/config.toml`, else the default port. Same order as `misa record`.
pub fn resolve_api_port(data_dir: &Path, port_flag: Option<u16>) -> Result<u16> {
    if let Some(port) = port_flag {
        return Ok(port);
    }
    let config = misa_config::load_user_config(data_dir).map_err(anyhow::Error::msg)?;
    Ok(config.api_port.unwrap_or(misa_config::DEFAULT_API_PORT))
}

/// Sends one GET request to the local API and returns the status code and body.
/// Production uses HTTP; tests pass the router in-process.
pub trait ApiTransport: Send + Sync {
    fn send(&self, request: reqwest::Request) -> BoxFuture<'_, Result<(u16, Vec<u8>)>>;
}

/// A GET request to `127.0.0.1:<port><route>` carrying the token read from
/// `<data dir>/token` now, so a token made after the caller started is used.
pub fn authorized_get(
    data_dir: &Path,
    port: u16,
    route: &str,
    params: Vec<(&str, String)>,
) -> Result<reqwest::Request> {
    let token = read_token(data_dir)?;
    let mut url = reqwest::Url::parse(&format!("http://127.0.0.1:{port}{route}"))
        .context("building the API address")?;
    if !params.is_empty() {
        url.query_pairs_mut().extend_pairs(params);
    }
    let mut request = reqwest::Request::new(reqwest::Method::GET, url);
    request.headers_mut().insert(
        reqwest::header::AUTHORIZATION,
        format!("Bearer {token}")
            .parse()
            .context("the API token is not a valid header value")?,
    );
    Ok(request)
}

/// The message shown when nothing answers on the API port.
pub fn not_running_message(port: u16) -> String {
    format!(
        "Misa is not running: nothing answers on 127.0.0.1:{port}. Open Misa.app or run `misa record`, then try again."
    )
}

struct HttpTransport {
    client: reqwest::Client,
    port: u16,
}

impl ApiTransport for HttpTransport {
    fn send(&self, request: reqwest::Request) -> BoxFuture<'_, Result<(u16, Vec<u8>)>> {
        Box::pin(async move {
            let response = self.client.execute(request).await.map_err(|e| {
                if e.is_connect() {
                    anyhow!(not_running_message(self.port))
                } else {
                    anyhow!("could not read from Misa on 127.0.0.1:{}: {e}", self.port)
                }
            })?;
            let status = response.status().as_u16();
            let body = response.bytes().await?.to_vec();
            Ok((status, body))
        })
    }
}

pub struct LocalApiClient {
    data_dir: PathBuf,
    port: u16,
    transport: Box<dyn ApiTransport>,
    /// The name sent in `x-misa-agent`, which the agent-read log records and
    /// per-agent tool limits read.
    caller: std::sync::RwLock<String>,
    /// Send the recorder's per-launch secret, so a hop inside the recorder
    /// is not logged a second time. Only the recorder holds the secret.
    internal: bool,
}

impl LocalApiClient {
    /// Talks to Misa over HTTP on `127.0.0.1:<port>`. Proxy settings are
    /// ignored so the request never leaves the machine.
    pub fn over_http(data_dir: PathBuf, port: u16) -> Result<Self> {
        let client = reqwest::Client::builder()
            .no_proxy()
            .connect_timeout(Duration::from_secs(3))
            // The server gives up on a search after 30 s.
            .timeout(Duration::from_secs(40))
            .build()
            .context("building the HTTP client")?;
        Ok(Self::with_transport(
            data_dir,
            port,
            Box::new(HttpTransport { client, port }),
        ))
    }

    pub fn with_transport(data_dir: PathBuf, port: u16, transport: Box<dyn ApiTransport>) -> Self {
        Self {
            data_dir,
            port,
            transport,
            caller: std::sync::RwLock::new("unknown".to_string()),
            internal: false,
        }
    }

    /// Names the caller in every request (see `agent_reads`).
    pub fn named(self, caller: &str) -> Self {
        self.set_caller(caller);
        self
    }

    /// Changes the caller name, for an MCP server that learns its client's
    /// name from `initialize`.
    pub fn set_caller(&self, caller: &str) {
        *self.caller.write().unwrap_or_else(|e| e.into_inner()) = misa_config::agent_name(caller);
    }

    /// Marks every request as the recorder's own internal hop. Use only
    /// inside the recorder process.
    pub fn internal(mut self) -> Self {
        self.internal = true;
        self
    }

    fn request(&self, route: &str, params: Vec<(&str, String)>) -> Result<reqwest::Request> {
        let mut request = authorized_get(&self.data_dir, self.port, route, params)?;
        let headers = request.headers_mut();
        let caller = self.caller.read().unwrap_or_else(|e| e.into_inner()).clone();
        headers.insert(crate::agent_reads::AGENT_HEADER, caller.parse().context("caller name is not a valid header value")?);
        if self.internal {
            headers.insert(crate::agent_reads::INTERNAL_HEADER, crate::agent_reads::internal_secret().parse()?);
        }
        Ok(request)
    }

    /// Full-text search over screen text and transcripts.
    pub async fn search(&self, query: &str, filter: &MomentFilter) -> Result<SearchResponse> {
        let mut params = vec![("q", query.to_string())];
        params.push((
            "content_type",
            match filter.kind {
                None => "all",
                Some(MomentKind::Screen) => "ocr",
                Some(MomentKind::Audio) => "audio",
            }
            .to_string(),
        ));
        if let Some(since) = filter.since {
            params.push(("start_time", since.to_rfc3339()));
        }
        if let Some(until) = filter.until {
            params.push(("end_time", until.to_rfc3339()));
        }
        self.fetch("/search", params, filter).await
    }

    /// Moments in a time range, newest first. A missing `since` means the
    /// start of today (local clock); a missing `until` means now.
    pub async fn timeline(&self, filter: &MomentFilter) -> Result<SearchResponse> {
        let since = match filter.since {
            Some(since) => since,
            None => parse_flexible_datetime("today").map_err(anyhow::Error::msg)?,
        };
        let until = filter.until.unwrap_or_else(Utc::now);
        let mut params = vec![
            ("start_time", since.to_rfc3339()),
            ("end_time", until.to_rfc3339()),
        ];
        match filter.kind {
            None => {}
            Some(MomentKind::Screen) => params.push(("content_type", "screen".to_string())),
            Some(MomentKind::Audio) => params.push(("content_type", "audio".to_string())),
        }
        self.fetch("/timeline", params, filter).await
    }

    /// The agent tools of Misa's plugins that are on, from `GET /tools`.
    pub async fn tools(&self) -> Result<serde_json::Value> {
        let request = self.request("/tools", Vec::new())?;
        let (status, body) = self.transport.send(request).await?;
        ensure!(status == 200, "Misa answered {status} for its tool list");
        let answer: serde_json::Value =
            serde_json::from_slice(&body).context("Misa's tool list is not JSON")?;
        answer
            .get("tools")
            .filter(|tools| tools.is_array())
            .cloned()
            .context("Misa's tool list has no tools array")
    }

    /// Runs one plugin tool through `POST /tools/{name}`. The outer error
    /// means Misa could not be asked; the inner one is the tool's own
    /// failure, which an agent can read and act on.
    pub async fn call_tool(&self, name: &str, input: &serde_json::Value) -> Result<std::result::Result<serde_json::Value, String>> {
        let mut request = self.request(&format!("/tools/{name}"), Vec::new())?;
        *request.method_mut() = reqwest::Method::POST;
        request.headers_mut().insert(
            reqwest::header::CONTENT_TYPE,
            reqwest::header::HeaderValue::from_static("application/json"),
        );
        *request.body_mut() = Some(serde_json::to_vec(input)?.into());
        let (status, body) = self.transport.send(request).await?;
        let answer: serde_json::Value = serde_json::from_slice(&body)
            .with_context(|| format!("Misa answered {status} for the tool {name}, and the answer is not JSON"))?;
        let message = || answer.get("error").and_then(|e| e.as_str()).unwrap_or("no message").to_string();
        match status {
            200 => answer.get("result").cloned().map(Ok).context("Misa's tool answer has no result"),
            404 => Err(anyhow!("unknown tool: {name}")),
            // 403: the owner turned this tool off for this agent.
            403 | 422 => Ok(Err(message())),
            _ => Err(anyhow!("Misa answered {status} for the tool {name}: {}", message())),
        }
    }

    async fn fetch(
        &self,
        route: &str,
        mut params: Vec<(&str, String)>,
        filter: &MomentFilter,
    ) -> Result<SearchResponse> {
        if let Some(app) = &filter.app {
            params.push(("app_name", app.clone()));
        }
        params.push(("limit", filter.limit.to_string()));
        // Keep timestamps in UTC; callers convert to local time for display.
        params.push(("timezone", "utc".to_string()));

        let request = self.request(route, params)?;

        let (status, body) = self.transport.send(request).await?;
        match status {
            200..=299 => serde_json::from_slice(&body)
                .context("Misa answered with results this version of the command cannot read"),
            401 => bail!(
                "Misa rejected the token in {}. The file changed after Misa started: quit and reopen Misa, then try again.",
                token_path(&self.data_dir).display()
            ),
            _ => {
                let message = serde_json::from_slice::<serde_json::Value>(&body)
                    .ok()
                    .and_then(|v| v["error"].as_str().map(String::from))
                    .unwrap_or_else(|| String::from_utf8_lossy(&body).into_owned());
                bail!("Misa answered {status}: {message}")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_defaults_to_twenty_results_and_both_kinds() {
        let filter = MomentFilter::from_text(None, None, None, None, None).unwrap();
        assert_eq!(filter.limit, 20);
        assert_eq!(filter.kind, None);
        assert_eq!(filter.since, None);
    }

    #[test]
    fn filter_rejects_a_limit_outside_one_to_two_hundred() {
        assert!(MomentFilter::from_text(None, None, None, None, Some(200)).is_ok());
        for bad in [0, 201] {
            let err = MomentFilter::from_text(None, None, None, None, Some(bad))
                .unwrap_err()
                .to_string();
            assert_eq!(err, format!("limit must be 1 to 200, not {bad}"));
        }
    }

    #[test]
    fn filter_accepts_only_screen_or_audio() {
        let screen = MomentFilter::from_text(None, None, None, Some("screen"), None).unwrap();
        assert_eq!(screen.kind, Some(MomentKind::Screen));
        let audio = MomentFilter::from_text(None, None, None, Some("audio"), None).unwrap();
        assert_eq!(audio.kind, Some(MomentKind::Audio));
        let err = MomentFilter::from_text(None, None, None, Some("ocr"), None).unwrap_err();
        assert_eq!(err.to_string(), "type must be screen or audio, not 'ocr'");
    }

    #[test]
    fn filter_names_the_bad_time_flag() {
        let err = MomentFilter::from_text(None, Some("soon"), None, None, None).unwrap_err();
        assert!(err.to_string().starts_with("until: invalid time 'soon'"), "{err}");
        let ok = MomentFilter::from_text(Some("9am"), Some("1h ago"), None, None, None).unwrap();
        assert!(ok.since.is_some() && ok.until.is_some());
    }

    #[test]
    fn port_comes_from_flag_then_config_then_default() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(resolve_api_port(dir.path(), None).unwrap(), 3131);
        std::fs::write(dir.path().join("config.toml"), "api_port = 4141\n").unwrap();
        assert_eq!(resolve_api_port(dir.path(), None).unwrap(), 4141);
        assert_eq!(resolve_api_port(dir.path(), Some(5151)).unwrap(), 5151);
    }
}
