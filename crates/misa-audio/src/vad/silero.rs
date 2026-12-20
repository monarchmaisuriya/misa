use anyhow;
use dirs;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use tracing::{debug, info, warn};
use vad_rs::{Vad, VadStatus};

use crate::vad::FRAME_HISTORY;

use super::{
    VadEngine, DOWNLOADING, LAST_DOWNLOAD_ERROR, MODEL_PATH, SILENCE_THRESHOLD, SPEECH_FRAME_THRESHOLD, SPEECH_THRESHOLD,
};

pub struct SileroVad {
    vad: Vad,
    prob_history: VecDeque<f32>,
    /// Per-call override for SPEECH_THRESHOLD. None = use default.
    speech_threshold_override: Option<f32>,
}

impl SileroVad {
    /// Pre-download the model file without initializing the VAD engine.
    /// Non-blocking: kicks off the download and returns immediately with an
    /// error if it isn't ready yet. Uses an atomic flag to prevent duplicate
    /// downloads. Intended for the production audio loop, which retries on
    /// every frame anyway.
    pub async fn ensure_model_downloaded() -> anyhow::Result<PathBuf> {
        Self::get_or_download_model().await
    }

    /// Wait until the model is available on disk, downloading if necessary.
    /// Unlike `ensure_model_downloaded`, this blocks until the file is ready
    /// — safe to call from parallel tests or anywhere that needs the model
    /// synchronously. Polls every 200ms while a download is in flight.
    pub async fn ensure_model_available() -> anyhow::Result<PathBuf> {
        loop {
            match Self::get_or_download_model().await {
                Ok(path) => return Ok(path),
                Err(e) => {
                    let msg = e.to_string();
                    // These two errors mean "a download is in flight, come
                    // back later". Any other error is fatal.
                    if msg.contains("download already in progress")
                        || msg.contains("not available yet")
                    {
                        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                        continue;
                    }
                    return Err(e);
                }
            }
        }
    }

    pub async fn new() -> anyhow::Result<Self> {
        debug!("Initializing SileroVad...");
        let model_path = Self::get_or_download_model().await?;
        debug!("SileroVad Model downloaded to: {:?}", model_path);
        let vad = Vad::new(model_path, 16000).map_err(|e| {
            debug!("SileroVad Error creating Vad: {}", e);
            anyhow::anyhow!("Vad creation error: {}", e)
        })?;
        debug!("SileroVad initialized successfully");
        Ok(Self {
            vad,
            prob_history: VecDeque::with_capacity(FRAME_HISTORY),
            speech_threshold_override: None,
        })
    }

    async fn get_or_download_model() -> anyhow::Result<PathBuf> {
        // Check in-memory cache
        {
            let cached = MODEL_PATH.lock().await;
            if let Some(path) = cached.as_ref() {
                return Ok(path.clone());
            }
        }

        let cache_dir = Self::get_cache_dir()?;
        // Use v5 model filename to differentiate from old cached model
        let path = cache_dir.join("silero_vad_v5.onnx");
        let tmp_path = cache_dir.join("silero_vad_v5.onnx.downloading");

        // Clean up incomplete downloads from previous interrupted runs
        if tmp_path.exists() {
            debug!("removing incomplete silero vad download: {:?}", tmp_path);
            let _ = tokio::fs::remove_file(&tmp_path).await;
        }

        if path.exists() {
            let mut cached = MODEL_PATH.lock().await;
            *cached = Some(path.clone());
            return Ok(path);
        }

        Self::take_failed_download()?;

        if DOWNLOADING
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err(anyhow::anyhow!(
                "silero vad model download already in progress"
            ));
        }

        tokio::spawn(async move {
            if let Err(e) = Self::download_model().await {
                warn!("error downloading silero vad model: {}", e);
                *LAST_DOWNLOAD_ERROR.lock().unwrap() = Some(e.to_string());
            }
            DOWNLOADING.store(false, Ordering::SeqCst);
        });

        Err(anyhow::anyhow!(
            "silero vad model not available yet; download started in background"
        ))
    }

    /// Returns the last background download's failure once, as a fatal error,
    /// so waiting callers stop. The next call after that starts a new download.
    fn take_failed_download() -> anyhow::Result<()> {
        match LAST_DOWNLOAD_ERROR.lock().unwrap().take() {
            Some(e) => Err(anyhow::anyhow!("silero vad model download failed: {}", e)),
            None => Ok(()),
        }
    }

    async fn download_model() -> anyhow::Result<()> {
        info!("downloading Silero VAD v5 model...");
        // Silero VAD v5: 3x faster, 6000+ languages, better accuracy
        // https://github.com/snakers4/silero-vad/discussions/471
        let url =
            "https://github.com/snakers4/silero-vad/raw/master/src/silero_vad/data/silero_vad.onnx";
        let response = reqwest::get(url).await?.error_for_status()?;
        let model_data = response.bytes().await?;
        check_model_fingerprint(&model_data)?;

        let cache_dir = Self::get_cache_dir()?;
        tokio::fs::create_dir_all(&cache_dir).await?;

        // Atomic write: download to temp file, then rename.
        // If process is killed mid-write, the temp file is cleaned up on next launch.
        let tmp_path = cache_dir.join("silero_vad_v5.onnx.downloading");
        let final_path = cache_dir.join("silero_vad_v5.onnx");

        let mut file = tokio::fs::File::create(&tmp_path).await?;
        tokio::io::AsyncWriteExt::write_all(&mut file, &model_data).await?;
        tokio::io::AsyncWriteExt::flush(&mut file).await?;
        drop(file);

        tokio::fs::rename(&tmp_path, &final_path).await?;
        info!(
            "Silero VAD v5 model downloaded and saved to: {:?}",
            final_path
        );

        Ok(())
    }

    fn get_cache_dir() -> anyhow::Result<PathBuf> {
        let proj_dirs =
            dirs::cache_dir().ok_or_else(|| anyhow::anyhow!("failed to get cache dir"))?;
        Ok(proj_dirs.join("misa").join("vad"))
    }

    fn effective_speech_threshold(&self) -> f32 {
        self.speech_threshold_override.unwrap_or(SPEECH_THRESHOLD)
    }

    fn update_status(&mut self, prob: f32) -> VadStatus {
        self.prob_history.push_back(prob);
        if self.prob_history.len() > FRAME_HISTORY {
            self.prob_history.pop_front();
        }

        let threshold = self.effective_speech_threshold();
        let speech_frames = self.prob_history.iter().filter(|&&p| p > threshold).count();
        let silence_frames = self
            .prob_history
            .iter()
            .filter(|&&p| p < SILENCE_THRESHOLD)
            .count();

        if speech_frames >= SPEECH_FRAME_THRESHOLD {
            VadStatus::Speech
        } else if silence_frames > self.prob_history.len() / 2 {
            VadStatus::Silence
        } else {
            VadStatus::Unknown
        }
    }
}

impl VadEngine for SileroVad {
    fn is_voice_segment(&mut self, audio_chunk: &[f32]) -> anyhow::Result<bool> {
        // Silero VAD v5 requires fixed 512 samples for 16kHz (~32ms)
        const CHUNK_SIZE: usize = 512;

        let threshold = self.effective_speech_threshold();

        let mut chunk_data: Vec<f32> = audio_chunk.to_vec();
        chunk_data.resize(CHUNK_SIZE, 0.0);

        let result = self.vad.compute(&chunk_data).map_err(|e| {
            debug!("SileroVad Error computing VAD: {}", e);
            anyhow::anyhow!("Vad compute error: {}", e)
        })?;

        let status = self.update_status(result.prob);

        Ok(status == VadStatus::Speech && result.prob > threshold)
    }

    fn audio_type(&mut self, audio_chunk: &[f32]) -> anyhow::Result<VadStatus> {
        // Silero VAD v5 requires fixed 512 samples for 16kHz (~32ms)
        const CHUNK_SIZE: usize = 512;

        let threshold = self.effective_speech_threshold();

        let mut chunk_data: Vec<f32> = audio_chunk.to_vec();
        chunk_data.resize(CHUNK_SIZE, 0.0);

        let result = self.vad.compute(&chunk_data).map_err(|e| {
            debug!("SileroVad Error computing VAD: {}", e);
            anyhow::anyhow!("Vad compute error: {}", e)
        })?;

        let status = self.update_status(result.prob);

        if status == VadStatus::Speech && result.prob > threshold {
            return Ok(VadStatus::Speech);
        }

        match status {
            VadStatus::Unknown => Ok(VadStatus::Unknown),
            _ => Ok(VadStatus::Silence),
        }
    }

    fn set_speech_threshold(&mut self, threshold: Option<f32>) {
        self.speech_threshold_override = threshold;
    }
}

/// SHA-256 of the Silero VAD v5 model misa was tested with. The download URL
/// follows the upstream default branch, so a changed or wrong file (an error
/// page, say) is refused here instead of being saved as the model.
const SILERO_V5_SHA256: &str = "f6f4407b41e05e277e7f5cfd9b9ae957b1dfe763c6076a934734c0b448e09b31";

fn check_model_fingerprint(data: &[u8]) -> anyhow::Result<()> {
    use sha2::{Digest, Sha256};
    let got: String = Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect();
    if got != SILERO_V5_SHA256 {
        anyhow::bail!("silero vad model has sha256 {got}, expected {SILERO_V5_SHA256}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_download_is_reported_once_then_cleared() {
        *LAST_DOWNLOAD_ERROR.lock().unwrap() = Some("offline".to_string());
        let err = SileroVad::take_failed_download().unwrap_err().to_string();
        assert!(err.contains("download failed: offline"), "{err}");
        // Must not match the "come back later" messages, or waiters loop forever.
        assert!(!err.contains("not available yet") && !err.contains("already in progress"));
        assert!(SileroVad::take_failed_download().is_ok());
    }

    #[test]
    fn a_file_with_the_wrong_fingerprint_is_refused() {
        let err = check_model_fingerprint(b"<html>404</html>").unwrap_err().to_string();
        assert!(err.contains("expected f6f4407b"), "{err}");
    }
}
