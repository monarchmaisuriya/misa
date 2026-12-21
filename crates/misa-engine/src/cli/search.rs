//! `misa search`, `misa timeline` and `misa mcp`: read what misa recorded.
//!
//! All three ask the running misa through its local API (see
//! `local_api_client`), so they return exactly what `GET /search` and
//! `GET /timeline` return. Text output shows each moment's local time, app
//! and window, then a snippet, and names any matches left out; `--json` prints
//! the API response unchanged.

use anyhow::Result;
use chrono::Local;
use misa_core::paths;
use std::path::PathBuf;

use crate::cli::{McpArgs, MomentFilterArgs, SearchArgs, TimelineArgs};
use crate::local_api_client::{resolve_api_port, LocalApiClient, MomentFilter};
use crate::mcp_server::McpServer;
use crate::routes::content::ContentItem;
use crate::routes::search::SearchResponse;

/// Longest snippet printed per result, in characters.
const SNIPPET_CHARS: usize = 160;

pub async fn handle_search_command(args: &SearchArgs) -> Result<()> {
    let (api, filter) = client_and_filter(&args.filter)?;
    let response = api.search(&args.query, &filter).await?;
    print_response(&response, Some(&args.query), args.filter.json)
}

pub async fn handle_timeline_command(args: &TimelineArgs) -> Result<()> {
    let (api, filter) = client_and_filter(&args.filter)?;
    let response = api.timeline(&filter).await?;
    print_response(&response, None, args.filter.json)
}

/// Serves MCP on stdin and stdout until the client closes stdin.
pub async fn handle_mcp_command(args: &McpArgs) -> Result<()> {
    let data_dir = data_dir_or_default(&args.data_dir);
    let port = resolve_api_port(&data_dir, args.port)?;
    let notes_dir = data_dir.join("notes");
    let server = McpServer::new(LocalApiClient::over_http(data_dir, port)?, notes_dir);
    server
        .serve(tokio::io::BufReader::new(tokio::io::stdin()), tokio::io::stdout())
        .await
}

fn data_dir_or_default(data_dir: &Option<String>) -> PathBuf {
    data_dir
        .as_ref()
        .map(PathBuf::from)
        .unwrap_or_else(paths::default_misa_data_dir)
}

fn client_and_filter(args: &MomentFilterArgs) -> Result<(LocalApiClient, MomentFilter)> {
    let filter = MomentFilter::from_text(
        args.since.as_deref(),
        args.until.as_deref(),
        args.app.as_deref(),
        args.kind.as_deref(),
        args.limit,
    )?;
    let data_dir = data_dir_or_default(&args.data_dir);
    let port = resolve_api_port(&data_dir, args.port)?;
    Ok((LocalApiClient::over_http(data_dir, port)?, filter))
}

fn print_response(response: &SearchResponse, query: Option<&str>, json: bool) -> Result<()> {
    if json {
        println!("{}", serde_json::to_string(response)?);
    } else if response.data.is_empty() {
        eprintln!("no results");
    } else {
        print!("{}", format_response_text(response, query));
    }
    Ok(())
}

/// The moments as `format_moments_text` prints them, then one line naming the
/// matches the answer leaves out.
pub fn format_response_text(response: &SearchResponse, query: Option<&str>) -> String {
    let mut out = format_moments_text(&response.data, query);
    if let Some(left_out) = &response.left_out {
        out.push_str(&left_out.message);
        out.push('\n');
    }
    out
}

/// Two lines per moment: `<local time>  <app> - <window>`, then an indented
/// snippet of its text centred on the first match of `query`.
pub fn format_moments_text(items: &[ContentItem], query: Option<&str>) -> String {
    let mut out = String::new();
    for item in items {
        let (timestamp, heading, text) = match item {
            ContentItem::OCR(c) => (
                c.timestamp,
                format!("{} - {}", c.app_name, c.window_name),
                c.text.as_str(),
            ),
            ContentItem::UI(c) => (
                c.timestamp,
                format!("{} - {}", c.app_name, c.window_name),
                c.text.as_str(),
            ),
            ContentItem::Audio(c) => (
                c.timestamp,
                format!("audio - {}", c.device_name),
                c.transcription.as_str(),
            ),
            ContentItem::Input(c) => (
                c.timestamp,
                format!("{} - {}", c.app_name.as_deref().unwrap_or(""), c.event_type),
                c.text_content.as_deref().unwrap_or(""),
            ),
            ContentItem::Memory(c) => {
                out.push_str(&format!(
                    "{}  memory - {}\n    {}\n",
                    c.created_at,
                    c.source,
                    snippet(&c.content, query)
                ));
                continue;
            }
        };
        let local = timestamp.with_timezone(&Local).format("%Y-%m-%d %H:%M:%S");
        out.push_str(&format!("{local}  {heading}\n    {}\n", snippet(text, query)));
    }
    out
}

/// `text` with every run of spaces and line breaks as one space.
pub(crate) fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// One line of at most `SNIPPET_CHARS` characters from `text`, centred on the
/// first case-insensitive match of `query` when there is one.
pub(crate) fn snippet(text: &str, query: Option<&str>) -> String {
    let flat: Vec<char> = one_line(text).chars().collect();
    if flat.len() <= SNIPPET_CHARS {
        return flat.into_iter().collect();
    }
    let match_at = query
        .filter(|q| !q.trim().is_empty())
        .and_then(|q| {
            let lower: String = flat.iter().collect::<String>().to_lowercase();
            lower
                .find(&q.trim().to_lowercase())
                .map(|byte| lower[..byte].chars().count())
        })
        .unwrap_or(0);
    let start = match_at
        .saturating_sub(SNIPPET_CHARS / 3)
        .min(flat.len() - SNIPPET_CHARS);
    let end = start + SNIPPET_CHARS;
    format!(
        "{}{}{}",
        if start > 0 { "..." } else { "" },
        flat[start..end].iter().collect::<String>(),
        if end < flat.len() { "..." } else { "" }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{Cli, Command};
    use clap::Parser;

    #[test]
    fn search_takes_the_contract_flags() {
        let cli = Cli::try_parse_from([
            "misa", "search", "deploy failed", "--since", "9am", "--until", "now", "--app",
            "Terminal", "--type", "screen", "--limit", "5", "--json",
        ])
        .unwrap();
        match cli.command {
            Command::Search(args) => {
                assert_eq!(args.query, "deploy failed");
                assert_eq!(args.filter.since.as_deref(), Some("9am"));
                assert_eq!(args.filter.until.as_deref(), Some("now"));
                assert_eq!(args.filter.app.as_deref(), Some("Terminal"));
                assert_eq!(args.filter.kind.as_deref(), Some("screen"));
                assert_eq!(args.filter.limit, Some(5));
                assert!(args.filter.json);
            }
            _ => panic!("expected Search command"),
        }
    }

    #[test]
    fn search_needs_a_query_and_timeline_does_not() {
        assert!(Cli::try_parse_from(["misa", "search"]).is_err());
        let cli = Cli::try_parse_from(["misa", "timeline", "--since", "1h ago"]).unwrap();
        match cli.command {
            Command::Timeline(args) => assert_eq!(args.filter.since.as_deref(), Some("1h ago")),
            _ => panic!("expected Timeline command"),
        }
    }

    #[test]
    fn snippet_keeps_short_text_on_one_line() {
        assert_eq!(snippet("a\nb\r\n  c", None), "a b c");
    }

    #[test]
    fn snippet_centres_on_the_match_in_long_text() {
        let text = format!("{} deploy FAILED at step 3 {}", "x ".repeat(200), "y ".repeat(200));
        let s = snippet(&text, Some("deploy failed"));
        assert!(s.starts_with("...") && s.ends_with("..."), "{s}");
        assert!(s.contains("deploy FAILED at step 3"), "{s}");
        assert_eq!(s.chars().count(), SNIPPET_CHARS + 6);
    }
}
