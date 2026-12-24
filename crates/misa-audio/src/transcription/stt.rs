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

use super::whisper::batch::{join_timed, TimedText};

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

    let mut pieces = Vec::new();
    while let Some(segment) = segments.recv().await {
        pieces.push(segment);
    }
    if pieces.is_empty() {
        return Ok(());
    }

    // Whisper hears all of this chunk's speech in one pass. A piece of one or
    // two seconds heard alone has too little context: whisper guesses the
    // wrong language and writes filler such as "you" or "Yeah." for a cough.
    let lengths: Vec<usize> = pieces.iter().map(|p| p.samples.len()).collect();
    let started = std::time::Instant::now();
    let texts = session
        .transcribe_timed(&joined_speech(&pieces), &piece_ranges(&lengths))
        .await
        .map(|parts| texts_for_pieces(&lengths, &parts));
    metrics.record_transcription_time(started.elapsed());

    for (i, segment) in pieces.into_iter().enumerate() {
        let text = match &texts {
            Ok(texts) => Ok(texts[i].clone()),
            Err(e) => {
                error!("STT error for input {}: {:?}", audio.device, e);
                Err(e.to_string())
            }
        };
        let result = piece_result(segment, audio.device.clone(), file_path.clone(), timestamp, text);
        if output_sender.send(result).is_err() {
            break;
        }
    }

    Ok(())
}

/// Silence placed between speech pieces, so whisper hears a pause there.
const PIECE_GAP_SAMPLES: usize = SAMPLE_RATE as usize / 5;

/// The speech pieces one after another, with a short silence between them.
fn joined_speech(pieces: &[SpeechSegment]) -> Vec<f32> {
    let mut audio = Vec::new();
    for (i, piece) in pieces.iter().enumerate() {
        if i > 0 {
            audio.resize(audio.len() + PIECE_GAP_SAMPLES, 0.0);
        }
        audio.extend_from_slice(&piece.samples);
    }
    audio
}

/// Where each piece sits in [`joined_speech`], each with the pause after it, so
/// together they cover all of it. Speakers can change language between turns.
fn piece_ranges(lengths: &[usize]) -> Vec<std::ops::Range<usize>> {
    let mut ranges = Vec::with_capacity(lengths.len());
    let mut at = 0;
    for (i, &len) in lengths.iter().enumerate() {
        let end = at + len + if i + 1 < lengths.len() { PIECE_GAP_SAMPLES } else { 0 };
        ranges.push(at..end);
        at = end;
    }
    ranges
}

/// The text for each piece of [`joined_speech`], given the pieces' lengths in
/// samples. Each whisper segment goes to the piece it overlaps most; one that
/// overlaps none goes to the nearest piece.
fn texts_for_pieces(lengths: &[usize], parts: &[TimedText]) -> Vec<String> {
    let rate = SAMPLE_RATE as f64;
    let mut spans = Vec::with_capacity(lengths.len());
    let mut at = 0usize;
    for (i, &len) in lengths.iter().enumerate() {
        if i > 0 {
            at += PIECE_GAP_SAMPLES;
        }
        spans.push((at as f64 / rate, (at + len) as f64 / rate));
        at += len;
    }
    let mut assigned: Vec<Vec<TimedText>> = vec![Vec::new(); lengths.len()];
    for part in parts {
        let overlap = |&(s, e): &(f64, f64)| (part.end.min(e) - part.start.max(s)).max(0.0);
        let distance = |&(s, e): &(f64, f64)| {
            let middle = (part.start + part.end) / 2.0;
            if middle < s { s - middle } else if middle > e { middle - e } else { 0.0 }
        };
        let best = (0..spans.len()).max_by(|&a, &b| {
            overlap(&spans[a])
                .total_cmp(&overlap(&spans[b]))
                .then(distance(&spans[b]).total_cmp(&distance(&spans[a])))
        });
        if let Some(best) = best {
            assigned[best].push(part.clone());
        }
    }
    assigned.iter().map(|parts| join_timed(parts)).collect()
}

fn piece_result(
    segment: SpeechSegment,
    device: Arc<AudioDevice>,
    path: String,
    timestamp: u64,
    text: std::result::Result<String, String>,
) -> TranscriptionResult {
    let (transcription, error, speaker_embedding) = match text {
        Ok(text) => (Some(text), None, segment.embedding.clone()),
        Err(e) => (None, Some(e), Vec::new()),
    };
    TranscriptionResult {
        input: AudioInput {
            data: Arc::new(segment.samples),
            sample_rate: segment.sample_rate,
            channels: 1,
            device,
            capture_timestamp: timestamp,
        },
        transcription,
        path,
        timestamp,
        error,
        speaker_embedding,
        start_time: segment.start,
        end_time: segment.end,
        diarization_provider: None,
        diarization_segments: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(start: f64, end: f64, text: &str) -> TimedText {
        TimedText { start, end, text: text.into() }
    }

    #[test]
    fn pieces_are_heard_together_with_a_pause_between() {
        let piece = |n: usize, v: f32| SpeechSegment {
            start: 0.0,
            end: 0.0,
            samples: vec![v; n],
            speaker: String::new(),
            embedding: Vec::new(),
            sample_rate: SAMPLE_RATE,
        };
        let audio = joined_speech(&[piece(100, 0.5), piece(50, 0.25)]);
        assert_eq!(audio.len(), 100 + PIECE_GAP_SAMPLES + 50);
        assert!(audio[100..100 + PIECE_GAP_SAMPLES].iter().all(|&s| s == 0.0));
        assert_eq!(audio[100 + PIECE_GAP_SAMPLES], 0.25);
    }

    #[test]
    fn piece_ranges_cover_the_joined_audio_without_gaps() {
        let ranges = piece_ranges(&[100, 50, 30]);
        assert_eq!(
            ranges,
            vec![0..100 + PIECE_GAP_SAMPLES, 100 + PIECE_GAP_SAMPLES..150 + 2 * PIECE_GAP_SAMPLES,
                150 + 2 * PIECE_GAP_SAMPLES..180 + 2 * PIECE_GAP_SAMPLES]
        );
    }

    #[test]
    fn each_segment_goes_to_the_piece_it_overlaps_most() {
        // Pieces of 6 s and 1.5 s; the second starts at 6.2 s after the pause.
        let lengths = [6 * 16_000, 24_000];
        let texts = texts_for_pieces(
            &lengths,
            &[part(0.0, 3.0, " Hello,"), part(3.0, 6.1, " see you"), part(6.0, 7.7, " Did you check?")],
        );
        assert_eq!(texts, vec![" Hello, see you", " Did you check?"]);
    }

    #[test]
    fn a_segment_outside_every_piece_goes_to_the_nearest() {
        let lengths = [16_000, 16_000];
        let texts = texts_for_pieces(&lengths, &[part(2.5, 3.0, " late"), part(1.02, 1.08, " gap")]);
        assert_eq!(texts, vec![" gap", " late"]);
    }

    #[test]
    fn a_piece_with_no_segment_gets_no_text() {
        let texts = texts_for_pieces(&[16_000, 16_000], &[part(0.0, 0.9, " only")]);
        assert_eq!(texts, vec![" only", ""]);
    }
}
