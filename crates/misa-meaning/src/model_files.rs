//! Fetches the search model once and checks it before use.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{bail, ensure, Context, Result};
use futures::StreamExt;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tracing::info;

use crate::model::split_weights;

/// A download that stops sending for this long is given up.
const STALLED_AFTER: Duration = Duration::from_secs(30);

/// The model as downloaded: one file that also holds the weights.
const DOWNLOADED: &str = "downloaded.onnx";
const TOKENIZER: &str = "tokenizer.json";

struct ModelFile {
    /// Name on disk.
    name: &'static str,
    url: String,
    size: u64,
    sha256: &'static str,
}

/// Where the model's files are, and what the downloads must contain.
pub struct ModelFiles {
    /// Holds the finished files. It gets this name in one step, after every
    /// checksum matched, so a folder that exists is complete.
    ready: PathBuf,
    downloads: [ModelFile; 2],
    /// Turns the downloaded model into the files that are loaded.
    prepare: fn(&Path, &Path) -> Result<()>,
}

/// `~/Library/Caches/misa/meaning` on a Mac, next to the speech models.
pub fn default_model_dir() -> Result<PathBuf> {
    let cache = dirs::cache_dir().context("this account has no cache folder")?;
    Ok(cache.join("misa").join("meaning"))
}

impl ModelFiles {
    pub fn in_dir(dir: impl Into<PathBuf>) -> Self {
        const REVISION: &str = "https://huggingface.co/ibm-granite/granite-embedding-97m-multilingual-r2/resolve/d0638e6c9b1f30388df3fd3187951b547c422883";
        Self {
            ready: dir.into().join("granite-97m-multilingual-r2-d0638e6c"),
            downloads: [
                ModelFile {
                    name: TOKENIZER,
                    url: format!("{REVISION}/tokenizer.json"),
                    size: 25_301_672,
                    sha256: "4f2842d568e2724370aec203652a42ac783c7937f8347a1a2cc7506d71f1582f",
                },
                ModelFile {
                    name: DOWNLOADED,
                    url: format!("{REVISION}/onnx/model.onnx"),
                    size: 390_004_608,
                    sha256: "68e592b160673d30250824c1116bc6ab33f70efb22b97c9e1d7ce1e69c1c9d70",
                },
            ],
            prepare: split_weights,
        }
    }

    pub(crate) fn model(&self) -> PathBuf {
        self.ready.join("model.onnx")
    }

    pub(crate) fn tokenizer(&self) -> PathBuf {
        self.ready.join(TOKENIZER)
    }

    pub fn are_present(&self) -> bool {
        self.ready.is_dir()
    }

    /// Downloads and prepares the model, unless that was done before.
    pub async fn ensure_present(&self) -> Result<()> {
        if self.are_present() {
            return Ok(());
        }
        let unfinished = self.ready.with_extension("unfinished");
        remove_dir(&unfinished).await?;
        let result = self.fetch_into(&unfinished).await;
        if result.is_err() {
            let _ = remove_dir(&unfinished).await;
        }
        result
    }

    async fn fetch_into(&self, dir: &Path) -> Result<()> {
        tokio::fs::create_dir_all(dir).await?;
        for file in &self.downloads {
            info!("downloading the search model: {}", file.name);
            download(file, &dir.join(file.name))
                .await
                .with_context(|| format!("could not download {}", file.url))?;
        }
        let (prepare, downloaded, model) =
            (self.prepare, dir.join(DOWNLOADED), dir.join("model.onnx"));
        tokio::task::spawn_blocking(move || {
            prepare(&downloaded, &model)?;
            std::fs::remove_file(&downloaded)?;
            anyhow::Ok(())
        })
        .await??;
        tokio::fs::rename(dir, &self.ready).await?;
        Ok(())
    }
}

async fn remove_dir(dir: &Path) -> std::io::Result<()> {
    match tokio::fs::remove_dir_all(dir).await {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

async fn download(file: &ModelFile, path: &Path) -> Result<()> {
    let client = reqwest::Client::builder()
        .connect_timeout(STALLED_AFTER)
        .read_timeout(STALLED_AFTER)
        .build()?;
    let response = client.get(&file.url).send().await?.error_for_status()?;

    let mut out = tokio::fs::File::create(path).await?;
    let mut hash = Sha256::new();
    let mut size = 0;
    let mut body = response.bytes_stream();
    while let Some(bytes) = body.next().await {
        let bytes = bytes?;
        size += bytes.len() as u64;
        ensure!(
            size <= file.size,
            "expected {} bytes, got more",
            file.size
        );
        hash.update(&bytes);
        out.write_all(&bytes).await?;
    }
    out.sync_all().await?;

    ensure!(size == file.size, "expected {} bytes, got {size}", file.size);
    let found: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if found != file.sha256 {
        bail!("expected SHA-256 {}, got {found}", file.sha256);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tokio::io::AsyncReadExt;
    use tokio::net::TcpListener;

    const HELLO_SHA256: &str = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";

    /// Answers every request with `body`, and keeps the requests it saw.
    async fn serve(body: &'static str, declared_len: usize) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/file", listener.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut buffer = vec![0; 4096];
                let n = stream.read(&mut buffer).await.unwrap_or(0);
                log.lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&buffer[..n]).into_owned());
                let head = format!("HTTP/1.1 200 OK\r\ncontent-length: {declared_len}\r\nconnection: close\r\n\r\n");
                let _ = stream.write_all(head.as_bytes()).await;
                let _ = stream.write_all(body.as_bytes()).await;
            }
        });
        (url, seen)
    }

    fn files(dir: &Path, url: &str, size: u64, sha256: &'static str) -> ModelFiles {
        let file = |name| ModelFile {
            name,
            url: url.to_string(),
            size,
            sha256,
        };
        ModelFiles {
            ready: dir.join("ready"),
            downloads: [file(TOKENIZER), file(DOWNLOADED)],
            prepare: |downloaded, model| {
                std::fs::copy(downloaded, model)?;
                Ok(())
            },
        }
    }

    fn names_in(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[tokio::test]
    async fn downloads_once_and_reuses_the_files() {
        let dir = tempfile::tempdir().unwrap();
        let (url, seen) = serve("hello", 5).await;
        let files = files(dir.path(), &url, 5, HELLO_SHA256);
        assert!(!files.are_present());
        files.ensure_present().await.unwrap();
        files.ensure_present().await.unwrap();
        assert!(files.are_present());
        assert_eq!(names_in(dir.path()), ["ready"]);
        assert_eq!(
            names_in(&dir.path().join("ready")),
            ["model.onnx", "tokenizer.json"]
        );
        assert_eq!(seen.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn a_changed_file_is_refused_and_removed() {
        let dir = tempfile::tempdir().unwrap();
        let (url, _) = serve("jello", 5).await;
        let files = files(dir.path(), &url, 5, HELLO_SHA256);
        let error = format!("{:#}", files.ensure_present().await.unwrap_err());
        assert!(error.contains("expected SHA-256"), "{error}");
        assert!(names_in(dir.path()).is_empty());
    }

    #[tokio::test]
    async fn an_interrupted_or_oversized_download_leaves_nothing_behind() {
        for (body, declared, wanted) in [("hel", 5, 5), ("hello", 5, 4)] {
            let dir = tempfile::tempdir().unwrap();
            let (url, _) = serve(body, declared).await;
            let files = files(dir.path(), &url, wanted, HELLO_SHA256);
            assert!(files.ensure_present().await.is_err());
            assert!(names_in(dir.path()).is_empty());
        }
    }

    #[tokio::test]
    async fn a_failed_preparation_is_not_ready_and_the_next_try_starts_clean() {
        let dir = tempfile::tempdir().unwrap();
        let (url, _) = serve("hello", 5).await;
        let mut files = files(dir.path(), &url, 5, HELLO_SHA256);
        let working = files.prepare;
        files.prepare = |_, _| bail!("no memory");
        assert!(files.ensure_present().await.is_err());
        assert!(names_in(dir.path()).is_empty());

        // Left behind by a program that was stopped halfway.
        std::fs::create_dir(dir.path().join("ready.unfinished")).unwrap();
        std::fs::write(dir.path().join("ready.unfinished/leftover"), "x").unwrap();
        assert!(!files.are_present());
        files.prepare = working;
        files.ensure_present().await.unwrap();
        assert_eq!(names_in(dir.path()), ["ready"]);
        assert_eq!(names_in(&dir.path().join("ready")).len(), 2);
    }

    #[tokio::test]
    async fn the_request_says_nothing_about_the_user() {
        let dir = tempfile::tempdir().unwrap();
        let (url, seen) = serve("hello", 5).await;
        files(dir.path(), &url, 5, HELLO_SHA256)
            .ensure_present()
            .await
            .unwrap();
        let requests = seen.lock().unwrap();
        let headers: Vec<_> = requests[0]
            .lines()
            .skip(1)
            .filter_map(|line| line.split_once(':'))
            .map(|(name, _)| name.to_ascii_lowercase())
            .collect();
        assert_eq!(headers, ["accept", "host"]);
    }
}
