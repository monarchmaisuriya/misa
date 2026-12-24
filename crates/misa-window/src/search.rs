//! Asks the running Misa for moments. The window has no search of its own, so
//! it finds what the command line and the agents find.

use anyhow::Result;
use misa_time::{DateTime, Utc};
use misa_db::Moment;
use serde::Deserialize;
use std::path::Path;
use std::time::Duration;

const MOST_RESULTS: &str = "50";
/// Characters of a moment's text shown before the first word that matches.
const BEFORE_MATCH: usize = 24;
const PASSAGE_CHARS: usize = 160;

#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub moment: Moment,
    pub at: DateTime<Utc>,
    /// The app, or "Call".
    pub place: String,
    pub passage: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Answer {
    pub found: Vec<Found>,
    /// What the answer leaves out, in Misa's words.
    pub note: Option<String>,
}

#[derive(Deserialize)]
struct Response {
    data: Vec<Item>,
    left_out: Option<LeftOut>,
    meaning_note: Option<String>,
}

#[derive(Deserialize)]
struct LeftOut {
    message: String,
}

#[derive(Deserialize)]
struct Item {
    #[serde(rename = "type")]
    kind: String,
    content: serde_json::Value,
}

#[derive(Deserialize)]
struct Screen {
    frame_id: i64,
    app_name: String,
    text: String,
    timestamp: DateTime<Utc>,
    matched_text: Option<String>,
}

#[derive(Deserialize)]
struct Call {
    chunk_id: i64,
    text: String,
    timestamp: DateTime<Utc>,
    matched_text: Option<String>,
}

/// `Ok(None)` when Misa is not running.
pub async fn search(data_dir: &Path, question: &str) -> Result<Option<Answer>> {
    let port = crate::local_api::port(data_dir)?;
    let Some(token) = crate::local_api::token(data_dir, "token")? else { return Ok(None) };
    let client = crate::local_api::client(Duration::from_secs(40))?;
    let sent = client
        .get(format!("http://127.0.0.1:{port}/search"))
        .query(&[("q", question), ("content_type", "all"), ("limit", MOST_RESULTS)])
        .bearer_auth(token)
        // Names this read in Misa's agent-read log.
        .header("x-misa-agent", "misa-window")
        .send()
        .await;
    let response = match sent {
        Err(error) if error.is_connect() => return Ok(None),
        sent => sent?.error_for_status()?,
    };
    answer(response.json().await?, question).map(Some)
}

/// Misa's answer to a question, with the moments it was written from.
#[derive(Debug, Clone, PartialEq)]
pub struct Reply {
    pub text: String,
    pub sources: Answer,
}

/// The company that a notes runner sends text to, or `None` when the runner
/// stays on this Mac.
pub fn cloud_service(runner: &str) -> Option<&'static str> {
    match runner {
        "claude" => Some("Anthropic"),
        "codex" => Some("OpenAI"),
        "opencode" => Some("the service OpenCode is set to use"),
        _ => None,
    }
}

/// A runner's name as the window shows it.
pub fn runner_label(runner: &str) -> String {
    match runner {
        "opencode" => "OpenCode".into(),
        other => {
            let mut letters = other.chars();
            letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
        }
    }
}

/// Asks the notes runner a question about the recordings, through the
/// control token. `Ok(None)` when Misa is not running; Misa's own words come
/// back as the error when it refuses.
/// `runner` is the notes runner the window checked; Misa refuses when the
/// live one differs.
pub async fn ask(data_dir: &Path, question: &str, runner: &str) -> Result<Option<Reply>> {
    #[derive(Deserialize)]
    struct Asked {
        answer: String,
        data: Vec<Item>,
    }
    #[derive(Deserialize)]
    struct Refused {
        error: String,
    }
    let port = crate::local_api::port(data_dir)?;
    let Some(token) = crate::local_api::token(data_dir, "control-token")? else { return Ok(None) };
    // The route waits up to 120 s for the runner.
    let sent = crate::local_api::client(Duration::from_secs(180))?
        .post(format!("http://127.0.0.1:{port}/control/ask"))
        .bearer_auth(token)
        .json(&serde_json::json!({ "question": question, "runner": runner }))
        .send()
        .await;
    let response = match sent {
        Err(error) if error.is_connect() => return Ok(None),
        sent => sent?,
    };
    let status = response.status();
    if !status.is_success() {
        match response.json::<Refused>().await {
            Ok(refused) => anyhow::bail!(refused.error),
            Err(_) => anyhow::bail!("Misa answered {status}"),
        }
    }
    let asked: Asked = response.json().await?;
    let sources = answer(Response { data: asked.data, left_out: None, meaning_note: None }, question)?;
    Ok(Some(Reply { text: asked.answer, sources }))
}

fn answer(response: Response, question: &str) -> Result<Answer> {
    let mut found = Vec::new();
    for Item { kind, content } in response.data {
        let (moment, at, place, text, matched) = match kind.as_str() {
            "OCR" => {
                let it: Screen = serde_json::from_value(content)?;
                (Moment::Screen(it.frame_id), it.timestamp, it.app_name, it.text, it.matched_text)
            }
            "Audio" => {
                let it: Call = serde_json::from_value(content)?;
                (Moment::Clip(it.chunk_id), it.timestamp, "Call".to_string(), it.text, it.matched_text)
            }
            // Misa also answers with kinds that are no moment on the timeline.
            _ => continue,
        };
        let passage = passage(matched.as_deref().unwrap_or(&text), question);
        found.push(Found { moment, at, place, passage });
    }
    let notes: Vec<_> = response.left_out.map(|left| left.message).into_iter().chain(response.meaning_note).collect();
    Ok(Answer { found, note: (!notes.is_empty()).then(|| notes.join(" ")) })
}

/// One line of `text`, from a little before the first word of `question`.
fn passage(text: &str, question: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    let wanted: Vec<String> = question.split_whitespace().map(str::to_lowercase).collect();
    let mut first = words
        .iter()
        .position(|word| {
            let word = word.to_lowercase();
            wanted.iter().any(|wanted| word.contains(wanted.as_str()))
        })
        .unwrap_or(0);
    let mut before = 0;
    while first > 0 && before + words[first - 1].chars().count() < BEFORE_MATCH {
        first -= 1;
        before += words[first].chars().count() + 1;
    }
    words[first..].join(" ").chars().take(PASSAGE_CHARS).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_keeps_order_and_skips_what_the_window_cannot_open() {
        let json = r#"{"data": [
            {"type": "Audio", "content": {"chunk_id": 7, "text": "how much", "timestamp": "2026-01-05T09:00:00Z", "device_name": "x"}},
            {"type": "Memory", "content": {"id": 1}},
            {"type": "OCR", "content": {"frame_id": 3, "app_name": "Notes", "text": "all of it", "matched_text": "the\npassage", "timestamp": "2026-01-05T08:00:00Z"}}
        ], "pagination": {"total": 9}, "left_out": {"screen": 1, "audio": 0, "message": "1 more."}, "meaning_note": "Not ready."}"#;
        let answer = answer(serde_json::from_str(json).unwrap(), "much").unwrap();
        let rows: Vec<_> = answer.found.iter().map(|f| (f.moment, f.place.as_str(), f.passage.as_str())).collect();
        assert_eq!(rows, [(Moment::Clip(7), "Call", "how much"), (Moment::Screen(3), "Notes", "the passage")]);
        assert_eq!(answer.note.as_deref(), Some("1 more. Not ready."));
    }

    #[test]
    fn a_moment_that_cannot_be_read_is_an_error_not_a_gap() {
        let json = r#"{"data": [{"type": "OCR", "content": {"frame_id": 3}}]}"#;
        assert!(answer(serde_json::from_str(json).unwrap(), "x").is_err());
    }

    #[test]
    fn a_passage_starts_near_the_word() {
        let text = format!("{}the new Pricing page", "before ".repeat(50));
        assert_eq!(passage(&text, "pricing plan"), "before before the new Pricing page");
        assert_eq!(passage("nothing here", "pricing"), "nothing here");
        assert_eq!(passage("", "pricing"), "");
    }

    #[tokio::test]
    async fn the_question_goes_to_misa_with_its_token() {
        use std::io::{Read, Write};
        let dir = tempfile::tempdir().unwrap();
        let misa = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        std::fs::write(dir.path().join("token"), "secret\n").unwrap();
        let port = misa.local_addr().unwrap().port();
        std::fs::write(dir.path().join("config.toml"), format!("api_port = {port}\n")).unwrap();
        let served = std::thread::spawn(move || {
            ["200 OK", "500 Internal Server Error"].map(|status| {
                let (mut stream, _) = misa.accept().unwrap();
                let mut asked = Vec::new();
                while !asked.ends_with(b"\r\n\r\n") {
                    let mut byte = [0];
                    stream.read_exact(&mut byte).unwrap();
                    asked.push(byte[0]);
                }
                let body = r#"{"data": []}"#;
                write!(stream, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
                    .unwrap();
                String::from_utf8(asked).unwrap()
            })
        });
        assert_eq!(search(dir.path(), "a & b").await.unwrap(), Some(Answer::default()));
        assert!(search(dir.path(), "x").await.is_err(), "a failed search is not an empty one");
        let asked = &served.join().unwrap()[0];
        assert!(asked.starts_with("GET /search?q=a+%26+b&content_type=all&limit=50 "), "{asked}");
        assert!(asked.contains("authorization: Bearer secret\r\n"), "{asked}");
    }

    #[test]
    fn only_cloud_runners_name_a_service() {
        assert_eq!(cloud_service("claude"), Some("Anthropic"));
        assert_eq!(cloud_service("codex"), Some("OpenAI"));
        assert!(cloud_service("opencode").is_some());
        assert_eq!(cloud_service("ollama"), None);
        assert_eq!(cloud_service("none"), None);
    }

    #[tokio::test]
    async fn a_question_goes_to_ask_with_the_control_token_and_refusals_keep_misas_words() {
        use std::io::{Read, Write};
        let dir = tempfile::tempdir().unwrap();
        let misa = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        std::fs::write(dir.path().join("token"), "agent\n").unwrap();
        std::fs::write(dir.path().join("control-token"), "control\n").unwrap();
        let port = misa.local_addr().unwrap().port();
        std::fs::write(dir.path().join("config.toml"), format!("api_port = {port}\n")).unwrap();
        let replies = [
            ("200 OK", r#"{"answer": "On Tuesday.", "data": [{"type": "OCR", "content": {"frame_id": 3, "app_name": "Notes", "text": "dentist Tuesday", "timestamp": "2026-01-05T08:00:00Z"}}]}"#),
            ("400 Bad Request", r#"{"error": "Choose a notes runner in Settings"}"#),
        ];
        let served = std::thread::spawn(move || {
            replies.map(|(status, body)| {
                let (mut stream, _) = misa.accept().unwrap();
                let mut asked = Vec::new();
                while !asked.ends_with(b"\r\n\r\n") {
                    let mut byte = [0];
                    stream.read_exact(&mut byte).unwrap();
                    asked.push(byte[0]);
                }
                let head = String::from_utf8(asked).unwrap();
                let length: usize = head
                    .lines()
                    .find_map(|line| line.strip_prefix("content-length: "))
                    .map_or(0, |n| n.trim().parse().unwrap());
                let mut sent = vec![0; length];
                stream.read_exact(&mut sent).unwrap();
                write!(stream, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
                    .unwrap();
                (head, String::from_utf8(sent).unwrap())
            })
        });
        let reply = ask(dir.path(), "dentist", "claude").await.unwrap().unwrap();
        assert_eq!(reply.text, "On Tuesday.");
        assert_eq!(reply.sources.found.iter().map(|f| f.moment).collect::<Vec<_>>(), [Moment::Screen(3)]);
        let refused = ask(dir.path(), "dentist", "claude").await.unwrap_err();
        assert_eq!(refused.to_string(), "Choose a notes runner in Settings");
        let [(head, body), _] = served.join().unwrap();
        assert!(head.starts_with("POST /control/ask "), "{head}");
        assert!(head.contains("authorization: Bearer control\r\n"), "{head}");
        assert_eq!(serde_json::from_str::<serde_json::Value>(&body).unwrap(), serde_json::json!({"question": "dentist", "runner": "claude"}));
    }

    #[tokio::test]
    async fn a_stopped_misa_is_not_an_error() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(search(dir.path(), "x").await.unwrap(), None);
        std::fs::write(dir.path().join("token"), "t").unwrap();
        // A port that was free a moment ago has nobody listening.
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        std::fs::write(dir.path().join("config.toml"), format!("api_port = {port}\n")).unwrap();
        assert_eq!(search(dir.path(), "x").await.unwrap(), None);
        assert_eq!(ask(dir.path(), "x", "ollama").await.unwrap(), None, "no control token");
        std::fs::write(dir.path().join("control-token"), "c").unwrap();
        assert_eq!(ask(dir.path(), "x", "ollama").await.unwrap(), None, "nobody listening");
    }
}
