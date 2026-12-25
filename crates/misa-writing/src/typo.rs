//! Decides which just-typed word is worth a spelling check, how a fix keeps
//! the word's capital letter, and which words differ between two texts.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub old: String,
    pub new: String,
}

const MAX_DIFF_WORDS: usize = 2_000;

fn is_word_char(c: char) -> bool {
    c.is_alphabetic() || c == '\'' || c == '\u{2019}'
}

pub fn finished_word(before_cursor: &str) -> Option<(usize, &str)> {
    let mut from_end = before_cursor.char_indices().rev();
    let (boundary_at, boundary) = from_end.next()?;
    if !matches!(boundary, ' ' | '.' | ',' | ';' | ':' | '!' | '?' | ')') {
        return None;
    }
    let mut word_start = boundary_at;
    for (index, c) in from_end {
        if !is_word_char(c) {
            break;
        }
        word_start = index;
    }
    let word = &before_cursor[word_start..boundary_at];
    if !word.chars().any(char::is_alphabetic) {
        return None;
    }
    Some((before_cursor[..word_start].chars().count(), word))
}

pub fn worth_checking(word: &str, at_sentence_start: bool, names: &[String]) -> bool {
    if word.chars().take(3).count() < 3 || word.chars().any(char::is_numeric) {
        return false;
    }
    let all_caps = word.chars().any(char::is_uppercase) && !word.chars().any(char::is_lowercase);
    let capitalised = word.chars().next().is_some_and(char::is_uppercase);
    if all_caps || (capitalised && !at_sentence_start) {
        return false;
    }
    let lower = word.to_lowercase();
    !names.iter().any(|name| name.to_lowercase() == lower)
}

pub fn at_sentence_start(before_word: &str) -> bool {
    let text = before_word.trim_end();
    let gap = &before_word[text.len()..];
    gap.contains(['\n', '\r']) || text.chars().next_back().is_none_or(|c| matches!(c, '.' | '!' | '?'))
}

pub fn keep_case(original: &str, fix: &str) -> String {
    let mut fix_chars = fix.chars();
    match (original.chars().next(), fix_chars.next()) {
        (Some(first), Some(fix_first)) if first.is_uppercase() => {
            fix_first.to_uppercase().chain(fix_chars).collect()
        }
        _ => fix.to_string(),
    }
}

pub fn word_changes(old: &str, new: &str) -> Vec<Change> {
    let old_words: Vec<&str> = old.split_whitespace().take(MAX_DIFF_WORDS + 1).collect();
    let new_words: Vec<&str> = new.split_whitespace().take(MAX_DIFF_WORDS + 1).collect();
    if old_words.len() > MAX_DIFF_WORDS || new_words.len() > MAX_DIFF_WORDS {
        return if old == new { Vec::new() } else { vec![Change { old: old.into(), new: new.into() }] };
    }

    // common[i][j] = length of the longest common subsequence of
    // old_words[i..] and new_words[j..], stored row by row.
    let width = new_words.len() + 1;
    let mut common = vec![0u16; (old_words.len() + 1) * width];
    for i in (0..old_words.len()).rev() {
        for j in (0..new_words.len()).rev() {
            common[i * width + j] = if old_words[i] == new_words[j] {
                common[(i + 1) * width + j + 1] + 1
            } else {
                common[(i + 1) * width + j].max(common[i * width + j + 1])
            };
        }
    }

    let mut changes = Vec::new();
    let (mut removed, mut added): (Vec<&str>, Vec<&str>) = (Vec::new(), Vec::new());
    let (mut i, mut j) = (0, 0);
    loop {
        let old_word = old_words.get(i).copied();
        let new_word = new_words.get(j).copied();
        let same = old_word.is_some() && old_word == new_word;
        if (same || (old_word.is_none() && new_word.is_none())) && !(removed.is_empty() && added.is_empty()) {
            changes.push(Change { old: removed.join(" "), new: added.join(" ") });
            removed.clear();
            added.clear();
        }
        match (old_word, new_word) {
            (None, None) => return changes,
            _ if same => {
                i += 1;
                j += 1;
            }
            (Some(word), Some(_)) if common[(i + 1) * width + j] >= common[i * width + j + 1] => {
                removed.push(word);
                i += 1;
            }
            (Some(word), None) => {
                removed.push(word);
                i += 1;
            }
            (_, Some(word)) => {
                added.push(word);
                j += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(old: &str, new: &str) -> Change {
        Change { old: old.into(), new: new.into() }
    }

    #[test]
    fn finished_word_is_the_word_before_one_boundary_char() {
        assert_eq!(finished_word("I recieve "), Some((2, "recieve")));
        assert_eq!(finished_word("don't,"), Some((0, "don't")));
        assert_eq!(finished_word("(see teh)"), Some((5, "teh")));
    }

    #[test]
    fn finished_word_offsets_count_chars_not_bytes() {
        assert_eq!(finished_word("héllo wörld."), Some((6, "wörld")));
        assert_eq!(finished_word("שלום "), Some((0, "שלום")));
        assert_eq!(finished_word("ééé שלום?"), Some((4, "שלום")));
    }

    #[test]
    fn finished_word_is_none_without_a_word_and_one_boundary() {
        for text in ["", " ", "word", "word. ", "word  ", "abc1 ", "'' ", "{}% ", "word\n", "\u{0} "] {
            assert_eq!(finished_word(text), None, "{text:?}");
        }
        assert_eq!(finished_word(&"é".repeat(100_000)), None);
    }

    #[test]
    fn plain_words_are_worth_checking() {
        assert!(worth_checking("teh", false, &[]));
        assert!(worth_checking("héllo", false, &[]));
        assert!(worth_checking("Paris", true, &[]));
        assert!(worth_checking("שלום", false, &[]));
    }

    #[test]
    fn short_numbered_and_all_caps_words_are_skipped() {
        assert!(!worth_checking("", false, &[]));
        assert!(!worth_checking("ab", false, &[]));
        assert!(!worth_checking("éé", true, &[]));
        assert!(!worth_checking("a1b", false, &[]));
        assert!(!worth_checking("NASA", true, &[]));
    }

    #[test]
    fn names_and_mid_sentence_capitals_are_skipped() {
        let names = vec!["Priya".to_string(), "ÉLODIE".to_string()];
        assert!(!worth_checking("priya", false, &names));
        assert!(!worth_checking("Élodie", true, &names));
        assert!(!worth_checking("Paris", false, &[]));
        assert!(worth_checking("paris", false, &names));
        assert!(worth_checking(&"é".repeat(100_000), false, &names));
    }

    #[test]
    fn sentence_starts_after_nothing_or_a_sentence_end() {
        assert!(at_sentence_start(""));
        assert!(at_sentence_start("Hello. "));
        assert!(at_sentence_start("Hello!  "));
        assert!(at_sentence_start("wow?"));
        assert!(at_sentence_start("   "));
    }

    #[test]
    fn sentence_starts_after_a_line_break() {
        assert!(at_sentence_start("Hello\n"));
        assert!(at_sentence_start("Hello\r\n  "));
        assert!(at_sentence_start("שלום\n"));
    }

    #[test]
    fn sentence_does_not_start_mid_sentence() {
        assert!(!at_sentence_start("Hello "));
        assert!(!at_sentence_start("Hello, "));
        assert!(!at_sentence_start("héllo\nwörld "));
        assert!(!at_sentence_start("{}% "));
        assert!(!at_sentence_start(&"é ".repeat(100_000)));
    }

    #[test]
    fn keep_case_copies_a_leading_capital() {
        assert_eq!(keep_case("Teh", "the"), "The");
        assert_eq!(keep_case("teh", "the"), "the");
        assert_eq!(keep_case("Éa", "éb"), "Éb");
        assert_eq!(keep_case("teh", "The"), "The");
    }

    #[test]
    fn keep_case_of_empty_and_caseless_words() {
        assert_eq!(keep_case("", "x"), "x");
        assert_eq!(keep_case("A", ""), "");
        assert_eq!(keep_case("שלום", "עולם"), "עולם");
        assert_eq!(keep_case("Straße", "ßa"), "SSa");
        assert_eq!(keep_case("{}", "%"), "%");
    }

    #[test]
    fn adjacent_changed_words_merge_into_one_change() {
        assert_eq!(
            word_changes("I recieve teh mail", "I receive the mail"),
            vec![change("recieve teh", "receive the")]
        );
        assert_eq!(
            word_changes("a x b y c", "a 1 b 2 c"),
            vec![change("x", "1"), change("y", "2")]
        );
    }

    #[test]
    fn added_and_removed_words_are_changes_with_one_empty_side() {
        assert_eq!(word_changes("a b c", "a c"), vec![change("b", "")]);
        assert_eq!(word_changes("a c", "a b c"), vec![change("", "b")]);
        assert_eq!(word_changes("", "héllo שלום"), vec![change("", "héllo שלום")]);
        assert_eq!(word_changes("a", ""), vec![change("a", "")]);
    }

    #[test]
    fn equal_texts_have_no_changes() {
        assert!(word_changes("", "").is_empty());
        assert!(word_changes("same  words\nhere", "same words here").is_empty());
        let long = "é ".repeat(2_000);
        assert!(word_changes(&long, &long).is_empty());
    }

    #[test]
    fn texts_over_the_word_limit_become_one_whole_change() {
        let long = "w ".repeat(2_001);
        assert_eq!(word_changes(&long, "x"), vec![change(&long, "x")]);
        assert_eq!(word_changes("x", &long), vec![change("x", &long)]);
        let at_limit = "w ".repeat(2_000);
        let other = "v ".repeat(2_000);
        assert_eq!(word_changes(&at_limit, &other).len(), 1);
    }
}
