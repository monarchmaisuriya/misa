//! Decides how a text looks after a case change, a line trim or a line sort,
//! and how many characters, words and lines it has.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Case {
    Upper,
    Lower,
    Title,
    Sentence,
    Camel,
    Snake,
    Kebab,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub chars: usize,
    pub words: usize,
    pub lines: usize,
}

impl Case {
    pub const ALL: [Case; 7] = [Case::Upper, Case::Lower, Case::Title, Case::Sentence, Case::Camel, Case::Snake, Case::Kebab];

    pub fn id(self) -> &'static str {
        match self {
            Case::Upper => "upper",
            Case::Lower => "lower",
            Case::Title => "title",
            Case::Sentence => "sentence",
            Case::Camel => "camel",
            Case::Snake => "snake",
            Case::Kebab => "kebab",
        }
    }

    pub fn from_id(id: &str) -> Option<Case> {
        Case::ALL.into_iter().find(|case| case.id() == id)
    }
}

pub fn change_case(case: Case, text: &str) -> String {
    match case {
        Case::Upper => text.to_uppercase(),
        Case::Lower => text.to_lowercase(),
        Case::Title => title_case(text),
        Case::Sentence => sentence_case(text),
        Case::Camel | Case::Snake | Case::Kebab => text
            .split('\n')
            .map(|line| {
                // A "\r" before the line break is kept so "\r\n" texts keep their line ends.
                let (body, line_end) = match line.strip_suffix('\r') {
                    Some(body) => (body, "\r"),
                    None => (line, ""),
                };
                format!("{}{line_end}", join_words(case, &split_words(body)))
            })
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

fn title_case(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at_word_start = true;
    for c in text.chars() {
        if c.is_whitespace() {
            at_word_start = true;
            out.push(c);
        } else if c.is_alphanumeric() {
            if at_word_start && c.is_alphabetic() {
                out.extend(c.to_uppercase());
            } else {
                out.extend(c.to_lowercase());
            }
            // A digit also ends the word start, so "3rd" does not become "3Rd".
            at_word_start = false;
        } else {
            out.push(c);
        }
    }
    out
}

fn sentence_case(text: &str) -> String {
    let lower = text.to_lowercase();
    let mut out = String::with_capacity(lower.len());
    let mut capitalise_next = true;
    let mut previous_ends_sentence = false;
    for c in lower.chars() {
        if c == '\n' || c == '\r' || (c.is_whitespace() && previous_ends_sentence) {
            capitalise_next = true;
        }
        if capitalise_next && c.is_alphabetic() {
            out.extend(c.to_uppercase());
        } else {
            out.push(c);
        }
        if c.is_alphanumeric() {
            capitalise_next = false;
        }
        previous_ends_sentence = matches!(c, '.' | '!' | '?');
    }
    out
}

fn split_words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut previous_is_lower = false;
    for c in line.chars() {
        let is_separator = c.is_whitespace() || c == '_' || c == '-';
        if (is_separator || (previous_is_lower && c.is_uppercase())) && !word.is_empty() {
            words.push(std::mem::take(&mut word));
        }
        if !is_separator {
            word.push(c);
        }
        previous_is_lower = c.is_lowercase();
    }
    if !word.is_empty() {
        words.push(word);
    }
    words
}

fn join_words(case: Case, words: &[String]) -> String {
    let lower: Vec<String> = words.iter().map(|word| word.to_lowercase()).collect();
    match case {
        Case::Snake => lower.join("_"),
        Case::Kebab => lower.join("-"),
        _ => {
            let mut out = String::new();
            for (index, word) in lower.iter().enumerate() {
                let mut chars = word.chars();
                match chars.next() {
                    Some(first) if index > 0 => {
                        out.extend(first.to_uppercase());
                        out.push_str(chars.as_str());
                    }
                    _ => out.push_str(word),
                }
            }
            out
        }
    }
}

pub fn trim_lines(text: &str) -> String {
    let lines: Vec<&str> = text.split('\n').map(str::trim_end).collect();
    let Some(first) = lines.iter().position(|line| !line.is_empty()) else {
        return String::new();
    };
    let last = lines.iter().rposition(|line| !line.is_empty()).unwrap_or(first);
    lines[first..=last].join("\n")
}

pub fn sort_lines(text: &str) -> String {
    let mut lines: Vec<&str> = text.lines().collect();
    lines.sort_by_cached_key(|line| (line.to_lowercase(), *line));
    let mut out = lines.join("\n");
    if text.ends_with('\n') {
        out.push('\n');
    }
    out
}

pub fn count(text: &str) -> Counts {
    Counts {
        chars: text.chars().count(),
        words: text.split_whitespace().count(),
        lines: text.lines().count(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn case_ids_round_trip() {
        let ids: Vec<&str> = Case::ALL.iter().map(|case| case.id()).collect();
        assert_eq!(ids, ["upper", "lower", "title", "sentence", "camel", "snake", "kebab"]);
        for case in Case::ALL {
            assert_eq!(Case::from_id(case.id()), Some(case));
        }
    }

    #[test]
    fn case_from_unknown_id_is_none() {
        assert_eq!(Case::from_id("nope"), None);
        assert_eq!(Case::from_id(""), None);
        assert_eq!(Case::from_id("UPPER"), None);
        assert_eq!(Case::from_id(&"x".repeat(100_000)), None);
    }

    #[test]
    fn upper_and_lower_cover_multi_byte_letters() {
        assert_eq!(change_case(Case::Upper, "héllo"), "HÉLLO");
        assert_eq!(change_case(Case::Lower, "HÉLLO Wörld"), "héllo wörld");
    }

    #[test]
    fn title_capitalises_each_word() {
        assert_eq!(change_case(Case::Title, "hello wORLD don't 3rd (ok)"), "Hello World Don't 3rd (Ok)");
        assert_eq!(change_case(Case::Title, "élan\tvital\nnext"), "Élan\tVital\nNext");
    }

    #[test]
    fn sentence_capitalises_after_sentence_ends_and_line_breaks() {
        assert_eq!(
            change_case(Case::Sentence, "hELLO world. how are you? fine!\nnext line"),
            "Hello world. How are you? Fine!\nNext line"
        );
        assert_eq!(change_case(Case::Sentence, "v1.2 is out.no space"), "V1.2 is out.no space");
    }

    #[test]
    fn camel_snake_and_kebab_split_on_separators_and_case_boundaries() {
        assert_eq!(change_case(Case::Camel, "hello world_foo-bar bazQux"), "helloWorldFooBarBazQux");
        assert_eq!(change_case(Case::Snake, "helloWorld foo-bar"), "hello_world_foo_bar");
        assert_eq!(change_case(Case::Kebab, "Hello  World"), "hello-world");
        assert_eq!(change_case(Case::Camel, "héllo wörld"), "hélloWörld");
    }

    #[test]
    fn camel_snake_and_kebab_convert_each_line_alone() {
        assert_eq!(change_case(Case::Kebab, "Hello World\nfooBar baz"), "hello-world\nfoo-bar-baz");
        assert_eq!(change_case(Case::Snake, "a b\r\nc d"), "a_b\r\nc_d");
        assert_eq!(change_case(Case::Camel, "one two\n\nthree four"), "oneTwo\n\nthreeFour");
    }

    #[test]
    fn every_case_accepts_empty_right_to_left_and_hostile_text() {
        for case in Case::ALL {
            assert_eq!(change_case(case, ""), "");
            assert!(!change_case(case, "שלום עולם").is_empty());
            let _ = change_case(case, "{}%\u{0}\u{202E}ǅ ß İ ___ --- \n\r\n");
            let _ = change_case(case, &"aB ".repeat(50_000));
        }
        assert_eq!(change_case(Case::Snake, "שלום עולם"), "שלום_עולם");
        assert_eq!(change_case(Case::Upper, "שלום"), "שלום");
    }

    #[test]
    fn trim_lines_removes_trailing_space_and_outer_blank_lines() {
        assert_eq!(trim_lines("\n\n  a  \nb\t\n\n\n"), "  a\nb");
        assert_eq!(trim_lines("a \r\n\r\nb "), "a\n\nb");
    }

    #[test]
    fn trim_lines_of_blank_or_hostile_text() {
        assert_eq!(trim_lines(""), "");
        assert_eq!(trim_lines("   \n  "), "");
        assert_eq!(trim_lines("héllo  \nשלום  "), "héllo\nשלום");
        assert_eq!(trim_lines(&"x \n".repeat(50_000)).lines().count(), 50_000);
    }

    #[test]
    fn sort_lines_ignores_letter_case() {
        assert_eq!(sort_lines("pear\nApple\nbanana"), "Apple\nbanana\npear");
        assert_eq!(sort_lines("b\na\n"), "a\nb\n");
    }

    #[test]
    fn sort_lines_of_empty_single_and_multi_byte_text() {
        assert_eq!(sort_lines(""), "");
        assert_eq!(sort_lines("only"), "only");
        assert_eq!(sort_lines("zèbre\nécole\n{}%"), "zèbre\n{}%\nécole");
        assert_eq!(sort_lines(&"b\na\n".repeat(20_000)).len(), 80_000);
    }

    #[test]
    fn count_reports_chars_words_and_lines() {
        assert_eq!(count("héllo wörld\nnext"), Counts { chars: 16, words: 3, lines: 2 });
        assert_eq!(count("one\n"), Counts { chars: 4, words: 1, lines: 1 });
    }

    #[test]
    fn count_of_empty_and_hostile_text() {
        assert_eq!(count(""), Counts { chars: 0, words: 0, lines: 0 });
        assert_eq!(count("שלום עולם"), Counts { chars: 9, words: 2, lines: 1 });
        assert_eq!(count(&"é ".repeat(100_000)), Counts { chars: 200_000, words: 100_000, lines: 1 });
    }
}
