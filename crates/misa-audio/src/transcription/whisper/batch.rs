use super::detect_language;
use super::language_parts::{join_same_language, part_language, split_at_pauses};
use crate::transcription::VocabularyEntry;
use anyhow::Result;
use misa_core::Language;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use tracing::debug;
use whisper_rs::{FullParams, SamplingStrategy, WhisperState};

/// Minimum RMS energy threshold for audio to be worth transcribing.
/// Below this, the audio is near-silent and Whisper tends to hallucinate
/// phantom text like "Thank you." or "So, let's go."
/// Value calibrated against: silence (RMS=0.0), ambient noise at 0.01 amplitude (RMS~0.007),
/// white noise at 0.1 amplitude (RMS~0.071), normal speech (RMS~0.05-0.3).
const MIN_RMS_ENERGY: f32 = 0.015;

/// The speech model takes 16 kHz mono audio.
pub(super) const SAMPLES_PER_SECOND: usize = 16_000;

/// Energy of the loudest second. The average over a whole clip is too low when
/// someone speaks briefly between pauses, and a clip judged silent is deleted.
fn loudest_second_rms(audio: &[f32]) -> f32 {
    audio
        .chunks(SAMPLES_PER_SECOND)
        .map(|second| (second.iter().map(|s| s * s).sum::<f32>() / second.len() as f32).sqrt())
        .fold(0.0, f32::max)
}

/// One stretch of text and where it was heard, in seconds from the start of
/// the audio given to whisper.
#[derive(Debug, Clone, PartialEq)]
pub struct TimedText {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

/// Joins timed texts into one transcript, with a space where whisper left none.
pub fn join_timed(parts: &[TimedText]) -> String {
    let mut transcript = String::new();
    for part in parts {
        if !transcript.is_empty() && !part.text.starts_with(char::is_whitespace) {
            transcript.push(' ');
        }
        transcript.push_str(&part.text);
    }
    transcript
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
    Ok(join_timed(
        &process_with_whisper_timed(audio, &[], languages, whisper_state, vocabulary).await?,
    ))
}

/// Like [`process_with_whisper`], but keeps each whisper segment with its time,
/// so a caller can tell which part of the audio each piece of text came from.
///
/// `pieces` tile `audio` where each piece may hold its own language, such as
/// one speaker's turn; the language may change only at their edges or at a
/// pause inside one. Empty means the whole audio is one piece.
pub async fn process_with_whisper_timed(
    audio: &[f32],
    pieces: &[Range<usize>],
    languages: Vec<Language>,
    whisper_state: &mut WhisperState,
    vocabulary: &[VocabularyEntry],
) -> Result<Vec<TimedText>> {
    // Call recording keeps its existing energy policy. User-triggered
    // dictation checks for quiet speech separately before decoding.
    if loudest_second_rms(audio) < MIN_RMS_ENERGY {
        return Ok(Vec::new());
    }
    recognize(audio, pieces, languages, whisper_state, vocabulary, false, None)
}

/// None checks quiet audio, true checks all audio, false skips detection.
/// Exact silence is never useful input, even when detection is disabled.
pub fn dictation_has_speech(audio: &[f32], detection: Option<bool>) -> Result<bool> {
    use webrtc_vad::{SampleRate, Vad, VadMode};
    let energy = loudest_second_rms(audio);
    if energy == 0.0 { return Ok(false); }
    if detection == Some(false) || (detection.is_none() && energy >= MIN_RMS_ENERGY) {
        return Ok(true);
    }
    let mut vad = Vad::new_with_rate_and_mode(SampleRate::Rate16kHz, VadMode::Quality);
    let mut voiced = 0;
    for frame in audio.chunks_exact(320) {
        let mut pcm = [0i16; 320];
        for (out, sample) in pcm.iter_mut().zip(frame) {
            *out = (*sample * 32767.0) as i16;
        }
        if vad.is_voice_segment(&pcm).map_err(|_| anyhow::anyhow!("Cannot inspect the speech frame."))? {
            voiced += 1;
            if voiced >= 5 { return Ok(true); }
        }
    }
    Ok(false)
}

pub(crate) fn recognize(
    audio: &[f32],
    pieces: &[Range<usize>],
    languages: Vec<Language>,
    whisper_state: &mut WhisperState,
    vocabulary: &[VocabularyEntry],
    translate: bool,
    cancelled: Option<&AtomicBool>,
) -> Result<Vec<TimedText>> {
    if cancelled.is_some_and(|flag| flag.load(Ordering::Acquire)) { anyhow::bail!("Transcription cancelled"); }
    let mut parts = Vec::new();
    for (language, range) in language_runs(audio, pieces, &languages, |part| language_probabilities(part, whisper_state))? {
        let offset = range.start as f64 / SAMPLES_PER_SECOND as f64;
        for mut part in transcribe_in_language(&audio[range], language, whisper_state, vocabulary, translate, cancelled)? {
            part.start += offset;
            part.end += offset;
            parts.push(part);
        }
    }
    Ok(parts)
}

/// Whether whisper's text is a decoding loop rather than speech: one character
/// written over and over ("IIIIIIIII"), or one word five or more times in a row.
/// Whisper's own loop check only runs on outputs longer than 32 tokens, so
/// short loops pass it.
fn is_repetition_loop(text: &str) -> bool {
    let mut run = 0;
    let mut previous = None;
    for c in text.chars().filter(|c| c.is_alphanumeric()) {
        run = if Some(c) == previous { run + 1 } else { 1 };
        previous = Some(c);
        if run >= 6 && !c.is_ascii_digit() {
            return true;
        }
    }
    let words: Vec<String> = text
        .split_whitespace()
        .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase())
        .filter(|w| !w.is_empty())
        .collect();
    words.windows(5).any(|w| w.iter().all(|x| x == &w[0]))
}

/// The language of each stretch of `audio`, in order and without gaps.
///
/// Whisper takes one language per run and writes everything in it. With two or
/// more `languages` named, each short part gets its own; parts end at the edges
/// of `pieces` and at pauses inside them. With none named the audio keeps one
/// language: over all of whisper's languages, a few seconds of speech are too
/// little to tell and come out as Russian or Urdu.
fn language_runs(
    audio: &[f32],
    pieces: &[Range<usize>],
    languages: &[Language],
    mut detect: impl FnMut(&[f32]) -> Result<Vec<f32>>,
) -> Result<Vec<(Option<&'static str>, Range<usize>)>> {
    if let [language] = languages {
        return Ok(vec![(Some(language.as_lang_code()), 0..audio.len())]);
    }
    let whole_probabilities = detect(audio)?;
    let main = detect_language(whole_probabilities.clone(), languages.to_vec());
    let Some(main_language) = main.filter(|_| languages.len() > 1) else {
        return Ok(vec![(main, 0..audio.len())]);
    };
    let whole = [0..audio.len()];
    let pieces = if pieces.is_empty() { &whole[..] } else { pieces };
    let mut parts = Vec::new();
    for range in pieces.iter().flat_map(|piece| {
        split_at_pauses(&audio[piece.clone()])
            .into_iter()
            .map(move |r| piece.start + r.start..piece.start + r.end)
    }) {
        let part = &audio[range.clone()];
        let language = if loudest_second_rms(part) < MIN_RMS_ENERGY {
            None
        } else {
            let probabilities = if range == (0..audio.len()) {
                &whole_probabilities
            } else {
                &detect(part)?
            };
            Some(part_language(probabilities, main_language, languages))
        };
        parts.push((language, range));
    }
    Ok(join_same_language(parts, main_language)
        .into_iter()
        .map(|(language, range)| (Some(language), range))
        .collect())
}

/// Whisper's probability for each language id, from the first 30 seconds.
fn language_probabilities(audio: &[f32], whisper_state: &mut WhisperState) -> Result<Vec<f32>> {
    whisper_state.pcm_to_mel(&at_least_one_second(audio), 2)?;
    let (_, probabilities) = whisper_state.lang_detect(0, 2)?;
    Ok(probabilities)
}

/// Whisper refuses audio shorter than a second.
fn at_least_one_second(audio: &[f32]) -> Vec<f32> {
    let mut audio = audio.to_vec();
    if audio.len() < SAMPLES_PER_SECOND {
        audio.resize(SAMPLES_PER_SECOND, 0.0);
    }
    audio
}

fn transcribe_in_language(
    audio: &[f32],
    language: Option<&str>,
    whisper_state: &mut WhisperState,
    vocabulary: &[VocabularyEntry],
    translate: bool,
    cancelled: Option<&AtomicBool>,
) -> Result<Vec<TimedText>> {
    let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
    if let Some(flag) = cancelled {
        if flag.load(Ordering::Acquire) { anyhow::bail!("Transcription cancelled"); }
        unsafe extern "C" fn stopped(data: *mut std::ffi::c_void) -> bool {
            // SAFETY: only installed with the borrowed flag below.
            unsafe { &*data.cast::<AtomicBool>() }.load(Ordering::Acquire)
        }
        // SAFETY: full() runs synchronously and finishes its callbacks before
        // returning. The borrowed flag lives through the call and is only read.
        unsafe {
            params.set_abort_callback_user_data(std::ptr::from_ref(flag).cast_mut().cast());
            params.set_abort_callback(Some(stopped));
        }
    }

    let audio = at_least_one_second(audio);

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

    params.set_language(language);
    params.set_debug_mode(false);
    params.set_translate(translate);

    // Set initial_prompt from vocabulary to bias Whisper toward custom words
    if !vocabulary.is_empty() {
        let prompt: String = vocabulary
            .iter()
            .map(|v| v.replacement.as_deref().unwrap_or(&v.word))
            .collect::<Vec<_>>()
            .join(", ");
        // Truncate to ~800 chars to stay within Whisper's 224 token limit
        let prompt = &prompt[..prompt.floor_char_boundary(800)];
        anyhow::ensure!(!prompt.contains('\0'), "Remove null characters from speech vocabulary.");
        params.set_initial_prompt(prompt);
    }

    whisper_state
        .full(params, &audio)
        .map_err(|e| anyhow::anyhow!("failed to run whisper model: {}", e))?;

    let num_segments = whisper_state.full_n_segments();

    let mut parts = Vec::new();
    for i in 0..num_segments {
        if let Some(segment) = whisper_state.get_segment(i) {
            if let Ok(text) = segment.to_str() {
                if is_repetition_loop(text) {
                    debug!("dropped a whisper segment that repeats itself");
                    continue;
                }
                parts.push(TimedText {
                    // whisper counts in hundredths of a second
                    start: segment.start_timestamp() as f64 / 100.0,
                    end: segment.end_timestamp() as f64 / 100.0,
                    text: text.to_string(),
                });
            }
        }
    }

    Ok(parts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detection_controls_do_not_send_silence_to_the_decoder() {
        for choice in [None, Some(false), Some(true)] {
            assert!(!dictation_has_speech(&[0.; 16000], choice).unwrap());
        }
        assert!(dictation_has_speech(&[0.00001; 16000], Some(false)).unwrap());
        assert!(!dictation_has_speech(&[0.00001; 16000], None).unwrap());
    }

    #[test]
    fn detect_only_distinct_language_ranges() {
        let n = 6 * SAMPLES_PER_SECOND;
        let both = [Language::English, Language::Hindi];
        let mut audio = vec![0.1; n + 1];
        let check = |clip: &[f32], pieces: &[Range<usize>], languages: &[Language], expected: usize| {
            let mut calls = 0;
            let runs = language_runs(clip, pieces, languages, |_| {
                calls += 1;
                Ok(vec![1.0])
            }).unwrap();
            assert_eq!(runs, vec![(Some("en"), 0..clip.len())]);
            assert_eq!(calls, expected);
        };
        check(&audio[..n], &[], &both, 1);
        check(&audio[..n], &[0..n], &both, 1);
        check(&audio[..n], &[], &both[..1], 0);
        check(&audio[..n], &[], &[], 1);
        check(&audio, &[], &both, 3);
        let halves = [0..n/2, n/2..n];
        check(&audio[..n], &halves, &both, 3);
        audio[..n/2].fill(0.0);
        check(&audio[..n], &halves, &both, 2);
    }

    #[test]
    fn brief_speech_in_a_quiet_clip_is_worth_transcribing() {
        let mut clip = vec![0.0_f32; 30 * SAMPLES_PER_SECOND];
        clip[10 * SAMPLES_PER_SECOND..12 * SAMPLES_PER_SECOND].fill(0.05);
        assert!(loudest_second_rms(&clip) >= MIN_RMS_ENERGY);
    }

    #[test]
    fn a_decoding_loop_is_not_speech() {
        assert!(is_repetition_loop(" IIIIIIIII"));
        assert!(is_repetition_loop(" the the the the the"));
        assert!(is_repetition_loop(" Okay. Okay. Okay. Okay. Okay."));
    }

    #[test]
    fn ordinary_speech_is_not_a_loop() {
        assert!(!is_repetition_loop(" I will send you the report by tomorrow."));
        assert!(!is_repetition_loop(" no, no, no, wait"));
        assert!(!is_repetition_loop(" call me at 1000000"));
        assert!(!is_repetition_loop(" आपने बजट देख लिया"));
        assert!(!is_repetition_loop(" Zzz, hmm."));
    }

    #[test]
    fn joined_text_gets_a_space_only_where_whisper_left_none() {
        let part = |text: &str| TimedText { start: 0.0, end: 1.0, text: text.into() };
        assert_eq!(join_timed(&[part(" Hello"), part("there"), part(" again")]), " Hello there again");
        assert_eq!(join_timed(&[]), "");
    }

    #[test]
    fn steady_room_noise_is_not_worth_transcribing() {
        let clip = vec![0.007_f32; 30 * SAMPLES_PER_SECOND];
        assert!(loudest_second_rms(&clip) < MIN_RMS_ENERGY);
    }
}
