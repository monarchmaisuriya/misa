use anyhow::{anyhow, Result};
use dashmap::DashMap;
use futures::FutureExt;
use std::{
    collections::HashSet,
    panic::AssertUnwindSafe,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        Arc,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    sync::{broadcast, Mutex, RwLock},
    task::JoinHandle,
};
use tracing::{debug, error, info, warn};
use whisper_rs::WhisperContext;

use misa_db::DatabaseManager;

use super::{start_device_monitor, stop_device_monitor, AudioManagerOptions, TranscriptionMode};
use crate::{
    core::{
        device::{parse_audio_device, AudioDevice},
        engine::AudioTranscriptionEngine,
        record_and_transcribe_with_live_tap,
    },
    device::device_manager::DeviceManager,
    meeting_detector::MeetingDetector,
    meeting_streaming::{start_meeting_streaming_loop, MeetingAudioTap},
    metrics::AudioPipelineMetrics,
    segmentation::segmentation_manager::SegmentationManager,
    transcription::{
        engine::TranscriptionEngine,
        handle_new_transcript,
        next_message,
        stt::{process_audio_input, SAMPLE_RATE},
        whisper::model::get_cached_whisper_model_path,
    },
    utils::{
        audio::resample,
        ffmpeg::{get_new_file_path_with_timestamp, write_audio_to_file},
    },
    vad::{silero::SileroVad, webrtc::WebRtcVad, VadEngine, VadEngineEnum},
    AudioInput, TranscriptionResult,
};

use misa_time::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Rate-limiter for the "Error processing audio" log.
///
/// Why: when the ONNX segmentation/embedding model file is missing or
/// corrupt, every audio chunk fails with the same error — one user hit
/// 583 events from the model-missing error alone.
/// Logging an error on every chunk is noise; once every 5 minutes is
/// enough to see the problem. Below-threshold hits still go to debug!().
///
/// A single shared timestamp is intentional: the error class doesn't
/// matter for rate-limiting purposes — we just want to stop flooding
/// the log during a sustained failure.
static LAST_AUDIO_PROCESS_ERROR_EPOCH_SECS: AtomicU64 = AtomicU64::new(0);
const AUDIO_PROCESS_ERROR_LOG_INTERVAL_SECS: u64 = 300;

fn log_audio_process_error(e: &anyhow::Error) {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let last = LAST_AUDIO_PROCESS_ERROR_EPOCH_SECS.load(Ordering::Relaxed);
    if now.saturating_sub(last) >= AUDIO_PROCESS_ERROR_LOG_INTERVAL_SECS {
        LAST_AUDIO_PROCESS_ERROR_EPOCH_SECS.store(now, Ordering::Relaxed);
        error!("Error processing audio: {:?}", e);
    } else {
        debug!("Error processing audio (rate-limited): {:?}", e);
    }
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub enum AudioManagerStatus {
    Running,
    Paused,
    Stopped,
}

/// Meeting event data for calendar-assisted speaker diarization.
/// Mirrors the MeetingEvent struct from misa-events for deserialization.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct MeetingEventData {
    app: String,
    timestamp: DateTime<Utc>,
    #[serde(default)]
    calendar_title: Option<String>,
    #[serde(default)]
    calendar_attendees: Option<Vec<String>>,
}

type RecordingHandlesMap = DashMap<AudioDevice, Arc<Mutex<JoinHandle<Result<()>>>>>;
const MEETING_AUDIO_FRAME_BUFFER: usize = 512;

#[derive(Clone)]
pub struct AudioManager {
    options: Arc<RwLock<AudioManagerOptions>>,
    device_manager: Arc<DeviceManager>,
    segmentation_manager: Arc<SegmentationManager>,
    status: Arc<RwLock<AudioManagerStatus>>,
    db: Arc<DatabaseManager>,
    vad_engine: Arc<Mutex<Box<dyn VadEngine + Send>>>,
    recording_handles: Arc<RecordingHandlesMap>,
    recording_sender: Arc<crossbeam::channel::Sender<AudioInput>>,
    recording_receiver: Arc<crossbeam::channel::Receiver<AudioInput>>,
    transcription_receiver: Arc<crossbeam::channel::Receiver<TranscriptionResult>>,
    transcription_sender: Arc<crossbeam::channel::Sender<TranscriptionResult>>,
    transcription_receiver_handle: Arc<RwLock<Option<JoinHandle<()>>>>,
    meeting_streaming_handle: Arc<RwLock<Option<JoinHandle<()>>>>,
    recording_receiver_handle: Arc<RwLock<Option<JoinHandle<()>>>>,
    pub metrics: Arc<AudioPipelineMetrics>,
    meeting_detector: Arc<RwLock<Option<Arc<MeetingDetector>>>>,
    meeting_audio_tap: MeetingAudioTap,
    /// Whether transcription is currently paused (legacy, always false — deferral removed).
    pub transcription_paused: Arc<AtomicBool>,
    /// Optional callback invoked after each audio transcription DB insert.
    /// Used by the hot frame cache to receive live audio updates.
    on_transcription_insert: Option<crate::transcription::AudioInsertCallback>,
    /// Unified transcription engine. Set after model loading in start_audio_receiver_handler.
    engine: Arc<RwLock<Option<TranscriptionEngine>>>,
    /// Handle to the reconciliation background task so we can abort it on shutdown.
    reconciliation_handle: Arc<RwLock<Option<JoinHandle<()>>>>,
    /// Output devices temporarily stopped due to DRM content detection.
    /// Stored so they can be restarted when DRM clears.
    drm_stopped_devices: Arc<RwLock<Vec<AudioDevice>>>,
    /// Devices explicitly disabled by the user via the API/UI.
    /// The device monitor must never auto-start devices in this set.
    /// Cleared on global start/stop but preserved across reconnects.
    user_disabled_devices: Arc<RwLock<HashSet<String>>>,
    /// Audio clips being written to disk and the database right now.
    /// Stopping waits for them, so a clip never ends up without its row.
    saves_in_progress: Arc<AtomicUsize>,
    /// Microphone sound kept in memory while another app uses the microphone
    /// and audio is stopped.
    pre_roll: Arc<crate::core::pre_roll::PreRoll>,
    /// Pre-roll sound taken at start, waiting for the microphone's recorder.
    pending_pre_roll: Arc<std::sync::Mutex<Option<crate::core::pre_roll::PreRollSamples>>>,
    /// Shared by every copy: stops all audio work when the last copy is dropped.
    _stop_when_unused: Arc<StopWhenUnused>,
}

/// Copies of `AudioManager` share their background tasks, so one copy going
/// away must not stop them. This is dropped once, with the last copy.
struct StopWhenUnused {
    device_manager: Arc<DeviceManager>,
    recording_handles: Arc<RecordingHandlesMap>,
    recording_receiver_handle: Arc<RwLock<Option<JoinHandle<()>>>>,
    transcription_receiver_handle: Arc<RwLock<Option<JoinHandle<()>>>>,
    reconciliation_handle: Arc<RwLock<Option<JoinHandle<()>>>>,
}

/// Time between two passes of the background transcription worker, and before the first.
const SWEEP_INTERVAL: Duration = Duration::from_secs(120);

/// Transcribes saved audio that has no transcript yet, outside calls.
struct TranscriptionSweep {
    db: Arc<DatabaseManager>,
    engine: Arc<RwLock<Option<TranscriptionEngine>>>,
    on_insert: Option<crate::transcription::AudioInsertCallback>,
    options: Arc<RwLock<AudioManagerOptions>>,
    segmentation_manager: Arc<SegmentationManager>,
    metrics: Arc<AudioPipelineMetrics>,
    meeting_detector: Arc<RwLock<Option<Arc<MeetingDetector>>>>,
}

impl TranscriptionSweep {
    async fn run(self) {
        loop {
            tokio::time::sleep(SWEEP_INTERVAL).await;
            // Contain a panic inside a sweep so it cannot kill this long-lived
            // worker. The sweep stays on this task, so shutdown still cancels
            // an in-flight sweep at its next await. The locks it holds are
            // tokio::sync locks, which do not poison.
            if let Err(panic) = AssertUnwindSafe(self.sweep_once()).catch_unwind().await {
                let reason = panic
                    .downcast_ref::<&str>()
                    .copied()
                    .or_else(|| panic.downcast_ref::<String>().map(String::as_str))
                    .unwrap_or("unknown cause");
                error!(
                    "reconciliation: sweep panicked, worker continues: {}",
                    reason
                );
            }
        }
    }

    async fn sweep_once(&self) {
        let detector = self.meeting_detector.read().await.clone();
        if let Some(detector) = detector {
            detector.check_grace_period().await;
            if detector.is_in_audio_session() {
                debug!("reconciliation: skipping background sweep during active audio session");
                return;
            }
        }

        let settings = self.options.read().await;
        let options = &*settings;
        if options.transcription_mode != TranscriptionMode::Batch
            || *options.transcription_engine == AudioTranscriptionEngine::Disabled
            || !super::reconciliation::has_untranscribed(&self.db).await
        {
            return;
        }
        // Only a new capture retries failed downloads. A periodic sweep must
        // not repeatedly download an unavailable model.
        if matches!(*self.engine.read().await, Some(TranscriptionEngine::Disabled))
            && get_cached_whisper_model_path(&options.transcription_engine).is_none()
        {
            return;
        }
        let engine = match load_engine(&self.engine, options).await {
            Ok(TranscriptionEngine::Disabled) => return,
            Ok(engine) => engine,
            Err(e) => {
                warn!("reconciliation: the speech model could not be loaded: {}", e);
                return;
            }
        };
        let options = options.clone();
        drop(settings);

        let count = super::reconciliation::reconcile_untranscribed(
            &self.db,
            &engine,
            self.on_insert.as_ref(),
            options.transcription_engine.clone(),
            Some(self.segmentation_manager.clone()),
            options.output_path.as_deref(),
            Some(self.metrics.clone()),
        )
        .await;
        if count > 0 {
            info!("reconciliation: transcribed {} orphaned chunks", count);
        }
    }

}

fn check_speech(options: &AudioManagerOptions) -> Result<()> {
    if *options.transcription_engine == AudioTranscriptionEngine::Disabled {
        return Err(anyhow!("Speech is disabled. Choose a speech model in Settings."));
    }
    if get_cached_whisper_model_path(&options.transcription_engine).is_none() {
        return Err(anyhow!("Download the speech model in Settings before dictating."));
    }
    Ok(())
}

// All callers hold the options read lock until the shared model is published.
// Each transcription still creates its own thread-local session.
async fn load_engine(slot: &RwLock<Option<TranscriptionEngine>>, options: &AudioManagerOptions) -> Result<TranscriptionEngine> {
    let mut current = slot.write().await;
    if let Some(engine) = current.as_ref() {
        if engine.config() != AudioTranscriptionEngine::Disabled
            || *options.transcription_engine == AudioTranscriptionEngine::Disabled
        {
            return Ok(engine.clone());
        }
    }
    let engine = TranscriptionEngine::new(
        options.transcription_engine.clone(),
        options.languages.clone(),
        options.vocabulary.clone(),
    ).await?;
    *current = Some(engine.clone());
    Ok(engine)
}

/// Counts one clip as being saved until dropped.
struct SaveInProgress(Arc<AtomicUsize>);

impl SaveInProgress {
    fn new(counter: &Arc<AtomicUsize>) -> Self {
        counter.fetch_add(1, Ordering::SeqCst);
        Self(counter.clone())
    }
}

impl Drop for SaveInProgress {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Writes one clip to disk and adds its database row. Returns the file path.
async fn save_audio_clip(
    audio: AudioInput,
    out: PathBuf,
    db: Arc<DatabaseManager>,
) -> Option<String> {
    let resampled = if audio.sample_rate != SAMPLE_RATE {
        match resample(audio.data.as_ref(), audio.sample_rate, SAMPLE_RATE) {
            Ok(r) => r,
            Err(e) => {
                error!("failed to resample for early persist: {:?}", e);
                audio.data.as_ref().to_vec()
            }
        }
    } else {
        audio.data.as_ref().to_vec()
    };
    let capture_dt = misa_time::DateTime::from_timestamp(audio.capture_timestamp as i64, 0);
    let path = get_new_file_path_with_timestamp(&audio.device.to_string(), &out, capture_dt);
    let path_buf = PathBuf::from(&path);
    let write_result = tokio::task::spawn_blocking(move || {
        write_audio_to_file(&resampled, SAMPLE_RATE, &path_buf, false)
    })
    .await;

    match write_result {
        Ok(Ok(())) => {
            debug!("audio persisted to disk: {}", path);
            // Insert into DB immediately so retranscribe can find this audio
            // even if transcription is deferred. No transcription yet — just the chunk.
            // Use the original capture timestamp so audio appears at the correct
            // position on the timeline, not when processing happened.
            // Retry DB insertion with backoff to survive transient pool saturation.
            // Without this, audio files are written to disk but orphaned from the DB,
            // causing silent data loss on the timeline.
            let mut inserted = false;
            for retry in 0..3u32 {
                match db.insert_audio_chunk(&path, capture_dt).await {
                    Ok(_) => {
                        inserted = true;
                        break;
                    }
                    Err(e) => {
                        warn!(
                            "failed to insert audio chunk into db (attempt {}/3): {:?}",
                            retry + 1,
                            e
                        );
                        if retry < 2 {
                            tokio::time::sleep(std::time::Duration::from_millis(
                                500 * (retry as u64 + 1),
                            ))
                            .await;
                        }
                    }
                }
            }
            if !inserted {
                // path is a structured field so log aggregation groups the
                // issue across different devices; otherwise every
                // device name creates a new issue.
                error!(
                    audio_chunk_path = %path,
                    "audio chunk DB insert failed after 3 retries, data may be missing from timeline"
                );
            }
            Some(path)
        }
        Ok(Err(e)) => {
            error!("failed to persist audio before deferral: {:?}", e);
            None
        }
        Err(e) => {
            error!("audio persistence worker failed: {}", e);
            None
        }
    }
}

/// Result of checking / restarting the two central handler tasks.
/// The output devices to start again once protected content is gone. None when
/// audio was stopped in the meantime (paused, or the call ended): the next
/// `start` opens every device itself.
fn devices_to_restart(stopped: Vec<AudioDevice>, status: AudioManagerStatus) -> Vec<AudioDevice> {
    if status == AudioManagerStatus::Running {
        stopped
    } else {
        Vec::new()
    }
}

#[derive(Debug, Default)]
pub struct CentralHandlerRestartResult {
    pub recording_restarted: bool,
    pub transcription_restarted: bool,
    pub recording_error: Option<String>,
    pub transcription_error: Option<String>,
}

impl AudioManager {
    pub async fn new(options: AudioManagerOptions, db: Arc<DatabaseManager>) -> Result<Self> {
        let device_manager = DeviceManager::new(
            options.experimental_coreaudio_system_audio,
            options.windows_input_aec_enabled,
            options.macos_input_vpio_enabled,
        )
        .await?;
        if options.windows_input_aec_enabled {
            info!("misa-audio: Windows WASAPI microphone AEC enabled in settings");
        }
        if options.macos_input_vpio_enabled {
            info!(
                "misa-audio: macOS VoiceProcessingIO (AEC) enabled in settings (default input only)"
            );
        }
        let pre_roll = Arc::new(crate::core::pre_roll::PreRoll::new(
            options.experimental_coreaudio_system_audio,
            options.windows_input_aec_enabled,
            options.macos_input_vpio_enabled,
        ));
        let segmentation_manager = Arc::new(SegmentationManager::new(options.is_disabled).await?);
        let status = RwLock::new(AudioManagerStatus::Stopped);
        let vad_engine: Arc<Mutex<Box<dyn VadEngine + Send>>> = if options.is_disabled {
            Arc::new(Mutex::new(Box::new(WebRtcVad::new())))
        } else {
            match options.vad_engine {
                VadEngineEnum::Silero => match SileroVad::new().await {
                    Ok(vad) => Arc::new(Mutex::new(Box::new(vad))),
                    Err(e) => {
                        warn!("silero vad unavailable, falling back to webrtc: {}", e);
                        Arc::new(Mutex::new(Box::new(WebRtcVad::new())))
                    }
                },
                VadEngineEnum::WebRtc => Arc::new(Mutex::new(Box::new(WebRtcVad::new()))),
            }
        };

        let channel_config = &options.channel_config;
        let (recording_sender, recording_receiver) =
            crossbeam::channel::bounded(channel_config.recording_capacity);
        let (transcription_sender, transcription_receiver) =
            crossbeam::channel::bounded(channel_config.transcription_capacity);

        let meeting_detector = options.meeting_detector.clone();
        let (meeting_audio_tx, _) = broadcast::channel(MEETING_AUDIO_FRAME_BUFFER);
        let meeting_audio_tap =
            MeetingAudioTap::new(meeting_audio_tx, Arc::new(AtomicBool::new(false)));

        let device_manager = Arc::new(device_manager);
        let recording_handles: Arc<RecordingHandlesMap> = Arc::new(DashMap::new());
        let recording_receiver_handle = Arc::new(RwLock::new(None));
        let transcription_receiver_handle = Arc::new(RwLock::new(None));
        let reconciliation_handle = Arc::new(RwLock::new(None));
        let stop_when_unused = StopWhenUnused {
            device_manager: device_manager.clone(),
            recording_handles: recording_handles.clone(),
            recording_receiver_handle: recording_receiver_handle.clone(),
            transcription_receiver_handle: transcription_receiver_handle.clone(),
            reconciliation_handle: reconciliation_handle.clone(),
        };

        let manager = Self {
            options: Arc::new(RwLock::new(options)),
            device_manager,
            segmentation_manager,
            status: Arc::new(status),
            db,
            vad_engine,
            recording_sender: Arc::new(recording_sender),
            recording_receiver: Arc::new(recording_receiver),
            transcription_receiver: Arc::new(transcription_receiver),
            transcription_sender: Arc::new(transcription_sender),
            recording_handles,
            recording_receiver_handle,
            transcription_receiver_handle,
            meeting_streaming_handle: Arc::new(RwLock::new(None)),
            metrics: Arc::new(AudioPipelineMetrics::new()),
            meeting_detector: Arc::new(RwLock::new(meeting_detector)),
            meeting_audio_tap,
            transcription_paused: Arc::new(AtomicBool::new(false)),
            on_transcription_insert: None,
            engine: Arc::new(RwLock::new(None)),
            reconciliation_handle,
            drm_stopped_devices: Arc::new(RwLock::new(Vec::new())),
            user_disabled_devices: Arc::new(RwLock::new(HashSet::new())),
            saves_in_progress: Arc::new(AtomicUsize::new(0)),
            pre_roll,
            pending_pre_roll: Arc::new(std::sync::Mutex::new(None)),
            _stop_when_unused: Arc::new(stop_when_unused),
        };

        Ok(manager)
    }

    /// Apply fresh capture/audio options without rebuilding the long-lived server.
    ///
    /// This is intended to run while capture is stopped, before `start()`.
    /// It lets settings such as transcription engine,
    /// live-meeting provider, devices, language, vocabulary, and batch mode
    /// update on a capture-level restart.
    pub async fn apply_options(&self, options: AudioManagerOptions) -> Result<()> {
        if self.status().await == AudioManagerStatus::Running {
            self.stop_internal().await?;
        }

        info!(
            "audio_manager apply_options: background_engine={} transcription_mode={:?}",
            options.transcription_engine, options.transcription_mode
        );

        self.device_manager.configure_backend_flags(
            options.experimental_coreaudio_system_audio,
            options.windows_input_aec_enabled,
            options.macos_input_vpio_enabled,
        );
        *self.meeting_detector.write().await = options.meeting_detector.clone();

        let user_disabled = self.user_disabled_devices.read().await.clone();
        let mut options = options;
        super::builder::ensure_system_default_device_types(&mut options, &user_disabled).await;

        let mut current = self.options.write().await;
        *current = options;
        *self.engine.write().await = None;
        Ok(())
    }

    /// Set a callback that fires after each audio transcription is inserted into DB.
    /// Must be called before `start()`.
    pub fn set_on_transcription_insert(&mut self, cb: crate::transcription::AudioInsertCallback) {
        self.on_transcription_insert = Some(cb);
    }

    pub async fn start(&self) -> Result<()> {
        if self.options.read().await.is_disabled {
            info!("audio manager start skipped because audio capture is disabled");
            return Ok(());
        }

        if self.status().await == AudioManagerStatus::Running {
            return Ok(());
        }

        *self.status.write().await = AudioManagerStatus::Running;
        self.start_internal().await
    }

    /// Another app's microphone use, as the newest onset in Unix seconds, or
    /// `None` when no other app uses it. While audio is stopped and enabled,
    /// `Some` keeps the last 30 s of microphone sound in memory for a call
    /// that may follow; `None` drops it.
    pub async fn set_mic_takers(&self, onset: Option<i64>) {
        let wanted = match onset {
            Some(_)
                if self.status().await == AudioManagerStatus::Stopped
                    && !self.options.read().await.is_disabled =>
            {
                onset
            }
            _ => None,
        };
        self.pre_roll.hold_from(wanted).await;
    }

    /// The pre-roll for `device`, if it was taken from that device at
    /// `sample_rate` and ended no more than `HANDOVER_GAP_LIMIT_SECS` before
    /// `now` (Unix seconds). An older one is dropped, because live sound
    /// joined to it would be dated too early. A fresh one for another device
    /// stays for the device it belongs to.
    fn take_pre_roll_for(
        &self,
        device: &AudioDevice,
        sample_rate: u32,
        now: f64,
    ) -> Option<crate::core::pre_roll::PreRollSamples> {
        let mut pending = self.pending_pre_roll.lock().ok()?;
        match pending.as_ref() {
            Some(p) if now - p.end_epoch() > crate::core::pre_roll::HANDOVER_GAP_LIMIT_SECS => {
                info!(
                    "pre-roll: dropped, {:.1} s passed before the recorder could use it",
                    now - p.end_epoch()
                );
                *pending = None;
                None
            }
            Some(p) if &p.device == device && p.sample_rate == sample_rate => pending.take(),
            Some(p) => {
                debug!(
                    "pre-roll: not used for {device}, it was kept from {} at {} Hz",
                    p.device, p.sample_rate
                );
                None
            }
            None => None,
        }
    }

    async fn start_internal(&self) -> Result<()> {
        *self.status.write().await = AudioManagerStatus::Running;
        let pre_roll = self.pre_roll.finish().await;
        if let Ok(mut pending) = self.pending_pre_roll.lock() {
            *pending = pre_roll;
        }
        let mut transcription_receiver_handle = self.transcription_receiver_handle.write().await;
        *transcription_receiver_handle = Some(self.start_transcription_receiver_handler().await?);

        let mut recording_receiver_handle = self.recording_receiver_handle.write().await;
        *recording_receiver_handle = Some(self.start_audio_receiver_handler().await?);
        let self_arc = Arc::new(self.clone());

        {
            let mut meeting_streaming_handle = self.meeting_streaming_handle.write().await;
            if meeting_streaming_handle.is_none() {
                let config = self.options.read().await.meeting_streaming.clone();
                let audio_rx = self.meeting_audio_tap.subscribe();
                *meeting_streaming_handle = Some(start_meeting_streaming_loop(
                    config,
                    self.meeting_audio_tap.clone(),
                    audio_rx,
                    self.db.clone(),
                    self.engine.clone(),
                ));
            }
        }

        self.start_transcription_sweep().await;

        start_device_monitor(self_arc.clone(), self.device_manager.clone()).await?;

        // Seed known speakers from DB on startup
        seed_speakers_from_db(&self.db, &self.segmentation_manager).await;

        // Subscribe to meeting events for calendar-assisted speaker diarization
        {
            let seg_mgr = self.segmentation_manager.clone();
            let db = self.db.clone();
            tokio::spawn(async move {
                run_meeting_speaker_constraint_loop(seg_mgr, db).await;
            });
        }

        info!("audio manager started");

        Ok(())
    }

    /// Start the background worker that transcribes saved audio (batch mode).
    /// One worker serves the whole life of the app: it outlives each call, so
    /// audio still waiting when a call ends or the app restarts is transcribed.
    /// Does nothing when the worker is already running or audio is disabled.
    pub async fn start_transcription_sweep(&self) {
        if self.options.read().await.is_disabled {
            return;
        }
        let mut handle = self.reconciliation_handle.write().await;
        if handle.as_ref().is_some_and(|h| !h.is_finished()) {
            return;
        }
        // Holds no copy of the manager, so it cannot keep the manager alive.
        let sweep = TranscriptionSweep {
            db: self.db.clone(),
            engine: self.engine.clone(),
            on_insert: self.on_transcription_insert.clone(),
            options: self.options.clone(),
            segmentation_manager: self.segmentation_manager.clone(),
            metrics: self.metrics.clone(),
            meeting_detector: self.meeting_detector.clone(),
        };
        *handle = Some(tokio::spawn(sweep.run()));
    }

    pub async fn restart(&self) -> Result<()> {
        self.stop_internal().await?;
        self.start_internal().await?;
        info!("audio manager restarted");
        Ok(())
    }

    async fn stop_internal(&self) -> Result<()> {
        *self.status.write().await = AudioManagerStatus::Stopped;

        stop_device_monitor().await?;

        // Stop producers FIRST: abort per-device recording tasks and the OS audio streams.
        // This must happen before killing the consumer so any audio already queued in the
        // crossbeam channel (including the final 30s flush) can still be drained.
        for pair in self.recording_handles.iter() {
            let handle = pair.value();
            handle.lock().await.abort();
        }
        self.recording_handles.clear();
        self.device_manager.stop_all_devices().await?;
        // The recorder's microphone is closed, so the pre-roll may open it.
        self.pre_roll.recording_stopped().await;

        // Drain the channel: wait until the pipeline handler has consumed and saved all queued chunks
        // (or a hard timeout expires). The early persist — file write + DB insert — happens
        // at the very start of each chunk's processing, before any deferral decision.
        // A 5s window is enough: the persist itself takes <100ms per chunk.
        const DRAIN_TIMEOUT: Duration = Duration::from_secs(5);
        const DRAIN_POLL: Duration = Duration::from_millis(100);
        let drain_start = std::time::Instant::now();
        while drain_start.elapsed() < DRAIN_TIMEOUT {
            if self.recording_receiver.is_empty()
                && self.saves_in_progress.load(Ordering::SeqCst) == 0
            {
                break;
            }
            tokio::time::sleep(DRAIN_POLL).await;
        }

        // Now it is safe to kill the consumer — any remaining chunks are already persisted
        // to disk and the DB, so the background reconciliation sweep will transcribe them.
        let mut recording_receiver_handle = self.recording_receiver_handle.write().await;
        if let Some(handle) = recording_receiver_handle.take() {
            handle.abort();
        }

        let mut transcription_receiver_handle = self.transcription_receiver_handle.write().await;
        if let Some(handle) = transcription_receiver_handle.take() {
            handle.abort();
        }

        let mut meeting_streaming_handle = self.meeting_streaming_handle.write().await;
        if let Some(handle) = meeting_streaming_handle.take() {
            handle.abort();
        }

        info!("audio manager stopped");
        Ok(())
    }

    pub async fn stop(&self) -> Result<()> {
        if self.status().await == AudioManagerStatus::Stopped {
            return Ok(());
        }
        *self.status.write().await = AudioManagerStatus::Stopped;
        if let Ok(mut pending) = self.pending_pre_roll.lock() {
            *pending = None;
        }
        stop_device_monitor().await?;
        self.stop_internal().await
    }

    pub async fn devices(&self) -> Result<Vec<AudioDevice>> {
        let devices = self.device_manager.devices().await;
        Ok(devices)
    }

    pub async fn stop_device(&self, device_name: &str) -> Result<()> {
        let device = match parse_audio_device(device_name) {
            Ok(device) => device,
            Err(_) => return Err(anyhow!("Device {} not found", device_name)),
        };

        self.options
            .write()
            .await
            .enabled_devices
            .remove(device_name);

        self.stop_device_recording(&device).await
    }

    /// Stop a device's recording without removing it from enabled_devices.
    /// Idempotent — safe to call on already-stopped devices.
    /// Used by device monitor for force-cycling devices after sleep/wake.
    pub async fn stop_device_recording(&self, device: &AudioDevice) -> Result<()> {
        // Signal the recording loop to stop BEFORE aborting the handle,
        // so it exits cleanly without triggering "stream dead" warnings.
        if let Some(is_running) = self.device_manager.is_running_mut(device) {
            is_running.store(false, std::sync::atomic::Ordering::Relaxed);
        }

        // Ignore "already stopped" errors
        if let Err(e) = self.device_manager.stop_device(device).await {
            let msg = e.to_string();
            if !msg.contains("already stopped") && !msg.contains("not running") {
                return Err(e);
            }
        }

        if let Some(pair) = self.recording_handles.get(device) {
            let handle = pair.value();
            handle.lock().await.abort();
        }

        self.recording_handles.remove(device);

        Ok(())
    }

    pub async fn status(&self) -> AudioManagerStatus {
        self.status.read().await.clone()
    }

    /// Temporarily pause a device without changing the configured device list.
    /// Idempotent — safe to call if already paused. Never errors.
    pub async fn pause_device(&self, device_name: &str) -> Result<()> {
        // Mark as disabled FIRST so no monitor path can race and restart it
        self.user_disabled_devices
            .write()
            .await
            .insert(device_name.to_string());

        // Best-effort stop — ignore all errors (already stopped, not found, etc.)
        if let Ok(device) = parse_audio_device(device_name) {
            let _ = self.stop_device_recording(&device).await;
        }
        info!("user paused audio device: {}", device_name);
        Ok(())
    }

    /// Resume a previously paused device. Idempotent — safe to call if already running.
    pub async fn resume_device(&self, device_name: &str) -> Result<()> {
        // Remove from disabled FIRST so start_device gate allows it
        self.user_disabled_devices.write().await.remove(device_name);

        let device = match parse_audio_device(device_name) {
            Ok(device) => device,
            Err(_) => return Err(anyhow!("Device {} not found", device_name)),
        };
        self.start_device(&device).await?;
        info!("user resumed audio device: {}", device_name);
        Ok(())
    }

    /// Mark a device as user-disabled. The device monitor will not auto-start it.
    pub async fn user_disable_device(&self, device_name: &str) {
        self.user_disabled_devices
            .write()
            .await
            .insert(device_name.to_string());
        info!("user disabled audio device: {}", device_name);
    }

    /// Remove a device from the user-disabled set, allowing auto-start again.
    pub async fn user_enable_device(&self, device_name: &str) {
        self.user_disabled_devices.write().await.remove(device_name);
        info!("user re-enabled audio device: {}", device_name);
    }

    /// Returns the set of devices the user has explicitly disabled.
    pub async fn user_disabled_devices(&self) -> HashSet<String> {
        self.user_disabled_devices.read().await.clone()
    }

    pub async fn start_device(&self, device: &AudioDevice) -> Result<()> {
        // Don't restart devices that are paused due to DRM content detection.
        // The monitor watcher will call start_output_devices() when DRM clears.
        if self
            .drm_stopped_devices
            .read()
            .await
            .iter()
            .any(|d| d == device)
        {
            return Ok(());
        }

        // Don't restart devices the user explicitly disabled via API/UI.
        if self
            .user_disabled_devices
            .read()
            .await
            .contains(&device.to_string())
        {
            debug!("skipping auto-start of user-disabled device: {}", device);
            return Ok(());
        }

        if let Err(e) = self.device_manager.start_device(device).await {
            let err_str = e.to_string();

            if err_str.contains("Failed to build input stream") {
                return Err(anyhow!("Device {device} not found"));
            } else if !err_str.contains("already running") {
                return Err(e);
            }
        }

        if !self.recording_handles.contains_key(device) {
            if let Some(is_running) = self.device_manager.is_running_mut(device) {
                is_running.store(true, Ordering::Relaxed);
            }
            let handle = self.record_device(device).await?;
            self.recording_handles
                .insert(device.clone(), Arc::new(Mutex::new(handle)));
        }

        if !self.enabled_devices().await.contains(&device.to_string()) {
            self.options
                .write()
                .await
                .enabled_devices
                .insert(device.to_string());
        }

        Ok(())
    }

    pub async fn use_all_devices(&self) -> bool {
        self.options.read().await.use_all_devices
    }

    /// Returns whether to follow system default audio devices
    pub async fn use_system_default_audio(&self) -> bool {
        self.options.read().await.use_system_default_audio
    }

    async fn record_device(&self, device: &AudioDevice) -> Result<JoinHandle<Result<()>>> {
        let options = self.options.read().await;
        let stream = self
            .device_manager
            .stream(device)
            .ok_or_else(|| anyhow!("audio stream missing after starting device: {device}"))?;
        let audio_chunk_duration = options.audio_chunk_duration;
        let recording_sender = self.recording_sender.clone();
        let is_running = self
            .device_manager
            .is_running_mut(device)
            .ok_or_else(|| anyhow!("audio device state missing after starting device: {device}"))?;
        let device_clone = device.clone();
        let metrics = self.metrics.clone();
        let meeting_audio_tap = self.meeting_audio_tap.clone();
        let pre_roll = self.take_pre_roll_for(
            device,
            stream.device_config.sample_rate().0,
            crate::core::pre_roll::now_epoch(),
        );

        let recording_handle = tokio::spawn(async move {
            let record_result = tokio::spawn(record_and_transcribe_with_live_tap(
                stream.clone(),
                audio_chunk_duration,
                recording_sender.clone(),
                is_running.clone(),
                metrics,
                Some(meeting_audio_tap),
                pre_roll,
            ))
            .await;

            // Check for JoinError (task panic/cancel)
            if let Err(ref e) = record_result {
                error!("Record and transcribe error: {}", e);
                return Err(anyhow!("record_device failed: {}", e));
            }

            // Check for inner Result errors (record_and_transcribe returned Err)
            if let Ok(Err(ref e)) = record_result {
                warn!(
                    "recording for device {} exited with error: {}",
                    device_clone, e
                );
                return Err(anyhow!("record_device {} failed: {}", device_clone, e));
            }

            warn!(
                "recording handle for device {} exited unexpectedly with Ok",
                device_clone
            );

            Err(anyhow!(
                "recording handle for device {} exited unexpectedly",
                device_clone
            ))
        });

        Ok(recording_handle)
    }

    async fn start_audio_receiver_handler(&self) -> Result<JoinHandle<()>> {
        let transcription_sender = self.transcription_sender.clone();
        let segmentation_manager = self.segmentation_manager.clone();
        let segmentation_model_path = segmentation_manager
            .segmentation_model_path
            .lock()
            .await
            .clone();
        let embedding_manager = segmentation_manager.embedding_manager.clone();
        let embedding_extractor = segmentation_manager
            .embedding_extractor
            .lock()
            .await
            .clone();
        let options = self.options.read().await;
        let output_path = options.output_path.clone();
        let audio_transcription_engine = options.transcription_engine.clone();
        let is_batch_mode = options.transcription_mode == TranscriptionMode::Batch;
        let filter_music = options.filter_music;
        let vad_engine = self.vad_engine.clone();
        let whisper_receiver = self.recording_receiver.clone();
        let metrics = self.metrics.clone();
        let meeting_detector = self.meeting_detector().await;
        let meeting_audio_tap = self.meeting_audio_tap.clone();
        let db = self.db.clone();
        let saves_in_progress = self.saves_in_progress.clone();
        let on_insert_session = self.on_transcription_insert.clone();

        let engine = load_engine(&self.engine, &options).await?;

        // Create a single session and reuse it across all segments.
        // WhisperState is reused (whisper_full_with_state clears KV caches internally).
        let mut session = engine.create_session()?;
        info!("transcription session created (will be reused across segments)");

        Ok(tokio::spawn(async move {
            // Track whether we've deferred segments so we can trigger reconciliation
            // when the session ends — even if the transition happens between chunks
            // (i.e. the 45s output-speech window expires between deliveries).
            let mut had_deferred_segments = false;

            // Max deferral cap: lets meetings accumulate audio up to the engine's optimal capacity.
            let max_deferral_secs = super::reconciliation::MAX_BATCH_DURATION_SECS;
            let mut deferral_started: Option<std::time::Instant> = None;

            while let Some(audio) = next_message(&whisper_receiver).await {
                metrics.record_chunk_received();
                debug!("received audio from device: {:?}", audio.device.name);

                // Audio-based call detection: update meeting detector with speech activity.
                // Output devices (SCK on macOS) produce much quieter audio than mic input,
                // so we use a lower threshold. Empirical data from real SCK captures:
                //   silence = 0.0, audio playing = 0.0028, loud output = 0.06
                // For output we just need "is audio playing?" not "is someone speaking?"
                if let Some(ref meeting) = meeting_detector {
                    let rms = {
                        let sum_sq: f32 = audio.data.iter().map(|&x| x * x).sum();
                        (sum_sq / audio.data.len() as f32).sqrt()
                    };
                    let has_activity = match audio.device.device_type {
                        crate::core::device::DeviceType::Output => rms > 0.001,
                        crate::core::device::DeviceType::Input => rms > 0.05,
                    };
                    meeting.on_audio_activity(&audio.device.device_type, has_activity);
                }

                // ALWAYS persist audio to disk immediately, before any deferral.
                // This ensures audio survives app restarts and can be retranscribed later.
                // The save runs on its own task: stopping this receiver cancels it at
                // any await, and a clip on disk without its row is never transcribed.
                let persisted_file_path = if let Some(ref out) = output_path {
                    let save = SaveInProgress::new(&saves_in_progress);
                    let clip = save_audio_clip(audio.clone(), out.clone(), db.clone());
                    let saved = tokio::spawn(async move {
                        let _save = save;
                        clip.await
                    });
                    saved.await.unwrap_or_else(|e| {
                        error!("audio save task failed: {}", e);
                        None
                    })
                } else {
                    None
                };

                // Meeting live transcription has its own provider/session path.
                // While a live session is active, do not also run the same
                // audio through the background STT path. The durable audio
                // chunk was already written above; background transcription
                // resumes when the live session ends.
                if meeting_audio_tap.background_suppressed() {
                    had_deferred_segments = true;
                    metrics.record_segment_deferred();
                    debug!(
                        "meeting live transcription active; skipping background transcription for this chunk"
                    );
                    continue;
                }

                // Batch mode: defer transcription during audio sessions (meetings, YouTube, etc).
                // Audio is already persisted to disk + DB above.
                // When the session ends, reconciliation will transcribe all untranscribed chunks.
                if is_batch_mode {
                    if let Some(ref meeting) = meeting_detector {
                        let was_in_session = meeting.is_in_audio_session();
                        meeting.check_grace_period().await;
                        let now_in_session = meeting.is_in_audio_session();

                        // Detect session-end: either the transition happened during
                        // check_grace_period (was=true, now=false), OR it happened
                        // between chunks (was=false, now=false, but we had deferred).
                        let session_just_ended =
                            !now_in_session && (was_in_session || had_deferred_segments);

                        // Track overly long deferral, but do not reconcile while
                        // the session is active. Live meeting streaming owns
                        // call-time latency; reconciliation is background work
                        // and must not compete with the meeting.
                        let deferral_cap_hit = now_in_session
                            && deferral_started
                                .is_some_and(|t| t.elapsed().as_secs() >= max_deferral_secs);

                        if session_just_ended {
                            // Reconcile: session ended or deferral cap reached
                            had_deferred_segments = false;
                            deferral_started = None;
                            info!(
                                "batch mode: audio session ended, transcribing accumulated audio"
                            );
                            let data_dir = output_path.as_deref();
                            let count = super::reconciliation::reconcile_untranscribed(
                                &db,
                                &engine,
                                on_insert_session.as_ref(),
                                audio_transcription_engine.clone(),
                                Some(segmentation_manager.clone()),
                                data_dir,
                                Some(metrics.clone()),
                            )
                            .await;
                            for _ in 0..count {
                                metrics.record_segment_batch_processed();
                            }
                            info!("batch mode: transcribed {} chunks", count);
                        } else if now_in_session {
                            if deferral_started.is_none() {
                                deferral_started = Some(std::time::Instant::now());
                            }
                            if deferral_cap_hit {
                                debug!(
                                    "batch mode: deferral cap ({max_deferral_secs}s) reached, continuing to defer until the active session ends"
                                );
                            }
                            had_deferred_segments = true;
                            metrics.record_segment_deferred();
                            debug!("batch mode: in audio session, deferring transcription");
                        } else {
                            // Not in an audio session — transcribe immediately like realtime
                            if let Err(e) = process_audio_input(
                                audio.clone(),
                                vad_engine.clone(),
                                segmentation_model_path.clone(),
                                embedding_manager.clone(),
                                embedding_extractor.clone(),
                                &output_path.clone().unwrap(),
                                &transcription_sender.clone(),
                                &mut session,
                                metrics.clone(),
                                persisted_file_path.clone(),
                                filter_music,
                            )
                            .await
                            {
                                metrics.record_process_error();
                                log_audio_process_error(&e);
                            }
                        }
                    } else {
                        // No meeting detector available — transcribe immediately
                        if let Err(e) = process_audio_input(
                            audio.clone(),
                            vad_engine.clone(),
                            segmentation_model_path.clone(),
                            embedding_manager.clone(),
                            embedding_extractor.clone(),
                            &output_path.clone().unwrap(),
                            &transcription_sender.clone(),
                            &mut session,
                            metrics.clone(),
                            persisted_file_path.clone(),
                            filter_music,
                        )
                        .await
                        {
                            metrics.record_process_error();
                            log_audio_process_error(&e);
                        }
                    }
                } else {
                    // Realtime mode: transcribe immediately
                    if let Err(e) = process_audio_input(
                        audio.clone(),
                        vad_engine.clone(),
                        segmentation_model_path.clone(),
                        embedding_manager.clone(),
                        embedding_extractor.clone(),
                        &output_path.clone().unwrap(),
                        &transcription_sender.clone(),
                        &mut session,
                        metrics.clone(),
                        persisted_file_path.clone(),
                        filter_music,
                    )
                    .await
                    {
                        metrics.record_process_error();
                        log_audio_process_error(&e);
                    }
                }
            }
        }))
    }

    async fn start_transcription_receiver_handler(&self) -> Result<JoinHandle<()>> {
        let transcription_receiver = self.transcription_receiver.clone();
        let db = self.db.clone();
        let options = self.options.read().await;
        let transcription_engine = options.transcription_engine.clone();
        let diarization_mode = match options.transcription_mode {
            TranscriptionMode::Realtime => "live",
            TranscriptionMode::Batch => "background",
        };
        drop(options); // Release lock before spawning
        let metrics = self.metrics.clone();
        let on_insert = self.on_transcription_insert.clone();
        Ok(tokio::spawn(handle_new_transcript(
            db,
            transcription_receiver,
            transcription_engine,
            diarization_mode,
            metrics,
            on_insert,
        )))
    }

    pub async fn shutdown(&self) -> Result<()> {
        self.stop().await?;

        // Abort reconciliation first — it holds an engine read-lock during transcription,
        // so it must be cancelled before we drop the engine to avoid use-after-free.
        if let Some(handle) = self.reconciliation_handle.write().await.take() {
            handle.abort();
        }

        let rec = self.recording_handles.clone();
        let recording = self.recording_receiver_handle.clone();
        let transcript = self.transcription_receiver_handle.clone();

        if let Some(handle) = recording.write().await.take() {
            handle.abort();
        }
        if let Some(handle) = transcript.write().await.take() {
            handle.abort();
        }
        for h in rec.iter() {
            h.value().lock().await.abort();
        }

        let _ = stop_device_monitor().await;

        Ok(())
    }

    pub fn current_devices(&self) -> Vec<AudioDevice> {
        self.recording_handles
            .iter()
            .map(|p| p.key().clone())
            .collect::<Vec<AudioDevice>>()
    }

    pub async fn enabled_devices(&self) -> HashSet<String> {
        self.options.read().await.enabled_devices.clone()
    }

    /// Drop a name from `enabled_devices` without trying to parse it or stop
    /// a running stream. Used to scrub legacy sentinel entries (e.g. bare
    /// "default" from older versions) that have no corresponding parseable
    /// device and would otherwise stay in the set forever.
    pub async fn forget_device(&self, device_name: &str) {
        self.options
            .write()
            .await
            .enabled_devices
            .remove(device_name);
    }

    /// Stop all SCK-based (Output) audio devices for DRM pause.
    /// Input (microphone) devices are left running. Unlike `stop_device()`,
    /// this does NOT remove devices from `enabled_devices` since DRM pause
    /// is temporary.
    pub async fn stop_output_devices(&self) -> Result<()> {
        use crate::core::device::DeviceType;

        let output_devices: Vec<AudioDevice> = self
            .current_devices()
            .into_iter()
            .filter(|d| d.device_type == DeviceType::Output)
            .collect();

        if output_devices.is_empty() {
            return Ok(());
        }

        info!(
            "DRM: stopping {} output (SCK) audio device(s)",
            output_devices.len()
        );

        for device in &output_devices {
            // Stop the underlying stream
            if let Err(e) = self.device_manager.stop_device(device).await {
                warn!("DRM: failed to stop audio device {}: {:?}", device, e);
            }

            // Abort the recording task
            if let Some(pair) = self.recording_handles.get(device) {
                pair.value().lock().await.abort();
            }
            self.recording_handles.remove(device);
        }

        // Store stopped devices for later restart
        *self.drm_stopped_devices.write().await = output_devices;

        Ok(())
    }

    /// Restart SCK-based (Output) audio devices after DRM clears.
    pub async fn start_output_devices(&self) -> Result<()> {
        let devices = std::mem::take(&mut *self.drm_stopped_devices.write().await);
        let devices = devices_to_restart(devices, self.status().await);

        if devices.is_empty() {
            return Ok(());
        }

        info!(
            "DRM: restarting {} output (SCK) audio device(s)",
            devices.len()
        );

        for device in &devices {
            if let Err(e) = self.start_device(device).await {
                warn!("DRM: failed to restart audio device {}: {:?}", device, e);
            }
        }

        Ok(())
    }

    /// Returns the current capture-owned meeting detector, if enabled.
    pub async fn meeting_detector(&self) -> Option<Arc<MeetingDetector>> {
        self.meeting_detector.read().await.clone()
    }

    /// Returns the shared WhisperContext for backward compatibility, if loaded.
    pub async fn whisper_context(&self) -> Option<Arc<WhisperContext>> {
        self.engine
            .read()
            .await
            .as_ref()
            .and_then(|e| e.whisper_context())
    }

    pub async fn check_dictation_model(&self) -> Result<()> {
        let options = self.options.read().await;
        check_speech(&options)
    }

    pub async fn dictation_engine(&self) -> Result<TranscriptionEngine> {
        let options = self.options.read().await;
        check_speech(&options)?;
        match load_engine(&self.engine, &options).await? {
            TranscriptionEngine::Disabled => Err(anyhow!("Speech model unavailable. Check AI models in Settings.")),
            engine => Ok(engine),
        }
    }

    /// Returns the current transcription engine instance (for retranscribe endpoint).
    pub async fn transcription_engine_instance(&self) -> Option<TranscriptionEngine> {
        self.engine.read().await.clone()
    }

    /// Returns the current transcription engine config.
    pub async fn transcription_engine(&self) -> Arc<AudioTranscriptionEngine> {
        self.options.read().await.transcription_engine.clone()
    }

    /// Returns the current languages.
    pub async fn languages(&self) -> Vec<misa_core::Language> {
        self.options.read().await.languages.get()
    }

    /// Writes speech in `languages` from the next clip on.
    pub async fn set_languages(&self, languages: Vec<misa_core::Language>) {
        info!("speech is written in: {:?}", languages);
        self.options.read().await.languages.set(languages);
    }

    /// Returns the current vocabulary.
    pub async fn vocabulary(&self) -> Vec<crate::transcription::VocabularyEntry> {
        self.options.read().await.vocabulary.clone()
    }

    /// Attempt to move disabled components to ready state after background model
    /// downloads finish. Returns `true` when any runtime-capability state changed.
    pub async fn refresh_model_capabilities(&self) -> bool {
        let options = self.options.read().await;
        let audio_transcription_engine = options.transcription_engine.clone();
        let mut changed = false;
        if *audio_transcription_engine != AudioTranscriptionEngine::Disabled
            && get_cached_whisper_model_path(&audio_transcription_engine).is_some()
            && matches!(*self.engine.read().await, Some(TranscriptionEngine::Disabled))
        {
            match load_engine(&self.engine, &options).await {
                Ok(engine) => changed = engine.config() != AudioTranscriptionEngine::Disabled,
                Err(e) => debug!("whisper refresh still unavailable: {}", e),
            }
        }
        drop(options);

        let segmentation_changed = self.segmentation_manager.refresh_models().await;
        changed = changed || segmentation_changed;

        changed
    }

    /// Restart central handlers regardless of whether they are dead.
    pub async fn restart_central_handlers(&self) -> CentralHandlerRestartResult {
        let mut result = CentralHandlerRestartResult::default();

        if self.options.read().await.is_disabled {
            return result;
        }

        {
            let mut recording_guard = self.recording_receiver_handle.write().await;
            if let Some(handle) = recording_guard.take() {
                handle.abort();
            }
            match self.start_audio_receiver_handler().await {
                Ok(handle) => {
                    *recording_guard = Some(handle);
                    result.recording_restarted = true;
                    info!("central audio-receiver handler restarted for capability refresh");
                }
                Err(e) => {
                    error!("failed to restart audio-receiver handler: {}", e);
                    result.recording_error = Some(e.to_string());
                }
            }
        }

        {
            let mut transcription_guard = self.transcription_receiver_handle.write().await;
            if let Some(handle) = transcription_guard.take() {
                handle.abort();
            }
            match self.start_transcription_receiver_handler().await {
                Ok(handle) => {
                    *transcription_guard = Some(handle);
                    result.transcription_restarted = true;
                    info!(
                        "central transcription-receiver handler restarted for capability refresh"
                    );
                }
                Err(e) => {
                    error!("failed to restart transcription-receiver handler: {}", e);
                    result.transcription_error = Some(e.to_string());
                }
            }
        }

        result
    }

    /// Backfill missing speaker IDs for recently transcribed chunks if
    /// segmentation models have become available.
    pub async fn reconcile_missing_speakers(&self, lookback_hours: i64, limit: i64) -> usize {
        super::reconciliation::backfill_missing_speakers(
            &self.db,
            self.segmentation_manager.clone(),
            lookback_hours,
            limit,
        )
        .await
    }

    /// Check for recording handles that have finished (crashed or timed out)
    /// Returns device names that need to be cleaned up and restarted
    pub async fn check_stale_recording_handles(&self) -> Vec<String> {
        let mut stale_devices = Vec::new();

        for pair in self.recording_handles.iter() {
            let device = pair.key();
            let handle = pair.value();

            // Check if the JoinHandle has finished (task completed/crashed)
            if handle.lock().await.is_finished() {
                stale_devices.push(device.to_string());
            }
        }

        stale_devices
    }

    /// Check whether the two central handler tasks (audio-receiver and
    /// transcription-receiver) are still alive. If either has finished
    /// (crashed / panicked), restart it using the existing `start_*` helpers.
    ///
    /// The crossbeam channels are `Arc`-wrapped and survive handler restarts,
    /// so per-device recording tasks keep sending without interruption.
    pub async fn check_and_restart_central_handlers(&self) -> CentralHandlerRestartResult {
        let mut result = CentralHandlerRestartResult::default();

        if self.options.read().await.is_disabled {
            return result;
        }

        // --- fast path: read-lock to check liveness ---
        let recording_dead = {
            let guard = self.recording_receiver_handle.read().await;
            match guard.as_ref() {
                Some(h) => h.is_finished(),
                None => true,
            }
        };
        let transcription_dead = {
            let guard = self.transcription_receiver_handle.read().await;
            match guard.as_ref() {
                Some(h) => h.is_finished(),
                None => true,
            }
        };

        if !recording_dead && !transcription_dead {
            return result; // both alive, nothing to do
        }

        // --- slow path: write-lock and restart dead handlers ---
        if recording_dead {
            let mut guard = self.recording_receiver_handle.write().await;
            // double-check under write lock (another task may have restarted it)
            let still_dead = match guard.as_ref() {
                Some(h) => h.is_finished(),
                None => true,
            };
            if still_dead {
                warn!("central audio-receiver handler is dead, restarting");
                match self.start_audio_receiver_handler().await {
                    Ok(handle) => {
                        *guard = Some(handle);
                        result.recording_restarted = true;
                        info!("central audio-receiver handler restarted successfully");
                    }
                    Err(e) => {
                        error!("failed to restart audio-receiver handler: {}", e);
                        result.recording_error = Some(e.to_string());
                    }
                }
            }
        }

        if transcription_dead {
            let mut guard = self.transcription_receiver_handle.write().await;
            let still_dead = match guard.as_ref() {
                Some(h) => h.is_finished(),
                None => true,
            };
            if still_dead {
                warn!("central transcription-receiver handler is dead, restarting");
                match self.start_transcription_receiver_handler().await {
                    Ok(handle) => {
                        *guard = Some(handle);
                        result.transcription_restarted = true;
                        info!("central transcription-receiver handler restarted successfully");
                    }
                    Err(e) => {
                        error!("failed to restart transcription-receiver handler: {}", e);
                        result.transcription_error = Some(e.to_string());
                    }
                }
            }
        }

        result
    }

    /// Clean up a stale device that had its recording handle crash/timeout
    /// This prepares the device for restart by the device monitor
    pub async fn cleanup_stale_device(&self, device_name: &str) -> anyhow::Result<()> {
        let device = match parse_audio_device(device_name) {
            Ok(device) => device,
            Err(_) => return Err(anyhow!("Device {} not found", device_name)),
        };

        // Remove from recording handles
        if let Some((_, handle)) = self.recording_handles.remove(&device) {
            // Abort the handle if somehow still running
            handle.lock().await.abort();
        }

        // Stop the device in device manager (clears streams and states)
        let _ = self.device_manager.stop_device(&device).await;

        debug!("cleaned up stale device {} for restart", device_name);

        Ok(())
    }
}

/// Seed the embedding manager with named speakers from the DB.
/// This allows returning voices to be recognized immediately instead of
/// starting anonymous for the first 30+ seconds.
async fn seed_speakers_from_db(db: &Arc<DatabaseManager>, seg_mgr: &Arc<SegmentationManager>) {
    // Seed all speakers (named and unnamed) to prevent re-creation of existing voices.
    // Limit to 500 most recent speakers to avoid memory bloat on long-running systems.
    const MAX_SPEAKERS_TO_SEED: usize = 500;

    match db
        .get_all_speakers_with_centroids(MAX_SPEAKERS_TO_SEED)
        .await
    {
        Ok(speakers) if !speakers.is_empty() => {
            for (_db_id, name, centroid) in &speakers {
                let emb = ndarray::Array1::from_vec(centroid.clone());
                seg_mgr.seed_speaker(emb);
                debug!("seeded speaker '{}' into embedding manager", name);
            }
            info!(
                "seeded {} speakers (named + unnamed) from DB into embedding manager",
                speakers.len()
            );
        }
        Ok(_) => {
            debug!("no speakers with centroids found in DB to seed");
        }
        Err(e) => {
            warn!("failed to query speakers for seeding: {}", e);
        }
    }
}

/// Background task that subscribes to meeting_started / meeting_ended events
/// and adjusts speaker clustering constraints accordingly.
///
/// On meeting_started with N attendees:
///   1. Clear existing speaker clusters (prevent cross-meeting contamination)
///   2. Re-seed known speakers from DB
///   3. Set max_speakers to N+1 (extra slot for AirPods loopback)
///
/// On meeting_ended:
///   1. Reset max_speakers to unlimited
///   2. Re-seed known speakers for non-meeting recognition
async fn run_meeting_speaker_constraint_loop(
    seg_mgr: Arc<SegmentationManager>,
    db: Arc<DatabaseManager>,
) {
    use futures::StreamExt;

    let mut meeting_sub =
        misa_events::subscribe_to_event::<MeetingEventData>("meeting_started");
    let mut ended_sub = misa_events::subscribe_to_event::<MeetingEventData>("meeting_ended");

    info!("calendar-assisted speaker diarization: listening for meeting events");

    loop {
        tokio::select! {
            Some(event) = meeting_sub.next() => {
                if let Some(attendees) = &event.data.calendar_attendees {
                    if attendees.len() >= 2 {
                        let max = attendees.len() + 1; // +1 for AirPods loopback
                        info!(
                            "meeting started with {} attendees, constraining to {} speakers",
                            attendees.len(),
                            max
                        );
                        // Phase 3: Clear + re-seed + constrain
                        seg_mgr.clear_speakers();
                        seed_speakers_from_db(&db, &seg_mgr).await;
                        seg_mgr.set_max_speakers(max);
                    }
                }
                // No calendar attendees → no constraint, current behavior preserved
            }
            Some(_event) = ended_sub.next() => {
                info!("meeting ended, resetting speaker constraints");
                seg_mgr.reset_max_speakers();
                // Re-seed for non-meeting recognition
                seed_speakers_from_db(&db, &seg_mgr).await;
            }
        }
    }
}

impl Drop for StopWhenUnused {
    fn drop(&mut self) {
        let rec = self.recording_handles.clone();
        let recording = self.recording_receiver_handle.clone();
        let transcript = self.transcription_receiver_handle.clone();
        let reconciliation = self.reconciliation_handle.clone();
        let device_manager = self.device_manager.clone();

        tokio::spawn(async move {
            // Abort reconciliation first to stop MLX usage before engine is dropped
            if let Some(handle) = reconciliation.write().await.take() {
                handle.abort();
            }
            let _ = stop_device_monitor().await;
            let _ = device_manager.stop_all_devices().await;
            if let Some(handle) = recording.write().await.take() {
                handle.abort();
            }
            if let Some(handle) = transcript.write().await.take() {
                handle.abort();
            }
            for h in rec.iter() {
                h.value().lock().await.abort();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::device::{AudioDevice, DeviceType};

    #[test]
    fn test_central_handler_restart_result_defaults() {
        let result = CentralHandlerRestartResult::default();
        assert!(!result.recording_restarted);
        assert!(!result.transcription_restarted);
        assert!(result.recording_error.is_none());
        assert!(result.transcription_error.is_none());
    }

    // ── DRM stopped devices tracking tests ─────────────────────

    #[tokio::test]
    async fn test_drm_stopped_devices_initially_empty() {
        let devices: Arc<RwLock<Vec<AudioDevice>>> = Arc::new(RwLock::new(Vec::new()));
        assert!(devices.read().await.is_empty());
    }

    #[tokio::test]
    async fn test_drm_stopped_devices_stores_output_only() {
        let drm_stopped = Arc::new(RwLock::new(Vec::new()));

        let input = AudioDevice::new("MacBook Pro Mic".to_string(), DeviceType::Input);
        let output = AudioDevice::new("System Audio".to_string(), DeviceType::Output);
        let all_devices = vec![input.clone(), output.clone()];

        // Simulate stop_output_devices: filter for Output only
        let output_devices: Vec<AudioDevice> = all_devices
            .into_iter()
            .filter(|d| d.device_type == DeviceType::Output)
            .collect();

        *drm_stopped.write().await = output_devices;

        let stopped = drm_stopped.read().await;
        assert_eq!(stopped.len(), 1);
        assert_eq!(stopped[0].name, "System Audio");
        assert_eq!(stopped[0].device_type, DeviceType::Output);
    }

    #[test]
    fn output_devices_restart_only_while_audio_is_running() {
        let stopped = vec![AudioDevice::new("System Audio".to_string(), DeviceType::Output)];
        assert_eq!(devices_to_restart(stopped.clone(), AudioManagerStatus::Running), stopped);
        assert!(devices_to_restart(stopped, AudioManagerStatus::Stopped).is_empty());
    }

    #[tokio::test]
    async fn test_drm_stopped_devices_start_clears_list() {
        let drm_stopped = Arc::new(RwLock::new(vec![AudioDevice::new(
            "System Audio".to_string(),
            DeviceType::Output,
        )]));

        // Simulate start_output_devices: take and clear
        let devices = std::mem::take(&mut *drm_stopped.write().await);
        assert_eq!(devices.len(), 1);
        assert!(drm_stopped.read().await.is_empty());
    }

    #[tokio::test]
    async fn test_drm_guard_blocks_restart_of_paused_device() {
        let drm_stopped = Arc::new(RwLock::new(vec![AudioDevice::new(
            "System Audio".to_string(),
            DeviceType::Output,
        )]));

        let device_to_start = AudioDevice::new("System Audio".to_string(), DeviceType::Output);

        // Simulate the guard check in start_device
        let is_drm_blocked = drm_stopped
            .read()
            .await
            .iter()
            .any(|d| d == &device_to_start);

        assert!(
            is_drm_blocked,
            "start_device should be blocked for a DRM-paused device"
        );
    }

    #[tokio::test]
    async fn test_drm_guard_allows_input_devices() {
        let drm_stopped = Arc::new(RwLock::new(vec![AudioDevice::new(
            "System Audio".to_string(),
            DeviceType::Output,
        )]));

        let mic = AudioDevice::new("MacBook Pro Mic".to_string(), DeviceType::Input);

        let is_drm_blocked = drm_stopped.read().await.iter().any(|d| d == &mic);

        assert!(
            !is_drm_blocked,
            "input devices should not be blocked by DRM guard"
        );
    }

    #[tokio::test]
    async fn test_drm_guard_allows_after_clear() {
        let drm_stopped = Arc::new(RwLock::new(vec![AudioDevice::new(
            "System Audio".to_string(),
            DeviceType::Output,
        )]));

        // Simulate start_output_devices clearing the list
        let _ = std::mem::take(&mut *drm_stopped.write().await);

        let device = AudioDevice::new("System Audio".to_string(), DeviceType::Output);
        let is_drm_blocked = drm_stopped.read().await.iter().any(|d| d == &device);

        assert!(
            !is_drm_blocked,
            "after DRM clears, device should not be blocked"
        );
    }

    // ── Lifecycle of copies, the transcription sweep and clip saving ──

    async fn manager_without_devices(output: &std::path::Path) -> AudioManager {
        let db = DatabaseManager::new("sqlite::memory:", Default::default())
            .await
            .expect("in-memory database");
        let options = AudioManagerOptions {
            is_disabled: true,
            use_system_default_audio: false,
            vad_engine: VadEngineEnum::WebRtc,
            transcription_engine: Arc::new(AudioTranscriptionEngine::Disabled),
            output_path: Some(output.to_path_buf()),
            ..Default::default()
        };
        AudioManager::new(options, Arc::new(db))
            .await
            .expect("audio manager")
    }

    #[tokio::test]
    async fn dictation_reports_disabled_speech_before_opening_a_session() {
        let dir = tempfile::tempdir().unwrap();
        let manager = manager_without_devices(dir.path()).await;
        assert!(manager.dictation_engine().await.err().unwrap().to_string().contains("disabled"));
    }

    #[tokio::test]
    #[ignore = "requires cached large v3 turbo quantized and a 16 kHz mono f32le speech fixture"]
    async fn dictation_from_cold_start_shares_a_model_without_call_audio() {
        let dir = tempfile::tempdir().unwrap();
        let manager = manager_without_devices(dir.path()).await;
        manager.options.write().await.transcription_engine =
            Arc::new(AudioTranscriptionEngine::WhisperLargeV3TurboQuantized);
        assert!(manager.transcription_engine_instance().await.is_none());
        use misa_core::Language;
        manager.set_languages(vec![Language::English, Language::Hindi]).await;
        let load = std::time::Instant::now();
        let (a, b) = tokio::join!(manager.dictation_engine(), manager.dictation_engine());
        let a = a.unwrap();
        assert!(Arc::ptr_eq(&a.whisper_context().unwrap(), &b.unwrap().whisper_context().unwrap()));
        eprintln!("cold load {} ms", load.elapsed().as_millis());
        let words = std::fs::read(std::env::var("MISA_TEST_SPEECH").unwrap()).unwrap();
        let samples: Vec<f32> = words.chunks_exact(4).map(|v| f32::from_le_bytes(v.try_into().unwrap())).collect();
        for _ in 0..5 {
            let start = std::time::Instant::now();
            let mut session = a.create_session().unwrap();
            let setup = start.elapsed();
            let text = session.dictate(&samples, false, &[], None).unwrap();
            eprintln!("setup {} ms, total {} ms", setup.as_millis(), start.elapsed().as_millis());
            assert!(text.to_lowercase().contains("weekly report"));
        }
        // Release during a draft. The final pass must still produce the complete phrase.
        let cancelled = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|scope| {
            let (tx, rx) = std::sync::mpsc::channel();
            let stop = &cancelled;
            let audio = &samples;
            let model = a.clone();
            let draft = scope.spawn(move || {
                let mut session = model.create_session().unwrap();
                tx.send(()).unwrap();
                session.dictate(audio, false, &[], Some(stop))
            });
            rx.recv().unwrap();
            stop.store(true, std::sync::atomic::Ordering::Release);
            let release = std::time::Instant::now();
            assert!(draft.join().unwrap().is_err());
            eprintln!("preview stop {} ms", release.elapsed().as_millis());
            let text = a.create_session().unwrap().dictate(&samples, false, &[], None).unwrap();
            assert!(text.to_lowercase().contains("weekly report"));
            eprintln!("release with preview {} ms", release.elapsed().as_millis());
        });
    }

    fn microphone_clip(seconds: usize) -> AudioInput {
        AudioInput {
            data: Arc::new(vec![0.01; seconds * SAMPLE_RATE as usize]),
            sample_rate: SAMPLE_RATE,
            channels: 1,
            device: Arc::new(AudioDevice::new("Test Mic".to_string(), DeviceType::Input)),
            capture_timestamp: Utc::now().timestamp() as u64,
        }
    }

    async fn saved_clips(manager: &AudioManager) -> usize {
        let now = Utc::now();
        manager
            .db
            .get_reconciliation_candidate_chunks(
                now - misa_time::Duration::hours(1),
                now + misa_time::Duration::hours(1),
                10,
            )
            .await
            .expect("pending clips")
            .len()
    }

    async fn wait_for_saved_clip(manager: &AudioManager) -> bool {
        for _ in 0..100 {
            if saved_clips(manager).await == 1 {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        false
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn dropping_one_copy_leaves_the_transcription_sweep_running() {
        let dir = tempfile::tempdir().unwrap();
        let manager = manager_without_devices(dir.path()).await;
        let sweep = tokio::spawn(std::future::pending::<()>());
        let sweep_state = sweep.abort_handle();
        *manager.reconciliation_handle.write().await = Some(sweep);

        drop(manager.clone());
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!sweep_state.is_finished(), "a dropped copy ended the sweep");

        drop(manager);
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(sweep_state.is_finished(), "the last copy must end the sweep");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_clip_sent_after_a_receiver_restart_is_saved() {
        let dir = tempfile::tempdir().unwrap();
        let manager = manager_without_devices(dir.path()).await;
        let stopped = manager.start_audio_receiver_handler().await.unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        stopped.abort();
        let current = manager.start_audio_receiver_handler().await.unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;

        manager.recording_sender.send(microphone_clip(1)).unwrap();

        assert!(wait_for_saved_clip(&manager).await, "the clip has no database row");
        current.abort();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn stopping_a_receiver_mid_save_still_records_the_clip() {
        let dir = tempfile::tempdir().unwrap();
        let manager = manager_without_devices(dir.path()).await;
        let receiver = manager.start_audio_receiver_handler().await.unwrap();

        manager.recording_sender.send(microphone_clip(120)).unwrap();
        while manager.metrics.chunks_received.load(Ordering::Relaxed) == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        receiver.abort();

        assert!(wait_for_saved_clip(&manager).await, "the clip has no database row");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn stopping_audio_keeps_the_one_transcription_sweep() {
        let dir = tempfile::tempdir().unwrap();
        let manager = manager_without_devices(dir.path()).await;
        manager.options.write().await.is_disabled = false;

        manager.start_transcription_sweep().await;
        let sweep_id = || async {
            let handle = manager.reconciliation_handle.read().await;
            handle.as_ref().filter(|h| !h.is_finished()).map(|h| h.id())
        };
        let first = sweep_id().await;
        assert!(first.is_some());

        *manager.status.write().await = AudioManagerStatus::Running;
        manager.stop().await.unwrap();
        manager.start_transcription_sweep().await;
        assert_eq!(sweep_id().await, first, "the same worker must keep running");

        manager.shutdown().await.unwrap();
        assert!(sweep_id().await.is_none(), "shutdown must end the worker");
    }

    #[tokio::test]
    async fn the_pre_roll_goes_only_to_the_device_and_rate_it_came_from() {
        let dir = tempfile::tempdir().unwrap();
        let manager = manager_without_devices(dir.path()).await;
        let mic = AudioDevice::new("Test Mic".to_string(), DeviceType::Input);
        let speakers = AudioDevice::new("Test Speakers".to_string(), DeviceType::Output);
        *manager.pending_pre_roll.lock().unwrap() = Some(crate::core::pre_roll::PreRollSamples {
            device: mic.clone(),
            sample_rate: 48_000,
            start_epoch: 1_000.0,
            samples: vec![0.1; 10],
        });

        let now = 1_001.0;
        assert!(manager.take_pre_roll_for(&speakers, 48_000, now).is_none());
        assert!(manager.take_pre_roll_for(&mic, 44_100, now).is_none());
        assert!(
            manager.take_pre_roll_for(&mic, 48_000, now).is_some(),
            "a mismatch leaves the pre-roll for its own device"
        );
        assert!(manager.take_pre_roll_for(&mic, 48_000, now).is_none(), "it is taken once");
        manager.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn a_pre_roll_that_waited_too_long_is_dropped_for_every_device() {
        let dir = tempfile::tempdir().unwrap();
        let manager = manager_without_devices(dir.path()).await;
        let mic = AudioDevice::new("Test Mic".to_string(), DeviceType::Input);
        let kept = crate::core::pre_roll::PreRollSamples {
            device: mic.clone(),
            sample_rate: 10,
            start_epoch: 1_000.0,
            samples: vec![0.1; 10],
        };
        // The pre-roll ends at 1001: it is still usable 5 s later, not after.
        *manager.pending_pre_roll.lock().unwrap() = Some(kept.clone());
        assert!(manager.take_pre_roll_for(&mic, 10, 1_006.0).is_some());

        *manager.pending_pre_roll.lock().unwrap() = Some(kept);
        assert!(manager.take_pre_roll_for(&mic, 10, 1_006.5).is_none());
        assert!(
            manager.pending_pre_roll.lock().unwrap().is_none(),
            "a stale pre-roll is not left for a later device start"
        );
        manager.shutdown().await.unwrap();
    }
}
