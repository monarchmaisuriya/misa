use crate::core::device::AudioDevice;
use crate::metrics::AudioPipelineMetrics;
use crate::speaker::embedding::EmbeddingExtractor;
use crate::speaker::embedding_manager::EmbeddingManager;
use crate::speaker::prepare_segments;
use crate::speaker::segment::SpeechSegment;
use crate::transcription::engine::TranscriptionSession;
use crate::utils::audio::resample;
use crate::utils::ffmpeg::{get_new_file_path_with_timestamp, write_audio_to_file};
use crate::vad::VadEngine;
use anyhow::Result;
use std::path::PathBuf;
use std::{sync::Arc, sync::Mutex as StdMutex};
use tokio::sync::Mutex;
use tracing::error;

use crate::{AudioInput, TranscriptionResult};

use super::TranscriptionOutput;

pub const SAMPLE_RATE: u32 = 16000;

#[allow(clippy::too_many_arguments)]
pub async fn process_audio_input(
    audio: AudioInput,
    vad_engine: Arc<Mutex<Box<dyn VadEngine + Send>>>,
    segmentation_model_path: Option<PathBuf>,
    embedding_manager: Arc<StdMutex<EmbeddingManager>>,
    embedding_extractor: Option<Arc<StdMutex<EmbeddingExtractor>>>,
    output_path: &PathBuf,
    output_sender: &crossbeam::channel::Sender<TranscriptionResult>,
    session: &mut TranscriptionSession,
    metrics: Arc<AudioPipelineMetrics>,
    pre_written_path: Option<String>,
    filter_music: bool,
) -> Result<()> {
    // capture_timestamp is set when audio enters the channel. Used for both
    // file naming and DB storage so audio appears at the correct timeline position,
    // even when smart mode defers processing by 20+ minutes.
    let timestamp = audio.capture_timestamp;

    let audio_data = if audio.sample_rate != SAMPLE_RATE {
        resample(audio.data.as_ref(), audio.sample_rate, SAMPLE_RATE)?
    } else {
        audio.data.as_ref().to_vec()
    };

    let audio = AudioInput {
        data: Arc::new(audio_data.clone()),
        sample_rate: SAMPLE_RATE,
        channels: audio.channels,
        device: audio.device,
        capture_timestamp: audio.capture_timestamp,
    };

    let is_output_device = audio.device.device_type == crate::core::device::DeviceType::Output;
    let (mut segments, speech_ratio_ok, speech_ratio) = prepare_segments(
        &audio_data,
        vad_engine,
        segmentation_model_path.as_ref(),
        embedding_manager,
        embedding_extractor,
        &audio.device.to_string(),
        is_output_device,
        filter_music,
    )
    .await?;

    metrics.record_vad_result(speech_ratio_ok, speech_ratio);

    if !speech_ratio_ok {
        // Audio is already persisted to disk by the caller — just skip transcription
        return Ok(());
    }

    // Use the pre-written path if audio was already persisted before deferral,
    // otherwise write now (fallback for callers that don't pre-persist)
    let file_path = if let Some(path) = pre_written_path {
        path
    } else {
        let capture_dt = misa_time::DateTime::from_timestamp(timestamp as i64, 0);
        let new_file_path =
            get_new_file_path_with_timestamp(&audio.device.to_string(), output_path, capture_dt);
        if let Err(e) = write_audio_to_file(
            &audio.data.to_vec(),
            audio.sample_rate,
            &PathBuf::from(&new_file_path),
            false,
        ) {
            error!("Error writing audio to file: {:?}", e);
        }
        new_file_path
    };

    while let Some(segment) = segments.recv().await {
        let path = file_path.clone();
        let transcription_result =
            run_stt(segment, audio.device.clone(), path, timestamp, session).await?;

        if output_sender.send(transcription_result).is_err() {
            break;
        }
    }

    Ok(())
}

pub async fn run_stt(
    segment: SpeechSegment,
    device: Arc<AudioDevice>,
    path: String,
    timestamp: u64,
    session: &mut TranscriptionSession,
) -> Result<TranscriptionResult> {
    let audio = segment.samples.clone();
    let sample_rate = segment.sample_rate;
    match session.transcribe_detailed(&audio).await {
        Ok(output) => {
            let diarization_segments = offset_diarization_segments(output, segment.start);
            Ok(TranscriptionResult {
                input: AudioInput {
                    data: Arc::new(audio),
                    sample_rate,
                    channels: 1,
                    device: device.clone(),
                    capture_timestamp: timestamp,
                },
                transcription: Some(diarization_segments.transcription),
                path,
                timestamp,
                error: None,
                speaker_embedding: segment.embedding.clone(),
                start_time: segment.start,
                end_time: segment.end,
                diarization_provider: diarization_segments.diarization_provider,
                diarization_segments: diarization_segments.diarization_segments,
            })
        }
        Err(e) => {
            error!("STT error for input {}: {:?}", device, e);
            Ok(TranscriptionResult {
                input: AudioInput {
                    data: Arc::new(segment.samples),
                    sample_rate: segment.sample_rate,
                    channels: 1,
                    device: device.clone(),
                    capture_timestamp: timestamp,
                },
                transcription: None,
                path,
                timestamp,
                error: Some(e.to_string()),
                speaker_embedding: Vec::new(),
                start_time: segment.start,
                end_time: segment.end,
                diarization_provider: None,
                diarization_segments: Vec::new(),
            })
        }
    }
}

fn offset_diarization_segments(
    mut output: TranscriptionOutput,
    offset_secs: f64,
) -> TranscriptionOutput {
    if offset_secs == 0.0 {
        return output;
    }

    for segment in &mut output.diarization_segments {
        segment.start_time += offset_secs;
        segment.end_time += offset_secs;
    }

    output
}
