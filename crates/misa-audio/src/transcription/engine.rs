use crate::core::engine::AudioTranscriptionEngine;
use crate::transcription::whisper::batch::{
    process_with_whisper, process_with_whisper_timed, TimedText,
};
use crate::transcription::whisper::model::{
    create_whisper_context_parameters, download_whisper_model, get_cached_whisper_model_path,
};
use crate::transcription::{TranscriptionOutput, VocabularyEntry};
use anyhow::{anyhow, Result};
use misa_core::Language;
use std::sync::{Arc, RwLock};
use tracing::{info, warn};
use whisper_rs::{WhisperContext, WhisperState};

/// The languages speech is written in. Every copy shares one list, so a change
/// reaches engines and sessions that already run, from the next clip on.
#[derive(Debug, Clone, Default)]
pub struct SpeechLanguages(Arc<RwLock<Vec<Language>>>);

impl SpeechLanguages {
    pub fn get(&self) -> Vec<Language> {
        self.0.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn set(&self, languages: Vec<Language>) {
        *self.0.write().unwrap_or_else(|e| e.into_inner()) = languages;
    }
}

impl From<Vec<Language>> for SpeechLanguages {
    fn from(languages: Vec<Language>) -> Self {
        Self(Arc::new(RwLock::new(languages)))
    }
}

/// Unified transcription engine that owns the runtime state for whatever backend is configured.
/// Only the selected model is loaded — no dummy Whisper downloads for non-Whisper engines.
#[derive(Clone)]
pub enum TranscriptionEngine {
    Whisper {
        context: Arc<WhisperContext>,
        config: Arc<AudioTranscriptionEngine>,
        languages: SpeechLanguages,
        vocabulary: Vec<VocabularyEntry>,
    },
    Disabled,
}

// A missing file means either a pending download or a failed one. Keep the
// claim only while the blocking task is alive, including during unwinding.
struct Download(Arc<AudioTranscriptionEngine>);
static DOWNLOADING: std::sync::Mutex<Vec<Arc<AudioTranscriptionEngine>>> = std::sync::Mutex::new(Vec::new());

impl Download {
    fn begin(model: Arc<AudioTranscriptionEngine>) -> Option<Self> {
        let mut active = DOWNLOADING.lock().unwrap_or_else(|e| e.into_inner());
        if active.contains(&model) { return None; }
        active.push(model.clone());
        Some(Self(model))
    }
}

impl Drop for Download {
    fn drop(&mut self) {
        DOWNLOADING.lock().unwrap_or_else(|e| e.into_inner()).retain(|model| model != &self.0);
    }
}

impl TranscriptionEngine {
    /// Factory that only loads the model needed for the configured engine.
    pub async fn new(
        config: Arc<AudioTranscriptionEngine>,
        languages: impl Into<SpeechLanguages>,
        vocabulary: Vec<VocabularyEntry>,
    ) -> Result<Self> {
        let languages = languages.into();
        match *config {
            AudioTranscriptionEngine::Disabled => {
                info!("transcription engine runtime: Disabled (no background STT)");
                Ok(Self::Disabled)
            }

            // All Whisper variants
            _ => {
                info!("transcription engine runtime: Whisper variant={}", *config);
                let quantized_path = match get_cached_whisper_model_path(&config) {
                    Some(path) => path,
                    None => {
                        warn!(
                            "whisper model is not available locally yet for {:?}; audio transcription disabled until download completes",
                            config
                        );
                        let Some(download) = Download::begin(config.clone()) else {
                            return Ok(Self::Disabled);
                        };
                        tokio::spawn(async move {
                            match tokio::task::spawn_blocking(move || {
                                let _claim = download;
                                download_whisper_model(config)
                            })
                            .await
                            {
                                Ok(Ok(path)) => {
                                    info!("whisper model downloaded in background: {:?}", path)
                                }
                                Ok(Err(error)) => {
                                    warn!("whisper background download failed: {}", error)
                                }
                                Err(join_error) => warn!(
                                    "whisper background download task panicked: {}",
                                    join_error
                                ),
                            }
                        });
                        return Ok(Self::Disabled);
                    }
                };

                info!("whisper model available: {:?}", quantized_path);

                let context_param = create_whisper_context_parameters(config.clone())?;

                info!("loading whisper model with GPU acceleration...");
                let context = tokio::task::spawn_blocking(move || {
                    WhisperContext::new_with_params(&quantized_path, context_param).map(Arc::new)
                })
                .await
                .map_err(|e| anyhow!("whisper model loading task panicked: {}", e))?
                .map_err(|e| anyhow!("failed to load whisper model: {}", e))?;

                info!("whisper model loaded successfully");
                // NOTE: do NOT call whisper_rs::install_logging_hooks() here.
                // It redirects ggml/whisper logs into Rust's tracing subscriber via
                // a global FFI callback. During app restart (process::exit), C++ static
                // destructors free Metal GPU resources and try to log via this hook —
                // but the tracing subscriber's thread-local storage is already torn down,
                // causing a double panic → abort. Without the hook, ggml logs go to
                // stderr harmlessly.

                Ok(Self::Whisper {
                    context,
                    config,
                    languages,
                    vocabulary,
                })
            }
        }
    }

    /// Create a per-thread transcription session.
    /// `TranscriptionSession` holds `WhisperState` which is `!Send`, so it must
    /// stay on the thread that created it.
    pub fn create_session(&self) -> Result<TranscriptionSession> {
        match self {
            Self::Whisper {
                context,
                config,
                languages,
                vocabulary,
            } => {
                let state = context
                    .create_state()
                    .map_err(|e| anyhow!("failed to create whisper state: {}", e))?;
                Ok(TranscriptionSession::Whisper {
                    state,
                    context: context.clone(),
                    config: config.clone(),
                    languages: languages.clone(),
                    vocabulary: vocabulary.clone(),
                })
            }
            Self::Disabled => Ok(TranscriptionSession::Disabled),
        }
    }

    /// Returns the `WhisperContext` if this is a Whisper engine (for backward compat).
    pub fn whisper_context(&self) -> Option<Arc<WhisperContext>> {
        match self {
            Self::Whisper { context, .. } => Some(context.clone()),
            _ => None,
        }
    }

    /// Returns the engine config variant.
    pub fn config(&self) -> AudioTranscriptionEngine {
        match self {
            Self::Whisper { config, .. } => (**config).clone(),
            Self::Disabled => AudioTranscriptionEngine::Disabled,
        }
    }
}

/// Per-thread transcription session. Holds `WhisperState` (which is `!Send`)
/// for Whisper variants, or shared model handles for other engines.
pub enum TranscriptionSession {
    Whisper {
        state: WhisperState,
        #[allow(dead_code)]
        context: Arc<WhisperContext>,
        config: Arc<AudioTranscriptionEngine>,
        languages: SpeechLanguages,
        vocabulary: Vec<VocabularyEntry>,
    },
    Disabled,
}

impl TranscriptionSession {
    pub async fn transcribe_detailed(&mut self, audio: &[f32]) -> Result<TranscriptionOutput> {
        self.transcribe(audio)
            .await
            .map(TranscriptionOutput::plain)
    }

    /// Transcribe audio samples into timed pieces of text, with vocabulary
    /// replacements applied to each piece.
    pub async fn transcribe_timed(
        &mut self,
        audio: &[f32],
        pieces: &[std::ops::Range<usize>],
    ) -> Result<Vec<TimedText>> {
        match self {
            Self::Disabled => Ok(Vec::new()),
            Self::Whisper {
                state,
                languages,
                vocabulary,
                ..
            } => {
                let mut parts =
                    process_with_whisper_timed(audio, pieces, languages.get(), state, vocabulary)
                        .await?;
                for part in &mut parts {
                    for entry in vocabulary.iter() {
                        if let Some(ref replacement) = entry.replacement {
                            part.text = part.text.replace(&entry.word, replacement);
                        }
                    }
                }
                Ok(parts)
            }
        }
    }

    /// Transcribe audio samples and apply vocabulary post-processing.
    pub async fn transcribe(&mut self, audio: &[f32]) -> Result<String> {
        let transcription = match self {
            Self::Disabled => Ok(String::new()),

            Self::Whisper {
                state,
                languages,
                vocabulary,
                ..
            } => process_with_whisper(audio, languages.get(), state, vocabulary).await,
        };

        // Post-processing: apply vocabulary replacements
        match transcription {
            Ok(mut text) => {
                let vocab = match self {
                    Self::Whisper { vocabulary, .. } => vocabulary,
                    Self::Disabled => return Ok(text),
                };
                for entry in vocab {
                    if let Some(ref replacement) = entry.replacement {
                        text = text.replace(&entry.word, replacement);
                    }
                }
                Ok(text)
            }
            err => err,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_download_can_start_again_only_after_the_first_attempt_ends() {
        let model = Arc::new(AudioTranscriptionEngine::WhisperTinyQuantized);
        let first = Download::begin(model.clone()).unwrap();
        assert!(Download::begin(model.clone()).is_none());
        drop(first);
        assert!(Download::begin(model).is_some());
    }

    #[test]
    fn a_language_change_reaches_copies_made_before_it() {
        let chosen = SpeechLanguages::from(vec![Language::English]);
        let in_running_session = chosen.clone();
        chosen.set(vec![Language::English, Language::Hindi]);
        assert_eq!(in_running_session.get(), [Language::English, Language::Hindi]);
    }
}
