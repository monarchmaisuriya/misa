//! Decides which characters of a text may be typed into another app, and how
//! a model's reply is cut down to a continuation that fits after the cursor.

const REPEAT_CHECK_CHARS: usize = 80;

fn is_unsafe_to_type(c: char) -> bool {
    // The bidi overrides and isolates are not control characters to Unicode,
    // but they reorder the text shown around them.
    c.is_control() || matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

pub fn clean_for_insert(text: &str, allow_line_breaks: bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\t' => out.push(' '),
            '\r' | '\n' => {
                if c == '\r' && chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push(if allow_line_breaks { '\n' } else { ' ' });
            }
            c if is_unsafe_to_type(c) => {}
            c => out.push(c),
        }
    }
    out
}

fn last_chars(text: &str, count: usize) -> &str {
    match text.char_indices().rev().nth(count.saturating_sub(1)) {
        Some((start, _)) if count > 0 => &text[start..],
        _ => text,
    }
}

fn without_repeat<'a>(before: &str, reply: &'a str) -> &'a str {
    let current_line = before.rsplit('\n').next().unwrap_or("");
    let tail = last_chars(before, REPEAT_CHECK_CHARS);
    let mut candidates = [current_line, tail];
    candidates.sort_by_key(|candidate| std::cmp::Reverse(candidate.len()));
    for candidate in candidates {
        if candidate.trim().is_empty() {
            continue;
        }
        if let Some(rest) = reply.strip_prefix(candidate) {
            return rest;
        }
    }
    // A model often starts its reply with the whole word being typed.
    let word = before.rsplit(char::is_whitespace).next().unwrap_or("");
    if word.chars().count() >= 2 {
        if let Some(rest) = reply.strip_prefix(word) {
            return rest;
        }
    }
    reply
}

fn without_wrapping_quotes(reply: &str) -> &str {
    let core = reply.trim();
    let mut chars = core.chars();
    let (Some(open), Some(close)) = (chars.next(), chars.next_back()) else {
        return reply;
    };
    let inner = chars.as_str();
    let wraps = match (open, close) {
        // A straight quote inside means the outer two are not one pair.
        ('"', '"') | ('\'', '\'') | ('`', '`') => !inner.contains(open),
        ('\u{201C}', '\u{201D}') | ('\u{2018}', '\u{2019}') => true,
        _ => false,
    };
    if wraps {
        inner
    } else {
        reply
    }
}

fn first_words(text: &str, max_words: usize) -> &str {
    let mut words = 0;
    let mut in_word = false;
    for (index, c) in text.char_indices() {
        if c.is_whitespace() {
            if in_word && words == max_words {
                return &text[..index];
            }
            in_word = false;
        } else if !in_word {
            if words == max_words {
                return &text[..index];
            }
            in_word = true;
            words += 1;
        }
    }
    text
}

pub fn clean_suggestion(before_cursor: &str, raw: &str, max_words: usize, single_line: bool) -> String {
    let before = clean_for_insert(before_cursor, true);
    let reply = clean_for_insert(raw, true);
    let unquoted = without_repeat(&before, &reply);
    let mut rest = without_wrapping_quotes(unquoted);
    if single_line {
        let was_wrapped = rest.len() != unquoted.len();
        rest = rest.split('\n').next().unwrap_or("");
        // A quoted first line followed by more lines only shows its quotes
        // as a pair once the other lines are gone.
        if !was_wrapped {
            rest = without_wrapping_quotes(rest);
        }
    }
    rest = first_words(rest, max_words);
    if before.ends_with(char::is_whitespace) {
        rest = rest.trim_start();
    }
    rest.trim_end().to_string()
}

pub fn first_word(suggestion: &str) -> (&str, &str) {
    let word_start = suggestion.find(|c: char| !c.is_whitespace()).unwrap_or(suggestion.len());
    let word_end = suggestion[word_start..]
        .find(char::is_whitespace)
        .map_or(suggestion.len(), |offset| word_start + offset);
    suggestion.split_at(word_end)
}

/// Puts a space before a suggestion that starts a new word. A model asked
/// for "the words that come next" often leaves the space out, and the text
/// alone does not say whether "by" after "themes" ends that word or starts
/// the next. So a space goes in after closing punctuation, and after a
/// whole word that the suggestion's first word would turn into a non-word.
/// `is_word` says whether a word is spelled right.
pub fn spaced(before: &str, suggestion: &str, is_word: &dyn Fn(&str) -> bool) -> String {
    let starts_word = suggestion.chars().next().is_some_and(char::is_alphanumeric);
    let Some(last) = before.chars().next_back().filter(|_| starts_word) else {
        return suggestion.to_string();
    };
    let new_word = if matches!(last, '.' | ',' | ';' | ':' | '!' | '?' | ')') {
        true
    } else if last.is_alphanumeric() {
        let is_part = |c: char| c.is_alphanumeric() || c == '\'';
        let typed = &before[before.rfind(|c| !is_part(c)).map_or(0, |at| at + 1)..];
        let next = &suggestion[..suggestion.find(|c| !is_part(c)).unwrap_or(suggestion.len())];
        is_word(typed) && !is_word(&format!("{typed}{next}"))
    } else {
        false
    };
    if new_word {
        format!(" {suggestion}")
    } else {
        suggestion.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_suggestion_that_starts_a_new_word_gets_a_space() {
        let is_word = |word: &str| ["themes", "the", "there", "island", "don't"].contains(&word);
        assert_eq!(spaced("floating themes", "by adjusting", &is_word), " by adjusting");
        // The rest of a word being typed joins it.
        assert_eq!(spaced("floating isl", "and themes", &is_word), "and themes");
        assert_eq!(spaced("over the", "re it is", &is_word), "re it is");
        assert_eq!(spaced("I don", "'t know", &is_word), "'t know");
        assert_eq!(spaced("Done.", "Next up", &is_word), " Next up");
        assert_eq!(spaced("themes", ", and more", &is_word), ", and more");
        assert_eq!(spaced("themes ", "by", &is_word), "by");
        assert_eq!(spaced("themes", " by", &is_word), " by");
        assert_eq!(spaced("", "Hello", &is_word), "Hello");
        assert_eq!(spaced("themes", "", &is_word), "");
    }

    #[test]
    fn insert_turns_tabs_and_line_breaks_into_spaces() {
        assert_eq!(clean_for_insert("a\tb", false), "a b");
        assert_eq!(clean_for_insert("a\r\nb\rc\nd", false), "a b c d");
    }

    #[test]
    fn insert_normalises_line_breaks_when_allowed() {
        assert_eq!(clean_for_insert("a\r\nb\rc\nd", true), "a\nb\nc\nd");
    }

    #[test]
    fn insert_removes_escape_nul_delete_and_bidi_controls() {
        assert_eq!(clean_for_insert("\u{1b}[31mred\0\u{7f}", false), "[31mred");
        assert_eq!(clean_for_insert("a\u{202E}b\u{2066}c\u{2069}\u{202A}", true), "abc");
    }

    #[test]
    fn insert_keeps_multi_byte_and_right_to_left_text() {
        assert_eq!(clean_for_insert("héllo שלום {x} 100%", false), "héllo שלום {x} 100%");
        assert_eq!(clean_for_insert("", true), "");
    }

    #[test]
    fn insert_handles_a_very_long_text() {
        let long = "é\t".repeat(50_000);
        assert_eq!(clean_for_insert(&long, false).chars().count(), 100_000);
    }

    #[test]
    fn suggestion_is_cut_to_the_word_limit() {
        assert_eq!(clean_suggestion("Hello ", "world and more", 2, true), "world and");
        assert_eq!(clean_suggestion("a ", "one   two three", 2, true), "one   two");
        assert_eq!(clean_suggestion("a ", "one two", 0, true), "");
        assert_eq!(clean_suggestion("a ", "one two", usize::MAX, true), "one two");
    }

    #[test]
    fn suggestion_drops_a_repeat_of_the_text_before_the_cursor() {
        assert_eq!(clean_suggestion("The quick brown", "The quick brown fox jumps", 10, true), " fox jumps");
        assert_eq!(clean_suggestion("Hel", "Hello there", 5, true), "lo there");
    }

    #[test]
    fn suggestion_drops_a_repeat_of_the_word_being_typed() {
        assert_eq!(clean_suggestion("use the mcp ri", "right, it works", 8, true), "ght, it works");
        assert_eq!(clean_suggestion("go to the", "there is", 8, true), "re is");
        // One letter is too little to call a repeat, and a finished word is not being typed.
        assert_eq!(clean_suggestion("it is a", "apple pie", 8, true), "apple pie");
        assert_eq!(clean_suggestion("go to the ", "the shop", 8, true), "the shop");
    }

    #[test]
    fn suggestion_drops_a_repeat_of_the_current_line() {
        assert_eq!(clean_suggestion("first line\nDear team", "Dear team, thanks", 10, true), ", thanks");
    }

    #[test]
    fn suggestion_drops_a_repeat_of_only_the_last_eighty_chars() {
        let before = format!("{}the end is near", "word ".repeat(30));
        let tail: String = before.chars().skip(before.chars().count() - 80).collect();
        let raw = format!("{tail} indeed");
        assert_eq!(clean_suggestion(&before, &raw, 10, true), " indeed");
    }

    #[test]
    fn suggestion_loses_one_pair_of_wrapping_quotes() {
        assert_eq!(clean_suggestion("Say: ", "\"hello there\"", 10, true), "hello there");
        assert_eq!(clean_suggestion("x ", "`ls -la`", 5, true), "ls -la");
        assert_eq!(clean_suggestion("x ", "\u{201C}hi\u{201D}", 5, true), "hi");
        assert_eq!(clean_suggestion("", "\"a\" and \"b\"", 10, true), "\"a\" and \"b\"");
        assert_eq!(clean_suggestion("x ", "\"", 5, true), "\"");
    }

    #[test]
    fn suggestion_loses_quotes_around_its_first_line_when_single_line() {
        assert_eq!(clean_suggestion("Hello ", "\"there my friend\"\nmore", 5, true), "there my friend");
        assert_eq!(clean_suggestion("Hello ", "\"one\ntwo\"", 5, true), "one");
        assert_eq!(clean_suggestion("Hello ", "\"one\"\ntwo", 5, false), "\"one\"\ntwo");
    }

    #[test]
    fn suggestion_stops_at_the_first_line_break_only_when_single_line() {
        assert_eq!(clean_suggestion("x ", "one\ntwo", 10, true), "one");
        assert_eq!(clean_suggestion("x ", "one\r\ntwo", 10, false), "one\ntwo");
    }

    #[test]
    fn suggestion_spacing_follows_the_text_before_the_cursor() {
        assert_eq!(clean_suggestion("hi ", "  there ", 5, true), "there");
        assert_eq!(clean_suggestion("hel", "lo world", 5, true), "lo world");
        assert_eq!(clean_suggestion("hello", " world", 5, true), " world");
    }

    #[test]
    fn suggestion_is_empty_when_nothing_useful_is_left() {
        assert_eq!(clean_suggestion("x", "", 5, true), "");
        assert_eq!(clean_suggestion("x", "\u{1b}\0 \n ", 5, true), "");
        assert_eq!(clean_suggestion("same text", "same text", 5, true), "");
        assert_eq!(clean_suggestion("", "", 5, false), "");
    }

    #[test]
    fn suggestion_handles_right_to_left_and_very_long_replies() {
        assert_eq!(clean_suggestion("שלום ", "עולם טוב", 1, true), "עולם");
        let long = "héllo ".repeat(100_000);
        assert_eq!(clean_suggestion("x ", &long, 3, true), "héllo héllo héllo");
        assert_eq!(clean_suggestion("x ", "\u{202E}evil\u{1b}[0m 100% {y}", 5, true), "evil[0m 100% {y}");
    }

    #[test]
    fn first_word_keeps_leading_space_with_the_word() {
        assert_eq!(first_word(" world and more"), (" world", " and more"));
        assert_eq!(first_word("héllo wörld"), ("héllo", " wörld"));
        assert_eq!(first_word("עולם טוב"), ("עולם", " טוב"));
    }

    #[test]
    fn first_word_of_one_word_or_nothing() {
        assert_eq!(first_word("word"), ("word", ""));
        assert_eq!(first_word(""), ("", ""));
        assert_eq!(first_word("  \n"), ("  \n", ""));
    }

    #[test]
    fn first_word_of_a_very_long_text() {
        let long = "é".repeat(100_000);
        assert_eq!(first_word(&long), (long.as_str(), ""));
    }
}
