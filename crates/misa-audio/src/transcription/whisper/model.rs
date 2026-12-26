use crate::core::engine::AudioTranscriptionEngine;
use anyhow::{anyhow, Result};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use indicatif::{ProgressBar, ProgressStyle};
use tracing::{debug, info};
use whisper_rs::WhisperContextParameters;

fn whisper_model_filename(engine: &AudioTranscriptionEngine) -> &'static str {
    match *engine {
        AudioTranscriptionEngine::WhisperLargeV3Turbo => "ggml-large-v3-turbo.bin",
        AudioTranscriptionEngine::WhisperTiny => "ggml-tiny.bin",
        AudioTranscriptionEngine::WhisperTinyQuantized => "ggml-tiny-q8_0.bin",
        AudioTranscriptionEngine::WhisperLargeV3 => "ggml-large-v3.bin",
        AudioTranscriptionEngine::WhisperLargeV3Quantized => "ggml-large-v3-q5_0.bin",
        // Only called for Whisper variants now — non-Whisper engines never reach here.
        _ => "ggml-large-v3-turbo-q8_0.bin",
    }
}

const WHISPER_REPO: &str = "ggerganov/whisper.cpp";
const WHISPER_REVISION: &str = "main";

/// The whisper models' folder in the Hugging Face cache, laid out as the
/// Hub's own tools lay it out, so a model fetched earlier is found again.
fn hugging_face_home() -> Result<PathBuf> {
    match std::env::var_os("HF_HOME") {
        Some(home) => Ok(PathBuf::from(home)),
        None => Ok(dirs::home_dir()
            .ok_or_else(|| anyhow!("no home folder for the model cache"))?
            .join(".cache")
            .join("huggingface")),
    }
}

fn whisper_repo_cache(home: &Path) -> PathBuf {
    home.join("hub").join("models--ggerganov--whisper.cpp")
}

/// The token `huggingface-cli login` saves, sent so a signed-in user
/// downloads with their own account's limits.
fn saved_token(home: &Path) -> Option<String> {
    let token = std::fs::read_to_string(home.join("token")).ok()?;
    let token = token.trim();
    (!token.is_empty()).then(|| token.to_string())
}

/// The bar shows only when the output is a terminal.
fn download_progress(filename: &str, size: u64) -> ProgressBar {
    let progress = ProgressBar::new(size);
    progress.set_style(
        ProgressStyle::with_template(
            "{msg} [{elapsed_precise}] [{wide_bar}] {bytes}/{total_bytes} {bytes_per_sec} ({eta})",
        )
        .expect("the progress template is valid"),
    );
    let start = filename.len().saturating_sub(30);
    let prefix = if start > 0 { ".." } else { "" };
    progress.set_message(format!("{prefix}{}", &filename[start..]));
    progress
}

fn cached_file(repo_cache: &Path, filename: &str) -> Option<PathBuf> {
    let commit = std::fs::read_to_string(repo_cache.join("refs").join(WHISPER_REVISION)).ok()?;
    if !valid_revision(commit.trim()) { return None; }
    let path = repo_cache.join("snapshots").join(commit.trim()).join(filename);
    path.exists().then_some(path)
}

fn valid_revision(revision: &str) -> bool {
    !revision.is_empty() && revision.bytes().all(|byte| byte.is_ascii_hexdigit())
}

// The Hub cache also holds other programs' files. A receipt identifies only
// our own completed file, even after a different file replaces it by name.
#[cfg(unix)]
fn identity(meta: &std::fs::Metadata) -> String {
    use std::os::unix::fs::MetadataExt;
    format!("misa {} {} {} {} {}", meta.dev(), meta.ino(), meta.len(), meta.mtime(), meta.mtime_nsec())
}

#[cfg(unix)]
fn owned_download(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let receipt = path.with_extension("bin.misa");
    let Ok(meta) = path.symlink_metadata() else { return false };
    meta.is_file() && meta.nlink() == 1
        && path.ancestors().skip(1).all(|p| p.symlink_metadata().is_ok_and(|m| m.is_dir()))
        && receipt.symlink_metadata().is_ok_and(|m| m.is_file() && m.nlink() == 1 && m.len() < 256)
        && std::fs::read_to_string(receipt).is_ok_and(|value| value == identity(&meta))
}

#[cfg(not(unix))]
fn owned_download(_: &Path) -> bool { false }

fn remove_download(path: &Path) -> Result<()> {
    if !owned_download(path) {
        return Err(anyhow!("Misa can only delete its own unshared downloads."));
    }
    std::fs::remove_file(path)?;
    std::fs::remove_file(path.with_extension("bin.misa"))?;
    Ok(())
}

pub fn managed_download(engine: &AudioTranscriptionEngine) -> bool {
    *engine != AudioTranscriptionEngine::Disabled && get_cached_whisper_model_path(engine).is_some_and(|path| owned_download(&path))
}

pub fn delete_download(engine: &AudioTranscriptionEngine) -> Result<()> {
    if *engine == AudioTranscriptionEngine::Disabled {
        return Err(anyhow!("Speech is disabled."));
    }
    let path = get_cached_whisper_model_path(engine).ok_or_else(|| anyhow!("This model is no longer on this Mac."))?;
    remove_download(&path)
}

/// The Hub names the commit and the file size only on its first answer, a
/// redirect to where the file is stored, so redirects are followed by hand.
async fn download_into(
    repo_cache: &Path,
    endpoint: &str,
    token: Option<&str>,
    filename: &str,
    report: impl Fn(u64, u64),
) -> Result<PathBuf> {
    let url = format!("{endpoint}/{WHISPER_REPO}/resolve/{WHISPER_REVISION}/{filename}");
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .read_timeout(std::time::Duration::from_secs(60))
        .build()?;
    let mut request = client.get(&url);
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    let first = request.send().await?;
    let header = |name: &str| {
        first
            .headers()
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string)
            .ok_or_else(|| anyhow!("{url} answered {} without {name}", first.status()))
    };
    let commit = header("x-repo-commit")?;
    if !valid_revision(&commit) { return Err(anyhow!("Unexpected model revision.")); }
    let size: u64 = header("x-linked-size")?.parse()?;
    let location = reqwest::Url::parse(&url)?.join(&header("location")?)?;

    let dir = repo_cache.join("snapshots").join(&commit);
    std::fs::create_dir_all(&dir)?;
    report(0, size);
    let mut response = reqwest::Client::builder()
        .read_timeout(std::time::Duration::from_secs(60))
        .build()?
        .get(location)
        .send().await?
        .error_for_status()?;
    // Cancellation drops the future. Only a complete file enters the cache.
    let partial = tempfile::NamedTempFile::new_in(&dir)?;
    let mut file = tokio::fs::File::from_std(partial.reopen()?);
    let progress = download_progress(filename, size);
    let mut written = 0;
    while let Some(chunk) = response.chunk().await? {
        use tokio::io::AsyncWriteExt;
        file.write_all(&chunk).await?;
        written += chunk.len() as u64;
        progress.set_position(written);
        report(written, size);
    }
    progress.finish();
    file.sync_all().await?;
    if written != size || size == 0 {
        return Err(anyhow!("{filename}: got {written} of {size} bytes"));
    }
    let path = dir.join(filename);
    let _published = partial.persist_noclobber(&path)?;
    #[cfg(unix)]
    {
        use std::io::Write;
        let mut receipt = tempfile::NamedTempFile::new_in(&dir)?;
        receipt.write_all(identity(&_published.metadata()?).as_bytes())?;
        if let Err(error) = receipt.persist_noclobber(path.with_extension("bin.misa")) {
            tracing::warn!("Cannot mark {filename} as a Misa download: {}", error.error);
        }
    }
    std::fs::create_dir_all(repo_cache.join("refs"))?;
    let mut revision = tempfile::NamedTempFile::new_in(repo_cache.join("refs"))?;
    std::io::Write::write_all(&mut revision, commit.as_bytes())?;
    revision.persist(repo_cache.join("refs").join(WHISPER_REVISION))?;
    Ok(path)
}

pub(crate) async fn download_whisper_model(engine: &AudioTranscriptionEngine, report: impl Fn(u64, u64)) -> Result<PathBuf> {
    let model_name = whisper_model_filename(engine);
    let home = hugging_face_home()?;
    let repo_cache = whisper_repo_cache(&home);
    if let Some(model_path) = cached_file(&repo_cache, model_name) {
        debug!("model found at {:?}", model_path);
        return Ok(model_path);
    }
    info!("downloading model {:?}", model_name);
    let token = saved_token(&home);
    let model = download_into(
        &repo_cache,
        "https://huggingface.co",
        token.as_deref(),
        model_name,
        report,
    ).await?;
    info!("model downloaded {}", model_name);
    Ok(model)
}

pub fn get_cached_whisper_model_path(engine: &AudioTranscriptionEngine) -> Option<PathBuf> {
    cached_whisper_model_in(&hugging_face_home().ok()?, engine)
}

/// The engine's model file under the Hugging Face home `hf_home`, when it
/// has been downloaded there.
pub fn cached_whisper_model_in(hf_home: &Path, engine: &AudioTranscriptionEngine) -> Option<PathBuf> {
    cached_file(&whisper_repo_cache(hf_home), whisper_model_filename(engine))
}

pub fn create_whisper_context_parameters<'a>(
    _engine: Arc<AudioTranscriptionEngine>,
) -> Result<WhisperContextParameters<'a>> {
    let mut context_param = WhisperContextParameters::default();

    // Explicitly enable GPU acceleration (Vulkan on Windows, Metal on macOS).
    // The whisper-rs default only enables GPU when built with the `_gpu` feature,
    // but we always want to try GPU if the runtime supports it.
    context_param.use_gpu(true);
    #[cfg(target_os = "macos")]
    super::quit::skip_library_cleanup_at_exit();
    info!("whisper context: gpu acceleration enabled (Metal on macOS, Vulkan on Windows)");

    // NOTE: keep DTW disabled to avoid whisper.cpp median_filter asserts on short inputs
    // (WHISPER_ASSERT filter_width < a->ne[2]). Token-level timestamps are optional for us
    // and DTW can be re-enabled after the upstream issue is addressed.
    context_param.dtw_parameters.mode = whisper_rs::DtwMode::None;

    Ok(context_param)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    /// Answers like the Hub: a redirect that names the commit and size, then the file.
    /// The receiver gets the Authorization header of the first request.
    fn serve_like_the_hub(
        body: &'static [u8],
        size: usize,
    ) -> (String, std::sync::mpsc::Receiver<Option<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for stream in listener.incoming().take(2) {
                let mut stream = stream.unwrap();
                let mut request_line = String::new();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                reader.read_line(&mut request_line).unwrap();
                let mut authorization = None;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if line == "\r\n" || line.is_empty() {
                        break;
                    }
                    if let Some((name, value)) = line.split_once(':') {
                        if name.eq_ignore_ascii_case("authorization") {
                            authorization = Some(value.trim().to_string());
                        }
                    }
                }
                if request_line.contains("/resolve/") {
                    let _ = sender.send(authorization);
                }
                let reply = if request_line.contains("/resolve/") {
                    format!("HTTP/1.1 302 Found\r\nlocation: /blob\r\nx-repo-commit: abc123\r\nx-linked-size: {size}\r\ncontent-length: 0\r\n\r\n").into_bytes()
                } else {
                    let mut reply = format!("HTTP/1.1 200 OK\r\ncontent-length: {}\r\n\r\n", body.len()).into_bytes();
                    reply.extend_from_slice(body);
                    reply
                };
                stream.write_all(&reply).unwrap();
            }
        });
        (address, receiver)
    }

    #[test]
    fn only_an_engine_whose_file_is_cached_is_found() {
        let home = std::env::temp_dir().join(format!("hf-token-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let repo = whisper_repo_cache(&home);
        std::fs::create_dir_all(repo.join("refs")).unwrap();
        std::fs::write(repo.join("refs").join(WHISPER_REVISION), "abc123\n").unwrap();
        std::fs::create_dir_all(repo.join("snapshots/abc123")).unwrap();
        std::fs::write(repo.join("snapshots/abc123/ggml-tiny.bin"), b"model").unwrap();

        let tiny = cached_whisper_model_in(&home, &AudioTranscriptionEngine::WhisperTiny);
        let large = cached_whisper_model_in(&home, &AudioTranscriptionEngine::WhisperLargeV3);
        let _ = std::fs::remove_dir_all(&home);

        assert_eq!(tiny, Some(repo.join("snapshots/abc123/ggml-tiny.bin")));
        assert_eq!(large, None);
    }

    #[tokio::test]
    async fn a_downloaded_model_is_found_in_the_cache_afterwards() {
        let cache = std::env::temp_dir().join(format!("whisper-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&cache);
        let (endpoint, _) = serve_like_the_hub(b"model", 5);

        let path = download_into(&cache, &endpoint, None, "ggml-tiny.bin", |_, _| {}).await.unwrap();
        let found = cached_file(&cache, "ggml-tiny.bin");
        let body = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_dir_all(&cache);

        assert_eq!(path, cache.join("snapshots/abc123/ggml-tiny.bin"));
        assert_eq!(found, Some(path));
        assert_eq!(body, b"model");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn deletion_requires_an_unshared_file_downloaded_by_misa() {
        use std::os::unix::fs::symlink;
        let cache = tempfile::tempdir().unwrap();
        let (endpoint, _) = serve_like_the_hub(b"model", 5);
        let path = download_into(&cache.path().canonicalize().unwrap(), &endpoint, None, "ggml-tiny.bin", |_, _| {}).await.unwrap();
        let foreign = path.with_file_name("ggml-large-v3.bin");
        std::fs::write(&foreign, b"other").unwrap();
        assert!(remove_download(&foreign).is_err());
        let shared = cache.path().join("shared");
        std::fs::hard_link(&path, &shared).unwrap();
        assert!(remove_download(&path).is_err());
        std::fs::remove_file(shared).unwrap();
        let hidden = cache.path().join("original");
        std::fs::rename(&path, &hidden).unwrap();
        symlink(&foreign, &path).unwrap();
        assert!(remove_download(&path).is_err());
        std::fs::remove_file(&path).unwrap();
        std::fs::write(&path, b"other").unwrap();
        assert!(remove_download(&path).is_err());
        std::fs::rename(hidden, &path).unwrap();
        remove_download(&path).unwrap();
        assert!(!path.exists());
        assert_eq!(std::fs::read(foreign).unwrap(), b"other");
    }

    #[tokio::test]
    async fn a_short_download_is_refused_and_not_cached() {
        let cache = std::env::temp_dir().join(format!("whisper-short-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&cache);
        let (endpoint, _) = serve_like_the_hub(b"mod", 5);

        let result = download_into(&cache, &endpoint, None, "ggml-tiny.bin", |_, _| {}).await;
        let found = cached_file(&cache, "ggml-tiny.bin");
        let _ = std::fs::remove_dir_all(&cache);

        assert!(result.is_err());
        assert_eq!(found, None);
    }

    #[tokio::test]
    async fn a_saved_token_is_sent_with_the_download() {
        let home = std::env::temp_dir().join(format!("hf-home-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("token"), "hf_example\n").unwrap();
        let (endpoint, authorization) = serve_like_the_hub(b"model", 5);

        let token = saved_token(&home);
        let result = download_into(&whisper_repo_cache(&home), &endpoint, token.as_deref(), "ggml-tiny.bin", |_, _| {}).await;
        let _ = std::fs::remove_dir_all(&home);

        assert!(result.is_ok());
        assert_eq!(authorization.recv().unwrap().as_deref(), Some("Bearer hf_example"));
    }
}
