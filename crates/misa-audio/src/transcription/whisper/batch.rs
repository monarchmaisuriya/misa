use super::detect_language;
use crate::transcription::VocabularyEntry;
use anyhow::Result;
use misa_core::Language;
use tracing::debug;
use whisper_rs::{FullParams, SamplingStrategy, WhisperState};

/// Minimum RMS energy threshold for audio to be worth transcribing.
/// Below this, the audio is near-silent and Whisper tends to hallucinate
/// phantom text like "Thank you." or "So, let's go."
/// Value calibrated against: silence (RMS=0.0), ambient noise at 0.01 amplitude (RMS~0.007),
/// white noise at 0.1 amplitude (RMS~0.071), normal speech (RMS~0.05-0.3).
const MIN_RMS_ENERGY: f32 = 0.015;

/// The speech model takes 16 kHz mono audio.
const SAMPLES_PER_SECOND: usize = 16_000;

/// Energy of the loudest second. The average over a whole clip is too low when
/// someone speaks briefly between pauses, and a clip judged silent is deleted.
fn loudest_second_rms(audio: &[f32]) -> f32 {
    audio
        .chunks(SAMPLES_PER_SECOND)
        .map(|second| (second.iter().map(|s| s * s).sum::<f32>() / second.len() as f32).sqrt())
        .fold(0.0, f32::max)
}

/// Processes audio data using the Whisper model to generate transcriptions.
///
/// # Returns
/// A string containing the processed transcript
pub async fn process_with_whisper(
    audio: &[f32],
    languages: Vec<Language>,
    whisper_state: &mut WhisperState,
    vocabulary: &[VocabularyEntry],
) -> Result<String> {
    // Pre-check: if audio energy is too low, skip transcription entirely.
    // Whisper hallucinates on silence/near-silence (e.g. "Thank you.", "So, let's go.")
    // and its internal no_speech_prob is unreliable (reports 0.0 on pure silence).
    let rms = loudest_second_rms(audio);
    if rms < MIN_RMS_ENERGY {
        debug!(
            "loudest second has RMS {:.6}, below threshold {:.6}, skipping whisper",
            rms, MIN_RMS_ENERGY
        );
        return Ok(String::new());
    }

    let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });

    let mut audio = audio.to_vec();

    if audio.len() < 16000 {
        audio.resize(16000, 0.0);
    }

    params.set_n_threads(2);
    params.set_print_special(false);
    params.set_print_progress(false);
    params.set_print_realtime(false);
    params.set_print_timestamps(false);
    params.set_token_timestamps(false);

    // Hallucination prevention: suppress output when model detects no speech
    params.set_no_speech_thold(0.6);
    // Suppress blank/silence tokens at start of transcription
    params.set_suppress_blank(true);
    // Suppress non-speech tokens (music notes, special chars, etc.)
    params.set_suppress_nst(true);
    // Entropy threshold: high-entropy (repetitive/looping) output is suppressed
    params.set_entropy_thold(2.4);
    // Log-probability threshold: low-confidence segments are dropped
    params.set_logprob_thold(-2.0);

    whisper_state.pcm_to_mel(&audio, 2)?;
    let (_, lang_tokens) = whisper_state.lang_detect(0, 2)?;
    let lang = detect_language(lang_tokens, languages);
    params.set_language(lang);
    params.set_debug_mode(false);
    params.set_translate(false);

    // Set initial_prompt from vocabulary to bias Whisper toward custom words
    if !vocabulary.is_empty() {
        let prompt: String = vocabulary
            .iter()
            .map(|v| v.replacement.as_deref().unwrap_or(&v.word))
            .collect::<Vec<_>>()
            .join(", ");
        // Truncate to ~800 chars to stay within Whisper's 224 token limit
        let prompt = if prompt.len() > 800 {
            &prompt[..800]
        } else {
            &prompt
        };
        debug!("whisper initial_prompt: {}", prompt);
        params.set_initial_prompt(prompt);
    }

    whisper_state
        .full(params, &audio)
        .map_err(|e| anyhow::anyhow!("failed to run whisper model: {}", e))?;

    let num_segments = whisper_state.full_n_segments();

    let mut transcript = String::new();

    for i in 0..num_segments {
        if let Some(segment) = whisper_state.get_segment(i) {
            if let Ok(text) = segment.to_str() {
                transcript.push_str(text);
            }
        }
    }

    Ok(transcript)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brief_speech_in_a_quiet_clip_is_worth_transcribing() {
        let mut clip = vec![0.0_f32; 30 * SAMPLES_PER_SECOND];
        clip[10 * SAMPLES_PER_SECOND..12 * SAMPLES_PER_SECOND].fill(0.05);
        assert!(loudest_second_rms(&clip) >= MIN_RMS_ENERGY);
    }

    #[test]
    fn steady_room_noise_is_not_worth_transcribing() {
        let clip = vec![0.007_f32; 30 * SAMPLES_PER_SECOND];
        assert!(loudest_second_rms(&clip) < MIN_RMS_ENERGY);
    }
}
