//! Decides which phrases and names from a person's own writing are kept as
//! writing habits, and which of them are shown to a model.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

pub const MAX_ENTRIES: usize = 500;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Learned {
    pub phrases: BTreeMap<String, u32>,
    pub names: BTreeMap<String, u32>,
}

const MAX_TEXT_CHARS: usize = 5_000;
const MAX_PHRASE_CHARS: usize = 60;
const PHRASE_MIN_SIGHTINGS: u32 = 3;
const NAME_MIN_SIGHTINGS: u32 = 2;

fn drop_weakest(counts: &mut BTreeMap<String, u32>, keep: usize) {
    if counts.len() <= keep {
        return;
    }
    let mut weakest_first: Vec<(u32, String)> = counts.iter().map(|(key, count)| (*count, key.clone())).collect();
    weakest_first.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.cmp(&a.1)));
    for (_, key) in weakest_first.into_iter().take(counts.len() - keep) {
        counts.remove(&key);
    }
}

fn count_one(counts: &mut BTreeMap<String, u32>, key: String) {
    let count = counts.entry(key).or_insert(0);
    *count = count.saturating_add(1);
}

fn most_seen(counts: &BTreeMap<String, u32>, min_sightings: u32, n: usize) -> Vec<&str> {
    let mut seen: Vec<(&str, u32)> = counts
        .iter()
        .filter(|(_, count)| **count >= min_sightings)
        .map(|(key, count)| (key.as_str(), *count))
        .collect();
    // The map is in alphabetical order and the sort is stable, so equal counts stay alphabetical.
    seen.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    seen.into_iter().take(n).map(|(key, _)| key).collect()
}

fn is_private_token(token: &str) -> bool {
    token.contains('@') || token.contains("://") || token.chars().any(char::is_numeric)
}

fn ends_sentence(token: &str) -> bool {
    token
        .trim_end_matches(|c: char| !c.is_alphanumeric() && !matches!(c, '.' | '!' | '?'))
        .ends_with(['.', '!', '?'])
}

fn looks_like_name(word: &str) -> bool {
    word.chars().next().is_some_and(char::is_uppercase)
        && word.chars().filter(|c| c.is_alphabetic()).take(3).count() == 3
        && word.chars().all(|c| c.is_alphabetic() || matches!(c, '\'' | '\u{2019}' | '-'))
}

impl Learned {
    pub fn observe(&mut self, text: &str) {
        if text.chars().take(MAX_TEXT_CHARS + 1).count() > MAX_TEXT_CHARS {
            return;
        }
        for line in text.split(['\n', '\r']) {
            let mut run: Vec<String> = Vec::new();
            let mut at_sentence_start = true;
            for token in line.split_whitespace() {
                let word = token.trim_matches(|c: char| !c.is_alphanumeric());
                if is_private_token(token) {
                    run.clear();
                } else if !word.is_empty() {
                    if !at_sentence_start && looks_like_name(word) {
                        count_one(&mut self.names, word.to_string());
                    }
                    run.push(word.to_lowercase());
                    for length in [3, 4] {
                        if run.len() < length {
                            continue;
                        }
                        let phrase = run[run.len() - length..].join(" ");
                        if phrase.chars().count() < MAX_PHRASE_CHARS {
                            count_one(&mut self.phrases, phrase);
                        }
                    }
                }
                at_sentence_start = ends_sentence(token);
                if at_sentence_start {
                    run.clear();
                }
            }
        }
        drop_weakest(&mut self.phrases, MAX_ENTRIES);
        drop_weakest(&mut self.names, MAX_ENTRIES);
    }

    pub fn top_phrases(&self, n: usize) -> Vec<&str> {
        most_seen(&self.phrases, PHRASE_MIN_SIGHTINGS, n)
    }

    pub fn known_names(&self) -> Vec<String> {
        most_seen(&self.names, NAME_MIN_SIGHTINGS, usize::MAX).into_iter().map(str::to_string).collect()
    }

    pub fn prompt_lines(&self, n: usize) -> String {
        let phrases = self.top_phrases(n);
        let names = most_seen(&self.names, NAME_MIN_SIGHTINGS, n);
        let mut lines = Vec::new();
        if !phrases.is_empty() {
            lines.push(format!("Phrases this person often writes: {}", phrases.join("; ")));
        }
        if !names.is_empty() {
            lines.push(format!("Names spelt this way: {}", names.join(", ")));
        }
        lines.join("\n")
    }

    pub fn is_empty(&self) -> bool {
        self.phrases.is_empty() && self.names.is_empty()
    }

    pub fn clear(&mut self) {
        self.phrases.clear();
        self.names.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn observed(texts: &[&str]) -> Learned {
        let mut learned = Learned::default();
        for text in texts {
            learned.observe(text);
        }
        learned
    }

    fn letters_only_word(mut number: usize) -> String {
        let mut word = String::from("w");
        loop {
            word.push(char::from(b'a' + (number % 26) as u8));
            number /= 26;
            if number == 0 {
                return word;
            }
        }
    }

    #[test]
    fn observe_counts_runs_of_three_and_four_words() {
        let learned = observed(&["Thanks for your help!"]);
        let phrases: Vec<&str> = learned.phrases.keys().map(String::as_str).collect();
        assert_eq!(phrases, ["for your help", "thanks for your", "thanks for your help"]);
        assert!(learned.phrases.values().all(|count| *count == 1));
    }

    #[test]
    fn observe_keeps_phrases_inside_one_sentence() {
        assert!(observed(&["one two. three four"]).phrases.is_empty());
        assert!(observed(&["one two\nthree four"]).phrases.is_empty());
        assert!(observed(&["one two? three four! five"]).phrases.is_empty());
    }

    #[test]
    fn observe_counts_capitalised_words_away_from_a_sentence_start_as_names() {
        let learned = observed(&["I met Priya today. Priya was kind, and so was Al."]);
        assert_eq!(learned.names.get("Priya"), Some(&1));
        assert_eq!(learned.names.len(), 1);
        let multi_byte = observed(&["we saw Élodie there"]);
        assert_eq!(multi_byte.names.get("Élodie"), Some(&1));
    }

    #[test]
    fn observe_never_stores_codes_emails_or_links() {
        let learned = observed(&[
            "send it to bob@example.com right now please",
            "my code is 482913 ok then bye",
            "see https://example.com/Secret for more info",
            "ask Bob2 or Admin@corp about it",
        ]);
        assert!(learned.phrases.contains_key("send it to"));
        assert!(learned.phrases.contains_key("right now please"));
        assert!(learned.phrases.contains_key("for more info"));
        for key in learned.phrases.keys().chain(learned.names.keys()) {
            assert!(!key.contains('@') && !key.contains("://"), "{key:?}");
            assert!(!key.chars().any(|c| c.is_numeric()), "{key:?}");
            assert!(!key.to_lowercase().contains("secret"), "{key:?}");
        }
        assert!(!learned.phrases.contains_key("is ok then"));
    }

    #[test]
    fn observe_ignores_long_texts_and_long_phrases() {
        let mut learned = Learned::default();
        learned.observe(&"one two three ".repeat(400));
        assert!(learned.is_empty());
        let long_word = "a".repeat(25);
        learned.observe(&format!("{long_word} {long_word} {long_word}"));
        assert!(learned.phrases.is_empty());
        learned.observe(&"é ".repeat(2_500));
        assert!(learned.phrases.len() <= 2);
    }

    #[test]
    fn observe_survives_hostile_and_right_to_left_text() {
        let learned = observed(&["", "   ", "{}%% \u{0} \u{202E} ... !!! ---", "שלום עולם טוב מאוד"]);
        assert!(learned.phrases.contains_key("שלום עולם טוב"));
        assert!(learned.names.is_empty());
    }

    #[test]
    fn maps_never_pass_the_entry_limit_and_frequent_entries_stay() {
        let mut learned = observed(&["keep this phrase", "keep this phrase", "we saw Zed there", "we saw Zed there"]);
        for number in 0..600 {
            let word = letters_only_word(number);
            learned.observe(&format!("{word} alpha beta"));
            learned.observe(&format!("hello Name{word} there"));
        }
        assert_eq!(learned.phrases.len(), MAX_ENTRIES);
        assert_eq!(learned.names.len(), MAX_ENTRIES);
        assert_eq!(learned.phrases.get("keep this phrase"), Some(&2));
        assert_eq!(learned.names.get("Zed"), Some(&2));
    }

    #[test]
    fn weakest_entries_go_first_and_ties_go_from_the_alphabet_end() {
        let mut counts: BTreeMap<String, u32> =
            [("a", 1), ("b", 1), ("c", 2), ("d", 1)].into_iter().map(|(key, count)| (key.to_string(), count)).collect();
        drop_weakest(&mut counts, 2);
        assert_eq!(counts.keys().map(String::as_str).collect::<Vec<_>>(), ["a", "c"]);
        drop_weakest(&mut counts, 5);
        assert_eq!(counts.len(), 2);
        drop_weakest(&mut counts, 0);
        assert!(counts.is_empty());
    }

    #[test]
    fn top_phrases_need_three_sightings_and_come_most_frequent_first() {
        let mut learned = observed(&["thanks for your help", "thanks for your help"]);
        assert!(learned.top_phrases(10).is_empty());
        learned.observe("thanks for your help");
        learned.observe("thanks for your time");
        assert_eq!(learned.top_phrases(10), ["thanks for your", "for your help", "thanks for your help"]);
        assert_eq!(learned.top_phrases(1), ["thanks for your"]);
        assert!(learned.top_phrases(0).is_empty());
    }

    #[test]
    fn known_names_need_two_sightings() {
        let mut learned = observed(&["we met Priya there"]);
        assert!(learned.known_names().is_empty());
        learned.observe("then Priya and Élodie left");
        assert_eq!(learned.known_names(), ["Priya"]);
        assert!(Learned::default().known_names().is_empty());
    }

    #[test]
    fn prompt_lines_are_empty_without_anything_learned() {
        assert_eq!(Learned::default().prompt_lines(5), "");
        assert_eq!(observed(&["seen only once here", "we met Priya there"]).prompt_lines(5), "");
    }

    #[test]
    fn prompt_lines_label_phrases_and_names() {
        let text = "we met Priya there";
        let learned = observed(&[text, text, text]);
        assert_eq!(
            learned.prompt_lines(2),
            "Phrases this person often writes: met priya there; we met priya\nNames spelt this way: Priya"
        );
        let names_only = observed(&["met Priya", "met Priya"]);
        assert_eq!(names_only.prompt_lines(5), "Names spelt this way: Priya");
        assert_eq!(learned.prompt_lines(0), "");
    }

    #[test]
    fn empty_state_and_clear() {
        let mut learned = Learned::default();
        assert!(learned.is_empty());
        learned.observe("we met Priya there");
        assert!(!learned.is_empty());
        learned.clear();
        assert!(learned.is_empty());
        assert_eq!(learned, Learned::default());
    }

    #[test]
    fn learned_state_round_trips_through_json() {
        let learned = observed(&["we met Priya there"]);
        let json = serde_json::to_string(&learned).expect("serialises");
        assert_eq!(serde_json::from_str::<Learned>(&json).expect("parses"), learned);
        assert_eq!(serde_json::from_str::<Learned>("{}").expect("parses"), Learned::default());
    }
}
