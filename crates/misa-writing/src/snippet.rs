//! Decides when a typed trigger expands into a snippet, and what the expanded
//! text, cursor place and model-filled slots are.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Match<'a> {
    pub delete_chars: usize,
    pub text: &'a str,
}

#[derive(Debug, Clone, Copy)]
pub struct Fill<'a> {
    pub date: &'a str,
    pub time: &'a str,
    pub clipboard: &'a str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expanded {
    pub text: String,
    pub cursor_from_end: Option<usize>,
    pub ai: Vec<AiSlot>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiSlot {
    pub at: usize,
    pub instruction: String,
}

pub fn valid_trigger(trigger: &str) -> Result<(), String> {
    let length = trigger.chars().take(33).count();
    if !(2..=32).contains(&length) {
        return Err("A trigger needs 2 to 32 characters".into());
    }
    if trigger.chars().any(char::is_whitespace) {
        return Err("A trigger cannot contain spaces".into());
    }
    if trigger.chars().any(char::is_control) {
        return Err("A trigger cannot contain control characters".into());
    }
    Ok(())
}

pub fn match_trigger<'a>(before_cursor: &str, snippets: &'a [(String, String)]) -> Option<Match<'a>> {
    let mut best: Option<Match<'a>> = None;
    for (trigger, text) in snippets {
        if trigger.is_empty() {
            continue;
        }
        let Some(before_trigger) = before_cursor.strip_suffix(trigger.as_str()) else {
            continue;
        };
        if before_trigger.chars().next_back().is_some_and(char::is_alphanumeric) {
            continue;
        }
        let delete_chars = trigger.chars().count();
        if best.is_none_or(|found| delete_chars > found.delete_chars) {
            best = Some(Match { delete_chars, text });
        }
    }
    best
}

pub fn expand(template: &str, fill: &Fill) -> Expanded {
    let chars: Vec<char> = template.chars().collect();
    let mut text = String::with_capacity(template.len());
    let mut text_chars = 0;
    let mut cursor_at = None;
    let mut ai = Vec::new();
    let mut at = 0;
    while let Some(&c) = chars.get(at) {
        let next = chars.get(at + 1).copied();
        if (c == '{' || c == '}') && next == Some(c) {
            text.push(c);
            text_chars += 1;
            at += 2;
            continue;
        }
        let close = if c == '{' {
            chars[at + 1..].iter().position(|c| matches!(c, '{' | '}')).map(|offset| at + 1 + offset)
        } else {
            None
        };
        let Some(close) = close.filter(|close| chars[*close] == '}') else {
            text.push(c);
            text_chars += 1;
            at += 1;
            continue;
        };
        let name: String = chars[at + 1..close].iter().collect();
        let filled = match name.as_str() {
            "date" => Some(fill.date),
            "time" => Some(fill.time),
            "clipboard" => Some(fill.clipboard),
            "cursor" => {
                cursor_at.get_or_insert(text_chars);
                Some("")
            }
            _ => match name.strip_prefix("ai:").map(str::trim) {
                Some(instruction) if !instruction.is_empty() => {
                    ai.push(AiSlot { at: text_chars, instruction: instruction.to_string() });
                    Some("")
                }
                _ => None,
            },
        };
        match filled {
            Some(value) => {
                text.push_str(value);
                text_chars += value.chars().count();
                at = close + 1;
            }
            None => {
                text.push(c);
                text_chars += 1;
                at += 1;
            }
        }
    }
    Expanded { text, cursor_from_end: cursor_at.map(|cursor| text_chars - cursor), ai }
}

pub fn insert_ai_answers(expanded: &Expanded, answers: &[String]) -> (String, Option<usize>) {
    let chars: Vec<char> = expanded.text.chars().collect();
    let cursor_at = expanded.cursor_from_end.map(|from_end| chars.len().saturating_sub(from_end));
    let mut cursor_from_end = expanded.cursor_from_end.map(|from_end| from_end.min(chars.len()));

    // Answer N belongs to slot N as written, so the pairing is made before sorting.
    let mut slots: Vec<(usize, &str)> = expanded
        .ai
        .iter()
        .enumerate()
        .map(|(index, slot)| (slot.at.min(chars.len()), answers.get(index).map_or("", String::as_str)))
        .collect();
    slots.sort_by_key(|(at, _)| *at);

    let mut text = String::with_capacity(expanded.text.len());
    let mut copied = 0;
    for (at, answer) in slots {
        text.extend(&chars[copied..at]);
        text.push_str(answer);
        copied = at;
        // An answer that lands exactly at the cursor goes before it.
        if let (Some(cursor), Some(from_end)) = (cursor_at, cursor_from_end.as_mut()) {
            if at > cursor {
                *from_end += answer.chars().count();
            }
        }
    }
    text.extend(&chars[copied..]);
    (text, cursor_from_end)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILL: Fill = Fill { date: "2026-12-25", time: "10:00", clipboard: "{date} {cursor} 100%" };

    fn snippets(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs.iter().map(|(trigger, text)| (trigger.to_string(), text.to_string())).collect()
    }

    #[test]
    fn trigger_of_allowed_length_is_valid() {
        assert!(valid_trigger(";sig").is_ok());
        assert!(valid_trigger("éé").is_ok());
        assert!(valid_trigger(&"a".repeat(32)).is_ok());
        assert!(valid_trigger("{%").is_ok());
    }

    #[test]
    fn trigger_too_short_or_too_long_is_refused() {
        assert!(valid_trigger("").is_err());
        assert!(valid_trigger("a").is_err());
        assert!(valid_trigger(&"a".repeat(33)).is_err());
        assert!(valid_trigger(&"é".repeat(100_000)).is_err());
    }

    #[test]
    fn trigger_with_whitespace_or_control_chars_is_refused() {
        assert!(valid_trigger("a b").is_err());
        assert!(valid_trigger("a\tb").is_err());
        assert!(valid_trigger("a\u{0}b").is_err());
        assert!(valid_trigger("a\u{1b}b").is_err());
        assert!(!valid_trigger("a b").unwrap_err().is_empty());
    }

    #[test]
    fn longest_trigger_at_a_word_start_wins() {
        let all = snippets(&[("sig", "short"), (";sig", "Best, M")]);
        assert_eq!(match_trigger("Hello ;sig", &all), Some(Match { delete_chars: 4, text: "Best, M" }));
        assert_eq!(match_trigger("sig", &all), Some(Match { delete_chars: 3, text: "short" }));
    }

    #[test]
    fn trigger_inside_a_word_does_not_match() {
        let all = snippets(&[("sig", "short")]);
        assert_eq!(match_trigger("bigsig", &all), None);
        assert_eq!(match_trigger("ésig", &all), None);
        assert_eq!(match_trigger("9sig", &all), None);
        assert_eq!(match_trigger("sig ", &all), None);
    }

    #[test]
    fn trigger_match_counts_chars_and_ignores_empty_triggers() {
        let all = snippets(&[("", "never"), ("ñø", "multi")]);
        assert_eq!(match_trigger("x ñø", &all), Some(Match { delete_chars: 2, text: "multi" }));
        assert_eq!(match_trigger("שלום ñø", &all), Some(Match { delete_chars: 2, text: "multi" }));
        assert_eq!(match_trigger("", &all), None);
        assert_eq!(match_trigger("anything", &all), None);
        assert_eq!(match_trigger(&"é".repeat(100_000), &all), None);
        assert_eq!(match_trigger("x", &[]), None);
    }

    #[test]
    fn expand_fills_date_time_and_clipboard() {
        let expanded = expand("On {date} at {time}: {clipboard}", &FILL);
        assert_eq!(expanded.text, "On 2026-12-25 at 10:00: {date} {cursor} 100%");
        assert_eq!(expanded.cursor_from_end, None);
        assert!(expanded.ai.is_empty());
    }

    #[test]
    fn expand_removes_cursor_marks_and_counts_from_the_end() {
        let expanded = expand("Hi {cursor}, héllo{cursor}!", &FILL);
        assert_eq!(expanded.text, "Hi , héllo!");
        assert_eq!(expanded.cursor_from_end, Some(8));
        assert_eq!(expand("a{cursor}b{cursor}c", &FILL).cursor_from_end, Some(2));
        assert_eq!(expand("{cursor}{clipboard}", &FILL).cursor_from_end, Some(20));
    }

    #[test]
    fn expand_records_model_slots_in_order() {
        let expanded = expand("{ai: write a greeting} Bob{cursor}! {ai:sign off}", &FILL);
        assert_eq!(expanded.text, " Bob! ");
        assert_eq!(expanded.cursor_from_end, Some(2));
        assert_eq!(
            expanded.ai,
            vec![
                AiSlot { at: 0, instruction: "write a greeting".into() },
                AiSlot { at: 6, instruction: "sign off".into() },
            ]
        );
    }

    #[test]
    fn expand_keeps_unknown_and_unbalanced_braces() {
        assert_eq!(expand("{{literal}} {unknown} {open", &FILL).text, "{literal} {unknown} {open");
        assert_eq!(expand("}} } {", &FILL).text, "} } {");
        assert_eq!(expand("{a{date}", &FILL).text, "{a2026-12-25");
        assert_eq!(expand("{{{date}}}", &FILL).text, "{2026-12-25}");
        assert_eq!(expand("{ai:} { date } {DATE} 100% %7B", &FILL).text, "{ai:} { date } {DATE} 100% %7B");
    }

    #[test]
    fn expand_of_empty_right_to_left_and_very_long_templates() {
        assert_eq!(expand("", &FILL), Expanded { text: String::new(), cursor_from_end: None, ai: Vec::new() });
        let expanded = expand("שלום {cursor}עולם", &FILL);
        assert_eq!(expanded.text, "שלום עולם");
        assert_eq!(expanded.cursor_from_end, Some(4));
        let long = "{é".repeat(50_000);
        assert_eq!(expand(&long, &FILL).text, long);
    }

    #[test]
    fn answers_are_inserted_at_their_slots() {
        let expanded = expand("{ai: greet} Bob{cursor}! {ai: sign off}", &FILL);
        let answers = vec!["Hi".to_string(), "Bye".to_string()];
        assert_eq!(insert_ai_answers(&expanded, &answers), ("Hi Bob! Bye".to_string(), Some(5)));
    }

    #[test]
    fn missing_answers_count_as_empty() {
        let expanded = expand("{ai: greet} Bob{cursor}! {ai: sign off}", &FILL);
        assert_eq!(insert_ai_answers(&expanded, &[]), (" Bob! ".to_string(), Some(2)));
        let plain = expand("no slots", &FILL);
        assert_eq!(insert_ai_answers(&plain, &["unused".to_string()]), ("no slots".to_string(), None));
    }

    #[test]
    fn answer_at_the_cursor_goes_before_it() {
        let expanded = expand("{ai: x}{cursor}", &FILL);
        assert_eq!(insert_ai_answers(&expanded, &["héllo".to_string()]), ("héllo".to_string(), Some(0)));
    }

    #[test]
    fn answers_survive_slots_outside_the_text_and_hostile_answers() {
        let broken = Expanded {
            text: "ab".into(),
            cursor_from_end: Some(99),
            ai: vec![
                AiSlot { at: 99, instruction: String::new() },
                AiSlot { at: 1, instruction: String::new() },
            ],
        };
        let answers = vec!["{cursor}".to_string(), "שלום".to_string()];
        assert_eq!(insert_ai_answers(&broken, &answers), ("aשלוםb{cursor}".to_string(), Some(14)));
    }
}
