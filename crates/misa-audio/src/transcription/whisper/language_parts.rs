//! Finds where the spoken language changes inside one recording.

use super::batch::SAMPLES_PER_SECOND;
use misa_core::Language;
use std::ops::Range;
use whisper_rs::{get_lang_id, get_lang_str};

/// Shorter parts hold too little speech to tell the language; longer ones hide
/// a switch behind the language that is spoken most.
const MIN_PART: usize = 3 * SAMPLES_PER_SECOND;
const MAX_PART: usize = 2 * MIN_PART;

/// The stretch whose energy decides where the quietest moment is.
const PAUSE: usize = 3 * SAMPLES_PER_SECOND / 10;
const PAUSE_STEP: usize = SAMPLES_PER_SECOND / 20;

/// How much likelier than the main language another one must be. Near a tie the
/// main language, which was heard over more audio, is the better guess.
const SWITCH_FACTOR: f32 = 1.5;

/// Cuts `audio` into parts of 3 to 6 seconds, each cut at the quietest moment
/// available, so that words stay whole.
pub(super) fn split_at_pauses(audio: &[f32]) -> Vec<Range<usize>> {
    let energy = |at: usize| audio[at..at + PAUSE].iter().map(|s| s * s).sum::<f32>();
    let mut parts = Vec::new();
    let mut start = 0;
    while audio.len() - start > MAX_PART {
        // The rest must not be shorter than a part either.
        let latest = (start + MAX_PART).min(audio.len() - MIN_PART);
        let cut = (start + MIN_PART..=latest)
            .step_by(PAUSE_STEP)
            .map(|cut| (cut, energy(cut - PAUSE / 2)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map_or(latest, |(cut, _)| cut);
        parts.push(start..cut);
        start = cut;
    }
    parts.push(start..audio.len());
    parts
}

/// The language of one part: the likeliest of `languages`, unless it hardly
/// beats `main`, the language of the whole recording.
pub(super) fn part_language(
    probabilities: &[f32],
    main: &'static str,
    languages: &[Language],
) -> &'static str {
    let probability = |code: &str| {
        get_lang_id(code)
            .and_then(|id| probabilities.get(id as usize).copied())
            .unwrap_or(0.0)
    };
    languages
        .iter()
        .filter_map(|language| get_lang_id(language.as_lang_code()).and_then(get_lang_str))
        .filter(|code| probability(code) > SWITCH_FACTOR * probability(main))
        .max_by(|a, b| probability(a).total_cmp(&probability(b)))
        .unwrap_or(main)
}

/// Joins neighbouring parts of the same language, because whisper writes
/// better text with more context. A part without a language is too quiet to
/// judge; it stays with its neighbour, so no quiet word is dropped.
pub(super) fn join_same_language(
    parts: Vec<(Option<&'static str>, Range<usize>)>,
    main: &'static str,
) -> Vec<(&'static str, Range<usize>)> {
    let mut language = parts.iter().find_map(|(language, _)| *language).unwrap_or(main);
    let mut runs: Vec<(&'static str, Range<usize>)> = Vec::new();
    for (part_language, range) in parts {
        language = part_language.unwrap_or(language);
        match runs.last_mut() {
            Some((last, run)) if *last == language => run.end = range.end,
            _ => runs.push((language, range)),
        }
    }
    runs
}

#[cfg(test)]
mod tests {
    use super::*;
    use whisper_rs::get_lang_max_id;

    const HINDI_ENGLISH: [Language; 2] = [Language::Hindi, Language::English];

    fn probabilities(pairs: &[(&str, f32)]) -> Vec<f32> {
        let mut all = vec![0.0; get_lang_max_id() as usize + 1];
        for (code, probability) in pairs {
            all[get_lang_id(code).unwrap() as usize] = *probability;
        }
        all
    }

    #[test]
    fn parts_cover_the_audio_and_are_three_to_six_seconds_long() {
        for samples in [0, 100, MAX_PART, MAX_PART + 1, 30 * SAMPLES_PER_SECOND, 601 * SAMPLES_PER_SECOND + 7] {
            let parts = split_at_pauses(&vec![0.1; samples]);
            assert_eq!(parts[0].start, 0);
            assert_eq!(parts.last().unwrap().end, samples);
            assert!(parts.windows(2).all(|pair| pair[0].end == pair[1].start));
            assert!(parts.iter().all(|part| part.len() <= MAX_PART), "{samples}");
            assert!(parts.len() == 1 || parts.iter().all(|part| part.len() >= MIN_PART), "{samples}");
        }
    }

    #[test]
    fn audio_is_cut_in_the_pause_between_two_sentences() {
        let mut audio = vec![0.2; 10 * SAMPLES_PER_SECOND];
        let pause = 4 * SAMPLES_PER_SECOND..4 * SAMPLES_PER_SECOND + SAMPLES_PER_SECOND / 2;
        audio[pause.clone()].fill(0.0);
        assert!(pause.contains(&split_at_pauses(&audio)[0].end));
    }

    #[test]
    fn a_hindi_part_of_an_english_recording_is_hindi() {
        let heard = probabilities(&[("hi", 0.67), ("en", 0.22)]);
        assert_eq!(part_language(&heard, "en", &HINDI_ENGLISH), "hi");
    }

    #[test]
    fn a_near_tie_keeps_the_main_language() {
        let heard = probabilities(&[("hi", 0.45), ("en", 0.43)]);
        assert_eq!(part_language(&heard, "en", &HINDI_ENGLISH), "en");
    }

    #[test]
    fn a_language_that_was_not_named_is_never_chosen() {
        let heard = probabilities(&[("ur", 0.92), ("hi", 0.07)]);
        assert_eq!(part_language(&heard, "en", &HINDI_ENGLISH), "hi");
    }

    #[test]
    fn neighbours_with_one_language_become_one_run() {
        let parts = vec![(Some("en"), 0..3), (Some("en"), 3..6), (Some("hi"), 6..9), (Some("en"), 9..12)];
        assert_eq!(join_same_language(parts, "en"), vec![("en", 0..6), ("hi", 6..9), ("en", 9..12)]);
    }

    #[test]
    fn quiet_parts_stay_with_their_neighbour() {
        let parts = vec![(None, 0..3), (Some("hi"), 3..6), (None, 6..9), (Some("en"), 9..12), (None, 12..15)];
        assert_eq!(join_same_language(parts, "en"), vec![("hi", 0..9), ("en", 9..15)]);
        assert_eq!(join_same_language(vec![(None, 0..3)], "en"), vec![("en", 0..3)]);
    }
}
