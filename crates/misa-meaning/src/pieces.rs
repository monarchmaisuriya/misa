//! Cuts a moment's text into pieces for the search model.
//!
//! Screens repeat most of their text from one moment to the next. A piece ends
//! at a line picked by the line's own content, so a change at the top of a
//! screen does not shift every piece below it, and unchanged pieces keep their
//! key and are prepared only once. Clocks, counters and spinners change all the
//! time without changing what a screen is about, so a key ignores everything
//! but the words.

use sha2::{Digest, Sha256};

/// Change this when the rules below change: old and new pieces must not mix.
const CUTTER_VERSION: &str = "lines-2";

/// A piece may end at a picked line once it holds this many characters.
const MIN_CHARS: usize = 300;
/// A piece never holds more characters than this. The model reads 512 tokens,
/// and some screens with 1,600 characters hold more.
const MAX_CHARS: usize = 1200;
/// One line in this many is picked as a possible end.
const LINES_PER_CUT: u8 = 6;
/// Text with fewer letters or digits than this says nothing worth finding.
const MIN_WORD_CHARS: usize = 3;

/// Identifies a piece of text for one model and one way of cutting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PieceKey(pub [u8; 16]);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Piece {
    pub key: PieceKey,
    pub text: String,
}

/// The distinct pieces of `text`, in reading order.
pub fn cut_into_pieces(text: &str, model_id: &str) -> Vec<Piece> {
    let mut pieces: Vec<Piece> = Vec::new();
    let mut current = String::new();
    let mut current_chars = 0;

    let mut finish = |current: &mut String, current_chars: &mut usize| {
        let text = std::mem::take(current);
        *current_chars = 0;
        let word_chars = text.chars().filter(|c| c.is_alphanumeric());
        if word_chars.take(MIN_WORD_CHARS).count() < MIN_WORD_CHARS {
            return;
        }
        let key = piece_key(&text, model_id);
        if !pieces.iter().any(|piece| piece.key == key) {
            pieces.push(Piece { key, text });
        }
    };

    for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
        for part in split_long_line(line) {
            let part_chars = part.chars().count();
            if current_chars > 0 && current_chars + 1 + part_chars > MAX_CHARS {
                finish(&mut current, &mut current_chars);
            }
            if current_chars > 0 {
                current.push('\n');
                current_chars += 1;
            }
            current.push_str(part);
            current_chars += part_chars;
        }
        if current_chars >= MIN_CHARS && ends_a_piece(line) {
            finish(&mut current, &mut current_chars);
        }
    }
    finish(&mut current, &mut current_chars);
    pieces
}

fn ends_a_piece(line: &str) -> bool {
    Sha256::digest(words_only(line).as_bytes())[0] % LINES_PER_CUT == 0
}

/// The words of `text` in lower case, without numbers and symbols. A word is
/// split only at white space, digits and ASCII symbols, so the vowel signs of
/// scripts such as Devanagari stay part of their word.
fn words_only(text: &str) -> String {
    text.split(|c: char| c.is_whitespace() || c.is_numeric() || c.is_ascii_punctuation())
        .filter(|word| word.chars().any(char::is_alphabetic))
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn piece_key(text: &str, model_id: &str) -> PieceKey {
    let mut hash = Sha256::new();
    // A piece without words, such as a table of amounts, is told apart by its numbers.
    let words = words_only(text);
    let content = if words.is_empty() { text } else { &words };
    for part in [model_id, CUTTER_VERSION, content] {
        hash.update((part.len() as u64).to_le_bytes());
        hash.update(part.as_bytes());
    }
    let mut key = [0; 16];
    key.copy_from_slice(&hash.finalize()[..16]);
    PieceKey(key)
}

/// Splits a line longer than a piece, at spaces where it has them.
fn split_long_line(mut line: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    while let Some((limit, _)) = line.char_indices().nth(MAX_CHARS) {
        let cut = line[..limit].rfind(' ').filter(|&at| at > 0).unwrap_or(limit);
        parts.push(line[..cut].trim_end());
        line = line[cut..].trim_start();
    }
    if !line.is_empty() {
        parts.push(line);
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn cut(text: &str) -> Vec<Piece> {
        cut_into_pieces(text, "test-model")
    }

    fn screen(first_line: &str) -> String {
        let mut text = format!("{first_line}\n");
        for n in 0..400 {
            let name: String = format!("{n:03}").bytes().map(|b| (b - b'0' + b'a') as char).collect();
            text.push_str(&format!("part {name} of a long document about release plans\n"));
        }
        text
    }

    #[test]
    fn a_change_on_the_first_line_keeps_most_pieces() {
        let before: HashSet<_> = cut(&screen("draft")).iter().map(|p| p.key).collect();
        let after = cut(&screen("final, and a longer title than before"));
        let new = after.iter().filter(|p| !before.contains(&p.key)).count();
        assert!(after.len() > 10, "{} pieces", after.len());
        assert!(new <= 2, "{new} of {} pieces are new", after.len());
    }

    #[test]
    fn pieces_hold_every_line_and_stay_within_the_limit() {
        let text = screen("title");
        let pieces = cut(&text);
        let joined: Vec<_> = pieces.iter().flat_map(|p| p.text.lines()).collect();
        assert_eq!(joined, text.lines().collect::<Vec<_>>());
        assert!(pieces.iter().all(|p| p.text.chars().count() <= MAX_CHARS));
    }

    #[test]
    fn a_long_line_in_any_script_is_split_without_losing_words() {
        for word in ["pricing ", "कीमत "] {
            let line = word.repeat(1000);
            let pieces = cut(&line);
            assert!(pieces.iter().all(|p| p.text.chars().count() <= MAX_CHARS));
            assert!(pieces[0].text.ends_with(word.trim()));
        }
        // No spaces at all: still split, never inside a character.
        let pieces = cut(&"क".repeat(5000));
        assert!(pieces.iter().all(|p| p.text.chars().count() <= MAX_CHARS));
    }

    #[test]
    fn repeated_text_is_one_piece() {
        let block = "x".repeat(MAX_CHARS);
        assert_eq!(cut(&format!("{block}\n{block}")).len(), 1);
    }

    #[test]
    fn a_running_clock_or_counter_keeps_the_key() {
        let keys = |text: &str| cut(text).iter().map(|p| p.key).collect::<Vec<_>>();
        assert_eq!(keys("⠙ Building 41/220 [10:41]"), keys("⠹ building 42/220 [10:42]"));
        assert_ne!(keys("Building 41/220"), keys("Testing 41/220"));
        // The vowel sign is the only difference: "work" and "of".
        assert_ne!(keys("काम आज"), keys("कम आज"));
        assert_ne!(keys("1,200 900"), keys("1,300 700"));
    }

    #[test]
    fn text_without_words_has_no_pieces() {
        for text in ["", "  \n\n ", "--- ··· |", "ok"] {
            assert!(cut(text).is_empty(), "{text:?}");
        }
        assert_eq!(cut("ठीक है चलो").len(), 1);
    }

    #[test]
    fn another_model_gets_other_keys() {
        let key = |model| cut_into_pieces("the same words", model)[0].key;
        assert_ne!(key("a"), key("b"));
    }
}
