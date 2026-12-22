//! Asks the running Misa for moments. The window has no search of its own, so
//! it finds what the command line and the agents find.

use anyhow::{Context, Result};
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
    let port = misa_config::load_user_config(data_dir)
        .map_err(anyhow::Error::msg)?
        .api_port
        .unwrap_or(misa_config::DEFAULT_API_PORT);
    let token = match std::fs::read_to_string(data_dir.join("token")) {
        Ok(token) => token,
        // Misa writes it when it first starts.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).context("could not read Misa's token"),
    };
    let client = reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(40))
        .build()?;
    let sent = client
        .get(format!("http://127.0.0.1:{port}/search"))
        .query(&[("q", question), ("content_type", "all"), ("limit", MOST_RESULTS)])
        .bearer_auth(token.trim())
        .send()
        .await;
    let response = match sent {
        Err(error) if error.is_connect() => return Ok(None),
        sent => sent?.error_for_status()?,
    };
    answer(response.json().await?, question).map(Some)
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

    #[tokio::test]
    async fn a_stopped_misa_is_not_an_error() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(search(dir.path(), "x").await.unwrap(), None);
        std::fs::write(dir.path().join("token"), "t").unwrap();
        // A port that was free a moment ago has nobody listening.
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        std::fs::write(dir.path().join("config.toml"), format!("api_port = {port}\n")).unwrap();
        assert_eq!(search(dir.path(), "x").await.unwrap(), None);
    }
}
