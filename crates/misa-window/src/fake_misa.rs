//! A stand-in for the running Misa, for page tests: it listens on a free
//! port, keeps every request it gets and replies with what the test says.

use serde_json::Value;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc};
use std::time::Duration;

/// What Misa would reply to (method, route, body): a status and a JSON text.
/// The method and the route arrive in lower case.
pub type Answer = Arc<dyn Fn(&str, &str, &Value) -> (u16, String) + Send + Sync>;

pub struct FakeMisa {
    folder: tempfile::TempDir,
    asked: mpsc::Receiver<(String, String, Value)>,
}

impl FakeMisa {
    /// A data folder whose Misa answers with `answer`.
    pub fn running(answer: Answer) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        point_at(folder.path(), listener.local_addr().unwrap().port());
        let (sent, asked) = mpsc::channel();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut head = Vec::new();
                let mut byte = [0];
                while !head.ends_with(b"\r\n\r\n") {
                    if stream.read_exact(&mut byte).is_err() {
                        break;
                    }
                    head.push(byte[0]);
                }
                let head = String::from_utf8_lossy(&head).to_lowercase();
                let length =
                    head.lines().find_map(|line| line.strip_prefix("content-length: ")).map_or(0, |n| n.trim().parse().unwrap());
                let mut body = vec![0; length];
                if stream.read_exact(&mut body).is_err() {
                    continue;
                }
                let body: Value = if body.is_empty() { Value::Null } else { serde_json::from_slice(&body).unwrap() };
                let mut first = head.split_whitespace();
                let (Some(method), Some(route)) = (first.next(), first.next()) else { continue };
                let (status, reply) = answer(method, route, &body);
                let _ = sent.send((method.to_string(), route.to_string(), body));
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                );
            }
        });
        Self { folder, asked }
    }

    /// A data folder whose Misa is not running: its port has no listener.
    pub fn stopped() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        point_at(folder.path(), port);
        Self { folder, asked: mpsc::channel().1 }
    }

    pub fn data_dir(&self) -> PathBuf {
        self.folder.path().to_path_buf()
    }

    /// The next request Misa got.
    pub fn sent(&self) -> (String, String, Value) {
        self.asked.recv_timeout(Duration::from_secs(5)).expect("Misa got no request")
    }

    /// Every request Misa has got and the test has not read yet.
    pub fn all_sent(&self) -> Vec<(String, String, Value)> {
        self.asked.try_iter().collect()
    }
}

fn point_at(folder: &Path, port: u16) {
    std::fs::write(folder.join("config.toml"), format!("api_port = {port}\n")).unwrap();
    std::fs::write(folder.join("control-token"), "control\n").unwrap();
}
