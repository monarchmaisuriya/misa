//! The life of one inline suggestion: wait for a pause in typing, ask the
//! model, show the reply, and follow the person as they type through it,
//! accept it word by word, or dismiss it. Time comes in as a number, so
//! every step can be tested without a clock.

use crate::clean::{clean_suggestion, first_word};
use crate::stats::Event;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tuning {
    pub delay_ms: u64,
    pub max_words: usize,
    pub draft_max_words: usize,
    pub in_middle_of_line: bool,
    pub min_chars: usize,
    /// Ask after a pause. False means only when a key asks.
    pub automatic: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Input<'a> {
    /// The text around the cursor, read after a key or a focus change.
    Text { before: &'a str, after: &'a str, now_ms: u64 },
    /// Time passed.
    Tick { now_ms: u64 },
    /// The start of the answer to request `generation`, in whole words.
    Partial { generation: u64, text: &'a str, now_ms: u64 },
    /// The model answered request `generation`.
    Reply { generation: u64, text: &'a str, now_ms: u64 },
    /// Request `generation` failed or timed out.
    Failed { generation: u64 },
    AcceptWord { now_ms: u64 },
    AcceptAll { now_ms: u64 },
    Dismiss,
    /// Another field has focus. Everything known is about the old field.
    FocusChanged,
    /// Ask now, without waiting for a pause.
    SuggestNow { now_ms: u64 },
    /// Ask now for a longer draft.
    LongerDraft { now_ms: u64 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    /// Ask the model. A reply must carry the same `generation`.
    Ask { generation: u64, before: String, after: String, long: bool },
    Show { text: String },
    Hide,
    /// Type this text at the cursor.
    Insert { text: String },
    Count(Event),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Phase {
    Idle,
    Waiting { due_ms: u64 },
    /// `partial` is the part of the answer that has arrived and is on
    /// screen; empty until the first words come.
    Asked { long: bool, asked_ms: u64, partial: String },
    Showing { rest: String, long: bool },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggester {
    phase: Phase,
    /// Number of the newest request. Older replies are dropped.
    generation: u64,
    before: String,
    after: String,
    explicit: bool,
    /// A pause in this text was not waited for, only because `automatic` was off.
    held: bool,
}

impl Default for Suggester {
    fn default() -> Self {
        Self { phase: Phase::Idle, generation: 0, explicit: false, held: false, before: String::new(), after: String::new() }
    }
}

/// True once the text holds more than the word being typed, so a name or an
/// address alone sets nothing off. Scripts written without spaces count from
/// their first letter.
fn past_first_word(before: &str) -> bool {
    let unspaced = |c: char| matches!(c, '\u{0E00}'..='\u{0EFF}' | '\u{1000}'..='\u{109F}' | '\u{1780}'..='\u{17FF}' | '\u{3040}'..='\u{30FF}' | '\u{3400}'..='\u{9FFF}');
    before.trim_start().contains(|c: char| c.is_whitespace() || unspaced(c))
}

fn word_count(text: &str) -> u64 {
    text.split_whitespace().count() as u64
}

/// Text on later lines is context for detecting repeats, not occupied space on this line.
pub fn current_line(after: &str) -> &str {
    after.split(['\r', '\n', '\u{2028}', '\u{2029}']).next().unwrap_or("")
}

fn repeats_following(text: &str, after: &str) -> bool {
    let next = current_line(after.trim_start());
    if next.is_empty() {
        return false;
    }
    // Compare words without changing the text that would be inserted.
    let words = |line: &str| {
        let line = line.trim_start();
        let title = line.trim_start_matches('#');
        let line = if title.starts_with(char::is_whitespace) { title } else { line };
        let line = if next.starts_with('#') { line.trim_end_matches([':', '.', '：', '。']) } else { line };
        line.split_whitespace().map(str::to_lowercase).collect::<Vec<_>>()
    };
    let following = words(next);
    let minimum = if current_line(after).trim().is_empty() { 2 } else { 1 };
    text.lines().any(|line| {
        let line = line.trim();
        if line.is_empty() {
            return false;
        }
        if next.starts_with('#') && line.chars().all(|c| c == '#') {
            return true;
        }
        let proposed = words(line);
        if proposed.is_empty() || following.is_empty() {
            return line == next;
        }
        if proposed.starts_with(&following) || following.starts_with(&proposed) {
            return true;
        }
        // A continuation may end by copying the beginning of the following text.
        (minimum..=proposed.len().min(following.len())).any(|n| proposed.ends_with(&following[..n]))
    })
}

impl Suggester {
    pub fn explicit(&self) -> bool {
        self.explicit
    }

    /// The suggestion on screen, if any.
    pub fn showing(&self) -> Option<&str> {
        match &self.phase {
            Phase::Showing { rest, .. } => Some(rest),
            Phase::Asked { partial, .. } if !partial.is_empty() => Some(partial),
            _ => None,
        }
    }

    /// Cuts the suggestion to `prefix`, the words there is room to draw. The
    /// rest of an answer still arriving is dropped with it: it has no room.
    pub fn fit_inline(&mut self, prefix: &str) -> bool {
        self.keep_partial();
        let Phase::Showing { rest, long: false } = &mut self.phase else { return false };
        if self.explicit || prefix.trim().is_empty() || repeats_following(prefix, &self.after)
            || !rest.strip_prefix(prefix).is_some_and(|tail| tail.starts_with(char::is_whitespace))
        {
            return false;
        }
        rest.truncate(prefix.len());
        true
    }

    /// True while a model request is out.
    pub fn asking(&self) -> bool {
        matches!(self.phase, Phase::Asked { .. })
    }

    pub fn step(&mut self, input: Input<'_>, tuning: &Tuning) -> Vec<Effect> {
        let mut effects = Vec::new();
        match input {
            Input::Text { before, after, now_ms } => self.text(before, after, now_ms, tuning, &mut effects),
            Input::Tick { now_ms } => {
                if matches!(self.phase, Phase::Waiting { due_ms } if now_ms >= due_ms) {
                    self.ask(false, false, now_ms, &mut effects);
                }
            }
            Input::Partial { generation, text, now_ms } => {
                // A partial can be accepted immediately. Wait until we can check the whole join.
                if !self.after.trim().is_empty() {
                    return effects;
                }
                let Phase::Asked { long, asked_ms, partial } = &mut self.phase else { return effects };
                if generation != self.generation {
                    return effects;
                }
                let most = if *long { tuning.draft_max_words } else { tuning.max_words };
                let rest = clean_suggestion(&self.before, text, most, !*long);
                if rest.trim().is_empty() || rest == *partial {
                    return effects;
                }
                effects.push(Effect::Show { text: rest.clone() });
                if partial.is_empty() {
                    effects.push(Effect::Count(Event::Shown { wait_ms: now_ms.saturating_sub(*asked_ms) }));
                }
                *partial = rest;
            }
            Input::Reply { generation, text, now_ms } => {
                let Phase::Asked { long, asked_ms, partial } = &self.phase else { return effects };
                if generation != self.generation {
                    return effects;
                }
                let (long, asked_ms, was_showing) = (*long, *asked_ms, !partial.is_empty());
                let most = if long { tuning.draft_max_words } else { tuning.max_words };
                let rest = clean_suggestion(&self.before, text, most, !long);
                if rest.trim().is_empty() || repeats_following(&rest, &self.after) {
                    if was_showing {
                        effects.push(Effect::Hide);
                    }
                    self.phase = Phase::Idle;
                    return effects;
                }
                effects.push(Effect::Show { text: rest.clone() });
                if !was_showing {
                    effects.push(Effect::Count(Event::Shown { wait_ms: now_ms.saturating_sub(asked_ms) }));
                }
                self.phase = Phase::Showing { rest, long };
            }
            Input::Failed { generation } => {
                if self.asking() && generation == self.generation {
                    // Words that already arrived stay on screen.
                    self.keep_partial();
                    if self.asking() {
                        self.phase = Phase::Idle;
                    }
                }
            }
            Input::AcceptWord { now_ms } => {
                self.keep_partial();
                let Phase::Showing { rest, long } = &self.phase else { return effects };
                let (word, left) = first_word(rest);
                let (word, left, long) = (word.to_string(), left.to_string(), *long);
                self.accept(word, left, long, now_ms, tuning, &mut effects);
            }
            Input::AcceptAll { now_ms } => {
                self.keep_partial();
                let Phase::Showing { rest, long } = &self.phase else { return effects };
                let (rest, long) = (rest.clone(), *long);
                self.accept(rest, String::new(), long, now_ms, tuning, &mut effects);
            }
            Input::Dismiss => self.drop_pending(&mut effects),
            Input::FocusChanged => {
                self.drop_pending(&mut effects);
                self.before.clear();
                self.after.clear();
            }
            Input::SuggestNow { now_ms } => {
                self.drop_pending(&mut effects);
                self.ask(false, true, now_ms, &mut effects);
            }
            Input::LongerDraft { now_ms } => {
                self.drop_pending(&mut effects);
                self.ask(true, true, now_ms, &mut effects);
            }
        }
        effects
    }

    /// Turns the words that have arrived into the suggestion and drops the
    /// rest of that answer, so a key acts on exactly what is on screen.
    fn keep_partial(&mut self) {
        if let Phase::Asked { long, partial, .. } = &self.phase {
            if !partial.is_empty() {
                self.phase = Phase::Showing { rest: partial.clone(), long: *long };
                self.generation += 1;
            }
        }
    }

    /// Forgets the suggestion and any request that is out or due.
    fn drop_pending(&mut self, effects: &mut Vec<Effect>) {
        if self.showing().is_some() {
            effects.push(Effect::Hide);
        }
        self.generation += 1;
        self.phase = Phase::Idle;
    }

    fn ask(&mut self, long: bool, explicit: bool, now_ms: u64, effects: &mut Vec<Effect>) {
        self.explicit = explicit;
        self.held = false;
        self.generation += 1;
        self.phase = Phase::Asked { long, asked_ms: now_ms, partial: String::new() };
        effects.push(Effect::Ask {
            generation: self.generation,
            before: self.before.clone(),
            after: self.after.clone(),
            long,
        });
    }

    fn wait(&mut self, now_ms: u64, tuning: &Tuning) {
        let enough = self.before.trim().chars().count() >= tuning.min_chars && past_first_word(&self.before);
        let line_end = current_line(&self.after).trim().is_empty();
        let wanted = enough && (line_end || tuning.in_middle_of_line);
        self.held = wanted && !tuning.automatic;
        self.phase = if wanted && tuning.automatic {
            Phase::Waiting { due_ms: now_ms.saturating_add(tuning.delay_ms) }
        } else {
            Phase::Idle
        };
    }

    fn text(&mut self, before: &str, after: &str, now_ms: u64, tuning: &Tuning, effects: &mut Vec<Effect>) {
        if before == self.before && after == self.after {
            // An app can say where the cursor is a moment after the last key.
            if self.held && tuning.automatic && matches!(self.phase, Phase::Idle) {
                self.wait(now_ms, tuning);
            }
            return;
        }
        self.keep_partial();
        // Typing the suggestion's own next characters keeps the rest of it
        // on screen, with no new model request.
        if let Phase::Showing { rest, long } = &self.phase {
            let typed = before.strip_prefix(self.before.as_str()).unwrap_or("");
            if !typed.is_empty() && after == self.after && rest.starts_with(typed) && rest.len() > typed.len()
                && !repeats_following(&rest[typed.len()..], after) {
                let rest = rest[typed.len()..].to_string();
                effects.push(Effect::Show { text: rest.clone() });
                self.phase = Phase::Showing { rest, long: *long };
                self.before = before.to_string();
                return;
            }
        }
        self.drop_pending(effects);
        self.before = before.to_string();
        self.after = after.to_string();
        self.wait(now_ms, tuning);
    }

    fn accept(
        &mut self,
        taken: String,
        left: String,
        long: bool,
        now_ms: u64,
        tuning: &Tuning,
        effects: &mut Vec<Effect>,
    ) {
        effects.push(Effect::Count(Event::Accepted { words: word_count(&taken) }));
        // The field will read back as the old text plus what was typed, so
        // record it now: that read must not look like new typing.
        self.before.push_str(&taken);
        effects.push(Effect::Insert { text: taken });
        if left.trim().is_empty() || repeats_following(&left, &self.after) {
            effects.push(Effect::Hide);
            self.generation += 1;
            self.wait(now_ms, tuning);
        } else {
            effects.push(Effect::Show { text: left.clone() });
            self.phase = Phase::Showing { rest: left, long };
        }
    }
}

/// What the model is told about the place being typed in.
#[derive(Debug, Clone, Copy, Default)]
pub struct PromptContext<'a> {
    pub before: &'a str,
    pub after: &'a str,
    pub app_name: &'a str,
    pub instructions: &'a [String],
    /// Lines about the person's own phrases and name spellings.
    pub learned: &'a [String],
    pub clipboard: Option<&'a str>,
    pub previous_window: Option<&'a str>,
    pub long: bool,
    pub max_words: usize,
}

pub const BEFORE_CHARS: usize = 2_000;
pub const AFTER_CHARS: usize = 500;
pub const EXTRA_CHARS: usize = 500;

fn last_chars(text: &str, count: usize) -> &str {
    match text.char_indices().rev().nth(count.saturating_sub(1)) {
        Some((at, _)) if count > 0 => &text[at..],
        _ if count == 0 => "",
        _ => text,
    }
}

fn first_chars(text: &str, count: usize) -> &str {
    match text.char_indices().nth(count) {
        Some((at, _)) => &text[..at],
        None => text,
    }
}

/// Builds the request text for a suggestion. The text before the cursor
/// comes last, so the model's reply continues it.
pub fn prompt(context: &PromptContext<'_>) -> String {
    let mut out = String::new();
    out.push_str(
        "You complete text as the person types. Reply with only the words that come next at the cursor. \
         No quotes, no explanation, no repeat of the text so far. Write in the language of the text so far.\n",
    );
    if context.long {
        out.push_str(&format!("Write a longer continuation, at most {} words.\n", context.max_words));
    } else {
        out.push_str(&format!("Write at most {} words, on one line.\n", context.max_words));
    }
    if !context.app_name.trim().is_empty() {
        out.push_str(&format!("App: {}\n", first_chars(context.app_name.trim(), 80)));
    }
    for line in context.instructions.iter().chain(context.learned) {
        if !line.trim().is_empty() {
            out.push_str(&format!("- {}\n", line.trim()));
        }
    }
    for (label, text) in [
        ("Recently copied text", context.clipboard),
        ("Text from the window used just before", context.previous_window),
    ] {
        if let Some(text) = text.map(str::trim).filter(|text| !text.is_empty()) {
            out.push_str(&format!("{label}:\n<<<\n{}\n>>>\n", first_chars(text, EXTRA_CHARS)));
        }
    }
    let after = first_chars(if context.long { context.after } else { current_line(context.after) }, AFTER_CHARS);
    if !after.trim().is_empty() {
        out.push_str(&format!("Text after the cursor (do not repeat it):\n<<<\n{after}\n>>>\n"));
    }
    out.push_str("Text so far:\n");
    out.push_str(last_chars(context.before, BEFORE_CHARS));
    if !context.long && after.trim().is_empty() && !context.after.trim().is_empty() {
        out.push_str("<cursor>\n\nContinue only this paragraph. Return up to six words that add a relevant detail. Do not answer the text or start a new section.");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const TUNING: Tuning = Tuning {
        delay_ms: 300,
        max_words: 5,
        draft_max_words: 50,
        in_middle_of_line: false,
        min_chars: 3,
        automatic: true,
    };

    fn text<'a>(before: &'a str, now_ms: u64) -> Input<'a> {
        Input::Text { before, after: "", now_ms }
    }

    /// Types `before`, waits, and answers with `reply`. Returns the request number.
    fn shown(s: &mut Suggester, before: &str, reply: &str) -> u64 {
        assert_eq!(s.step(text(before, 0), &TUNING), []);
        let asked = s.step(Input::Tick { now_ms: 300 }, &TUNING);
        let [Effect::Ask { generation, .. }] = asked.as_slice() else { panic!("{asked:?}") };
        let generation = *generation;
        s.step(Input::Reply { generation, text: reply, now_ms: 450 }, &TUNING);
        generation
    }

    /// Types `before` and waits until the model is asked. Returns the request number.
    fn asked(s: &mut Suggester, before: &str) -> u64 {
        s.step(text(before, 0), &TUNING);
        let asked = s.step(Input::Tick { now_ms: 300 }, &TUNING);
        let [Effect::Ask { generation, .. }] = asked.as_slice() else { panic!("{asked:?}") };
        *generation
    }

    fn before_section() -> (Suggester, u64) {
        let mut s = Suggester::default();
        s.step(Input::Text { before: "until today", after: "\r\n\r\n## What I worked on\n- Tasks", now_ms: 0 }, &TUNING);
        let effects = s.step(Input::Tick { now_ms: 300 }, &TUNING);
        let [Effect::Ask { generation, .. }] = effects.as_slice() else { panic!("{effects:?}") };
        (s, *generation)
    }

    #[test]
    fn a_single_word_gets_no_suggestion_until_it_is_asked_for() {
        for word in ["Misa", "name@example.com", "  Misa"] {
            let mut s = Suggester::default();
            s.step(text(word, 0), &TUNING);
            assert_eq!(s.step(Input::Tick { now_ms: 300 }, &TUNING), [], "{word}");
            let asked = s.step(Input::SuggestNow { now_ms: 400 }, &TUNING);
            assert!(matches!(asked.as_slice(), [Effect::Ask { .. }]), "{word}: {asked:?}");
        }
        for start in ["Misa ", "Hey\n", "今日は"] {
            let mut s = Suggester::default();
            s.step(text(start, 0), &TUNING);
            assert!(matches!(s.step(Input::Tick { now_ms: 300 }, &TUNING).as_slice(), [Effect::Ask { .. }]), "{start}");
        }
    }

    #[test]
    fn a_pause_that_was_held_back_starts_once_the_cursor_is_placed() {
        let held = Tuning { automatic: false, ..TUNING };
        let mut s = Suggester::default();
        s.step(text("We meet ", 0), &held);
        s.step(text("We meet ", 100), &TUNING);
        assert!(matches!(s.step(Input::Tick { now_ms: 400 }, &TUNING).as_slice(), [Effect::Ask { .. }]));
        // Asked for and dismissed, the same text starts nothing by itself.
        let mut s = Suggester::default();
        s.step(text("We meet ", 0), &held);
        s.step(Input::SuggestNow { now_ms: 10 }, &held);
        s.step(Input::Dismiss, &held);
        s.step(text("We meet ", 100), &TUNING);
        assert_eq!(s.step(Input::Tick { now_ms: 900 }, &TUNING), []);
    }

    #[test]
    fn a_field_without_automatic_suggestions_still_answers_the_key() {
        let manual = Tuning { automatic: false, ..TUNING };
        let mut s = Suggester::default();
        s.step(text("page view for the ", 0), &manual);
        assert_eq!(s.step(Input::Tick { now_ms: 300 }, &manual), []);
        assert!(matches!(s.step(Input::SuggestNow { now_ms: 400 }, &manual).as_slice(), [Effect::Ask { .. }]));
    }

    #[test]
    fn tab_before_a_section_inserts_only_the_measured_words() {
        let (mut s, generation) = before_section();
        s.step(Input::Reply { generation, text: " and why this matters", now_ms: 400 }, &TUNING);
        assert!(!s.fit_inline(" and wh"));
        assert!(!s.fit_inline(" other"));
        assert!(s.fit_inline(" and why"));
        assert_eq!(s.showing(), Some(" and why"));
        let effects = s.step(Input::AcceptAll { now_ms: 500 }, &TUNING);
        assert!(effects.contains(&Effect::Insert { text: " and why".into() }));
        assert_eq!(s.showing(), None);
    }

    #[test]
    fn words_still_arriving_are_cut_to_the_ones_that_fit() {
        let mut s = Suggester::default();
        let generation = asked(&mut s, "Page view for the ");
        s.step(Input::Partial { generation, text: "control page details", now_ms: 350 }, &TUNING);
        assert!(s.fit_inline("control page"));
        assert_eq!(s.showing(), Some("control page"));
        assert!(!s.asking());
        assert_eq!(s.step(Input::Reply { generation, text: "control page details in full", now_ms: 400 }, &TUNING), []);
        let effects = s.step(Input::AcceptAll { now_ms: 500 }, &TUNING);
        assert!(effects.contains(&Effect::Insert { text: "control page".into() }), "{effects:?}");
    }

    #[test]
    fn a_following_heading_never_becomes_an_acceptable_partial() {
        let (mut s, generation) = before_section();
        assert_eq!(s.step(Input::Partial { generation, text: "##", now_ms: 310 }, &TUNING), []);
        assert_eq!(s.step(Input::AcceptWord { now_ms: 315 }, &TUNING), []);
        assert_eq!(s.step(Input::Reply { generation, text: "## What I worked on", now_ms: 320 }, &TUNING), []);
        assert_eq!(s.showing(), None);
        assert_eq!(s.step(Input::AcceptAll { now_ms: 330 }, &TUNING), []);
    }

    #[test]
    fn a_following_heading_still_matches_with_different_markup() {
        let (mut s, generation) = before_section();
        s.step(Input::Reply { generation, text: "### WHAT I worked on", now_ms: 320 }, &TUNING);
        assert_eq!(s.showing(), None);
    }

    #[test]
    fn a_bare_heading_marker_cannot_be_taken_as_a_final_word() {
        let (mut s, generation) = before_section();
        s.step(Input::Reply { generation, text: "##", now_ms: 320 }, &TUNING);
        assert_eq!(s.step(Input::AcceptWord { now_ms: 330 }, &TUNING), []);
    }

    #[test]
    fn a_draft_must_not_repeat_the_next_heading_in_its_middle() {
        let (mut s, _) = before_section();
        let asked = s.step(Input::LongerDraft { now_ms: 400 }, &TUNING);
        let [Effect::Ask { generation, .. }] = asked.as_slice() else { panic!("{asked:?}") };
        s.step(Input::Reply { generation: *generation, text: "Done\n### What I worked on\n- Tasks", now_ms: 420 }, &TUNING);
        assert_eq!(s.step(Input::AcceptAll { now_ms: 430 }, &TUNING), []);
    }

    #[test]
    fn a_repeated_title_is_still_a_repeat_with_a_trailing_colon() {
        let (mut s, generation) = before_section();
        s.step(Input::Reply { generation, text: "What I worked on:", now_ms: 320 }, &TUNING);
        assert_eq!(s.showing(), None);
    }

    #[test]
    fn a_same_line_join_cannot_repeat_the_first_following_word() {
        let mut s = Suggester::default();
        let tuning = Tuning { in_middle_of_line: true, ..TUNING };
        s.step(Input::Text { before: "We meet", after: " tomorrow morning", now_ms: 0 }, &tuning);
        let asked = s.step(Input::Tick { now_ms: 300 }, &tuning);
        let [Effect::Ask { generation, .. }] = asked.as_slice() else { panic!("{asked:?}") };
        s.step(Input::Reply { generation: *generation, text: " again tomorrow", now_ms: 320 }, &tuning);
        assert_eq!(s.showing(), None);
    }

    #[test]
    fn a_continuation_before_a_heading_can_share_a_word() {
        let (mut s, generation) = before_section();
        s.step(Input::Reply { generation, text: " and what comes next", now_ms: 320 }, &TUNING);
        assert_eq!(s.showing(), Some(" and what comes next"));
    }

    #[test]
    fn the_inline_prompt_keeps_only_the_current_line_after_the_cursor() {
        let got = prompt(&PromptContext { after: " later\r\n## Tasks", ..context("today") });
        assert!(got.contains(" later") && !got.contains("Tasks"), "{got}");
        let got = prompt(&PromptContext { after: "\n\n## Tasks", ..context("today") });
        assert!(!got.contains("Text after the cursor"), "{got}");
        assert!(got.contains("today<cursor>") && got.contains("Continue only this paragraph"), "{got}");
        let draft = prompt(&PromptContext { after: "\n\n## Tasks", long: true, ..context("today") });
        assert!(draft.contains("## Tasks"));
    }

    #[test]
    fn the_first_words_show_before_the_answer_is_complete() {
        let mut s = Suggester::default();
        let generation = asked(&mut s, "Hello th");
        assert_eq!(
            s.step(Input::Partial { generation, text: "ere my", now_ms: 380 }, &TUNING),
            [Effect::Show { text: "ere my".into() }, Effect::Count(Event::Shown { wait_ms: 80 })]
        );
        assert_eq!(s.showing(), Some("ere my"));
        // The same words again draw nothing; more words draw without a second count.
        assert_eq!(s.step(Input::Partial { generation, text: "ere my", now_ms: 390 }, &TUNING), []);
        assert_eq!(
            s.step(Input::Partial { generation, text: "ere my dear", now_ms: 400 }, &TUNING),
            [Effect::Show { text: "ere my dear".into() }]
        );
        assert_eq!(
            s.step(Input::Reply { generation, text: "ere my dear friend", now_ms: 450 }, &TUNING),
            [Effect::Show { text: "ere my dear friend".into() }]
        );
        assert!(!s.asking());
        assert_eq!(s.showing(), Some("ere my dear friend"));
    }

    #[test]
    fn early_words_for_an_older_request_are_dropped() {
        let mut s = Suggester::default();
        let old = asked(&mut s, "Hello th");
        s.step(text("Hello thx", 310), &TUNING);
        assert_eq!(s.step(Input::Partial { generation: old, text: "ere", now_ms: 320 }, &TUNING), []);
        assert_eq!(s.showing(), None);
    }

    #[test]
    fn accepting_early_words_inserts_them_and_drops_the_rest_of_that_answer() {
        let mut s = Suggester::default();
        let generation = asked(&mut s, "Hello th");
        s.step(Input::Partial { generation, text: "ere my", now_ms: 380 }, &TUNING);
        let effects = s.step(Input::AcceptAll { now_ms: 390 }, &TUNING);
        assert!(effects.contains(&Effect::Insert { text: "ere my".into() }), "{effects:?}");
        assert_eq!(s.step(Input::Reply { generation, text: "ere my dear friend", now_ms: 450 }, &TUNING), []);
    }

    #[test]
    fn typing_the_early_words_keeps_the_rest_of_them_on_screen() {
        let mut s = Suggester::default();
        let generation = asked(&mut s, "Hello th");
        s.step(Input::Partial { generation, text: "ere my", now_ms: 380 }, &TUNING);
        assert_eq!(s.step(text("Hello the", 390), &TUNING), [Effect::Show { text: "re my".into() }]);
        assert!(!s.asking());
    }

    #[test]
    fn a_failed_answer_keeps_the_words_that_arrived() {
        let mut s = Suggester::default();
        let generation = asked(&mut s, "Hello th");
        s.step(Input::Partial { generation, text: "ere my", now_ms: 380 }, &TUNING);
        assert_eq!(s.step(Input::Failed { generation }, &TUNING), []);
        assert_eq!(s.showing(), Some("ere my"));
        assert!(!s.asking());
    }

    #[test]
    fn an_answer_that_cleans_to_nothing_hides_the_early_words() {
        let mut s = Suggester::default();
        let generation = asked(&mut s, "Hello th");
        s.step(Input::Partial { generation, text: "ere", now_ms: 380 }, &TUNING);
        assert_eq!(s.step(Input::Reply { generation, text: "  ", now_ms: 450 }, &TUNING), [Effect::Hide]);
        assert_eq!(s.showing(), None);
    }

    #[test]
    fn a_pause_in_typing_asks_once_with_the_text_around_the_cursor() {
        let mut s = Suggester::default();
        assert_eq!(s.step(text("Hello th", 1_000), &TUNING), []);
        assert_eq!(s.step(Input::Tick { now_ms: 1_299 }, &TUNING), []);
        let asked = s.step(Input::Tick { now_ms: 1_300 }, &TUNING);
        assert_eq!(
            asked,
            [Effect::Ask { generation: 2, before: "Hello th".into(), after: String::new(), long: false }]
        );
        assert!(s.asking());
        assert_eq!(s.step(Input::Tick { now_ms: 5_000 }, &TUNING), []);
    }

    #[test]
    fn each_key_restarts_the_wait() {
        let mut s = Suggester::default();
        s.step(text("Say hel", 0), &TUNING);
        s.step(text("Say hell", 200), &TUNING);
        assert_eq!(s.step(Input::Tick { now_ms: 400 }, &TUNING), []);
        assert_eq!(s.step(Input::Tick { now_ms: 500 }, &TUNING).len(), 1);
    }

    #[test]
    fn too_little_text_or_text_after_the_cursor_asks_nothing() {
        let mut s = Suggester::default();
        s.step(text(" Hi ", 0), &TUNING);
        assert_eq!(s.step(Input::Tick { now_ms: 10_000 }, &TUNING), []);
        s.step(Input::Text { before: "Hello all", after: " world", now_ms: 0 }, &TUNING);
        assert_eq!(s.step(Input::Tick { now_ms: 10_000 }, &TUNING), []);
        s.step(Input::Text { before: "Hello all", after: "  \nnext line", now_ms: 0 }, &TUNING);
        assert_eq!(s.step(Input::Tick { now_ms: 10_000 }, &TUNING).len(), 1);
    }

    #[test]
    fn text_after_the_cursor_is_allowed_when_the_setting_says_so() {
        let tuning = Tuning { in_middle_of_line: true, ..TUNING };
        let mut s = Suggester::default();
        s.step(Input::Text { before: "Hello all", after: " world", now_ms: 0 }, &tuning);
        let asked = s.step(Input::Tick { now_ms: 300 }, &tuning);
        assert!(matches!(asked.as_slice(), [Effect::Ask { after, .. }] if after == " world"));
    }

    #[test]
    fn a_reply_is_cleaned_shown_and_counted_with_its_wait() {
        let mut s = Suggester::default();
        s.step(text("Hello ", 0), &TUNING);
        s.step(Input::Tick { now_ms: 300 }, &TUNING);
        let got = s.step(
            Input::Reply { generation: 2, text: "\"there my good old friend again\"\nmore", now_ms: 420 },
            &TUNING,
        );
        assert_eq!(
            got,
            [
                Effect::Show { text: "there my good old friend".into() },
                Effect::Count(Event::Shown { wait_ms: 120 }),
            ]
        );
        assert_eq!(s.showing(), Some("there my good old friend"));
    }

    #[test]
    fn a_reply_to_an_older_request_is_dropped() {
        let mut s = Suggester::default();
        s.step(text("Hello all", 0), &TUNING);
        s.step(Input::Tick { now_ms: 300 }, &TUNING);
        s.step(text("Hello all w", 310), &TUNING);
        assert_eq!(s.step(Input::Reply { generation: 2, text: " there", now_ms: 320 }, &TUNING), []);
        assert_eq!(s.showing(), None);
        let asked = s.step(Input::Tick { now_ms: 610 }, &TUNING);
        assert!(matches!(asked.as_slice(), [Effect::Ask { generation: 4, .. }]));
        assert_eq!(s.step(Input::Reply { generation: 2, text: " x", now_ms: 620 }, &TUNING), []);
        assert_eq!(s.step(Input::Reply { generation: 4, text: "orld", now_ms: 620 }, &TUNING).len(), 2);
    }

    #[test]
    fn an_empty_reply_or_a_failure_shows_nothing_and_asks_nothing_more() {
        let mut s = Suggester::default();
        let generation = shown(&mut s, "Hello ", " \n ");
        assert_eq!(s.showing(), None);
        assert!(!s.asking());
        assert_eq!(s.step(Input::Tick { now_ms: 9_000 }, &TUNING), []);
        assert_eq!(s.step(Input::Failed { generation }, &TUNING), []);

        let mut s = Suggester::default();
        s.step(text("Hello ", 0), &TUNING);
        s.step(Input::Tick { now_ms: 300 }, &TUNING);
        assert_eq!(s.step(Input::Failed { generation: 1 }, &TUNING), []);
        assert!(s.asking(), "a failure of an older request changes nothing");
        assert_eq!(s.step(Input::Failed { generation: 2 }, &TUNING), []);
        assert!(!s.asking());
        assert_eq!(s.step(Input::Tick { now_ms: 9_000 }, &TUNING), []);
    }

    #[test]
    fn accepting_a_word_types_it_and_keeps_the_rest() {
        let mut s = Suggester::default();
        shown(&mut s, "Hello ", "there my friend");
        assert_eq!(
            s.step(Input::AcceptWord { now_ms: 500 }, &TUNING),
            [
                Effect::Count(Event::Accepted { words: 1 }),
                Effect::Insert { text: "there".into() },
                Effect::Show { text: " my friend".into() },
            ]
        );
        // The field reads back with the typed word: not new typing.
        assert_eq!(s.step(text("Hello there", 520), &TUNING), []);
        assert_eq!(s.showing(), Some(" my friend"));
        assert_eq!(
            s.step(Input::AcceptWord { now_ms: 600 }, &TUNING)[1],
            Effect::Insert { text: " my".into() }
        );
    }

    #[test]
    fn accepting_the_last_word_hides_the_panel_and_waits_for_the_next_pause() {
        let mut s = Suggester::default();
        shown(&mut s, "Hello ", "there");
        assert_eq!(
            s.step(Input::AcceptWord { now_ms: 500 }, &TUNING),
            [
                Effect::Count(Event::Accepted { words: 1 }),
                Effect::Insert { text: "there".into() },
                Effect::Hide,
            ]
        );
        assert_eq!(s.showing(), None);
        assert_eq!(s.step(text("Hello there", 510), &TUNING), []);
        assert_eq!(s.step(Input::Tick { now_ms: 799 }, &TUNING), []);
        let asked = s.step(Input::Tick { now_ms: 800 }, &TUNING);
        assert!(matches!(asked.as_slice(), [Effect::Ask { before, .. }] if before == "Hello there"));
    }

    #[test]
    fn accepting_all_types_everything_left_and_counts_its_words() {
        let mut s = Suggester::default();
        shown(&mut s, "Hello ", "there my friend");
        s.step(Input::AcceptWord { now_ms: 500 }, &TUNING);
        assert_eq!(
            s.step(Input::AcceptAll { now_ms: 510 }, &TUNING),
            [
                Effect::Count(Event::Accepted { words: 2 }),
                Effect::Insert { text: " my friend".into() },
                Effect::Hide,
            ]
        );
        assert_eq!(s.step(text("Hello there my friend", 520), &TUNING), []);
    }

    #[test]
    fn accept_keys_do_nothing_with_no_suggestion_on_screen() {
        let mut s = Suggester::default();
        assert_eq!(s.step(Input::AcceptWord { now_ms: 0 }, &TUNING), []);
        assert_eq!(s.step(Input::AcceptAll { now_ms: 0 }, &TUNING), []);
        s.step(text("Hello ", 0), &TUNING);
        s.step(Input::Tick { now_ms: 300 }, &TUNING);
        assert_eq!(s.step(Input::AcceptAll { now_ms: 310 }, &TUNING), []);
        assert!(s.asking());
    }

    #[test]
    fn typing_the_suggested_characters_keeps_the_rest_without_asking_again() {
        let mut s = Suggester::default();
        shown(&mut s, "Hello ", "there my friend");
        assert_eq!(
            s.step(text("Hello th", 500), &TUNING),
            [Effect::Show { text: "ere my friend".into() }]
        );
        assert_eq!(s.step(Input::Tick { now_ms: 9_000 }, &TUNING), []);
        assert_eq!(s.step(text("Hello there ", 600), &TUNING), [Effect::Show { text: "my friend".into() }]);
    }

    #[test]
    fn typing_something_else_hides_the_suggestion_and_starts_over() {
        let mut s = Suggester::default();
        shown(&mut s, "Hello ", "there my friend");
        assert_eq!(s.step(text("Hello w", 500), &TUNING), [Effect::Hide]);
        assert_eq!(s.showing(), None);
        assert_eq!(s.step(Input::Tick { now_ms: 800 }, &TUNING).len(), 1);

        let mut s = Suggester::default();
        shown(&mut s, "Hello ", "there");
        assert_eq!(s.step(text("Hello there", 500), &TUNING), [Effect::Hide], "typed to the end");
        let mut s = Suggester::default();
        shown(&mut s, "Hello ", "there");
        assert_eq!(s.step(text("Hell", 500), &TUNING), [Effect::Hide], "deleted a character");
    }

    #[test]
    fn dismiss_hides_and_stays_quiet_until_the_text_changes() {
        let mut s = Suggester::default();
        let generation = shown(&mut s, "Hello ", "there");
        assert_eq!(s.step(Input::Dismiss, &TUNING), [Effect::Hide]);
        assert_eq!(s.step(Input::Tick { now_ms: 9_000 }, &TUNING), []);
        assert_eq!(s.step(text("Hello ", 9_100), &TUNING), []);
        assert_eq!(s.step(Input::Tick { now_ms: 19_000 }, &TUNING), []);
        assert_eq!(s.step(Input::Reply { generation, text: "x", now_ms: 0 }, &TUNING), []);
        s.step(text("Hello y", 20_000), &TUNING);
        assert_eq!(s.step(Input::Tick { now_ms: 20_300 }, &TUNING).len(), 1);
    }

    #[test]
    fn dismiss_drops_a_request_that_is_out() {
        let mut s = Suggester::default();
        s.step(text("Hello ", 0), &TUNING);
        s.step(Input::Tick { now_ms: 300 }, &TUNING);
        assert_eq!(s.step(Input::Dismiss, &TUNING), []);
        assert_eq!(s.step(Input::Reply { generation: 2, text: "there", now_ms: 400 }, &TUNING), []);
        assert_eq!(s.showing(), None);
    }

    #[test]
    fn a_focus_change_forgets_the_text_the_suggestion_and_pending_replies() {
        let mut s = Suggester::default();
        shown(&mut s, "Hello ", "there");
        assert_eq!(s.step(Input::FocusChanged, &TUNING), [Effect::Hide]);
        assert_eq!(s, Suggester { generation: s.generation, ..Suggester::default() });
        assert_eq!(s.step(Input::AcceptAll { now_ms: 0 }, &TUNING), []);

        let mut s = Suggester::default();
        s.step(text("Hello ", 0), &TUNING);
        s.step(Input::Tick { now_ms: 300 }, &TUNING);
        s.step(Input::FocusChanged, &TUNING);
        assert_eq!(s.step(Input::Reply { generation: 2, text: "there", now_ms: 400 }, &TUNING), []);
        // The same text in the new field is new text.
        s.step(text("Hello ", 500), &TUNING);
        assert_eq!(s.step(Input::Tick { now_ms: 800 }, &TUNING).len(), 1);
    }

    #[test]
    fn suggest_now_asks_at_once_even_with_little_text() {
        let mut s = Suggester::default();
        s.step(text("H", 0), &TUNING);
        assert_eq!(
            s.step(Input::SuggestNow { now_ms: 10 }, &TUNING),
            [Effect::Ask { generation: 3, before: "H".into(), after: String::new(), long: false }]
        );
    }

    #[test]
    fn a_longer_draft_uses_the_draft_limit_and_may_span_lines() {
        let mut s = Suggester::default();
        shown(&mut s, "Dear team, ", "thanks");
        let asked = s.step(Input::LongerDraft { now_ms: 1_000 }, &TUNING);
        assert_eq!(asked[0], Effect::Hide);
        let Effect::Ask { generation, long: true, .. } = &asked[1] else { panic!("{asked:?}") };
        let reply = "one two three four five six seven\neight";
        let got = s.step(Input::Reply { generation: *generation, text: reply, now_ms: 1_900 }, &TUNING);
        assert_eq!(got[0], Effect::Show { text: reply.into() });
        assert_eq!(got[1], Effect::Count(Event::Shown { wait_ms: 900 }));
        s.step(Input::AcceptWord { now_ms: 2_000 }, &TUNING);
        assert_eq!(s.showing(), Some(" two three four five six seven\neight"));
    }

    #[test]
    fn a_failed_stream_before_a_heading_leaves_no_words_to_take() {
        let (mut s, generation) = before_section();
        s.step(Input::Partial { generation, text: "## What", now_ms: 310 }, &TUNING);
        s.step(Input::Failed { generation }, &TUNING);
        assert_eq!(s.step(Input::AcceptAll { now_ms: 330 }, &TUNING), []);
    }

    #[test]
    fn only_requested_previews_are_explicit() {
        let (mut s, _) = before_section();
        assert!(!s.explicit());
        s.step(Input::SuggestNow { now_ms: 400 }, &TUNING);
        assert!(s.explicit());
        s.step(text("new field", 500), &TUNING);
        s.step(Input::Tick { now_ms: 900 }, &TUNING);
        assert!(!s.explicit());
    }

    fn context<'a>(before: &'a str) -> PromptContext<'a> {
        PromptContext { before, max_words: 12, ..PromptContext::default() }
    }

    #[test]
    fn the_prompt_ends_with_the_text_before_the_cursor() {
        let got = prompt(&context("Dear Sam,\nThank you for"));
        assert!(got.ends_with("Text so far:\nDear Sam,\nThank you for"), "{got}");
        assert!(got.contains("at most 12 words, on one line"));
        assert!(!got.contains("App:") && !got.contains("<<<"));
    }

    #[test]
    fn the_prompt_carries_the_app_instructions_and_extra_context_when_given() {
        let instructions = ["Write British English.".to_string(), " ".to_string()];
        let learned = ["Often writes: kind regards".to_string()];
        let got = prompt(&PromptContext {
            after: " tomorrow.",
            app_name: "Mail",
            instructions: &instructions,
            learned: &learned,
            clipboard: Some("ticket 4411"),
            previous_window: Some("  "),
            long: true,
            max_words: 80,
            ..context("See you")
        });
        assert!(got.contains("App: Mail\n- Write British English.\n- Often writes: kind regards\n"), "{got}");
        assert!(got.contains("Recently copied text:\n<<<\nticket 4411\n>>>\n"));
        assert!(!got.contains("window used just before"));
        assert!(got.contains("Text after the cursor (do not repeat it):\n<<<\n tomorrow.\n>>>\n"));
        assert!(got.contains("at most 80 words") && !got.contains("on one line"));
        assert!(got.ends_with("Text so far:\nSee you"));
    }

    #[test]
    fn long_text_is_cut_to_the_part_nearest_the_cursor() {
        let before = format!("{}END", "é".repeat(BEFORE_CHARS + 10));
        let after = "ü".repeat(AFTER_CHARS + 10);
        let clipboard = "ж".repeat(EXTRA_CHARS + 10);
        let got = prompt(&PromptContext { after: &after, clipboard: Some(&clipboard), ..context(&before) });
        let tail = got.rsplit("Text so far:\n").next().unwrap();
        assert_eq!(tail.chars().count(), BEFORE_CHARS);
        assert!(tail.ends_with("END"));
        assert_eq!(got.matches('ü').count(), AFTER_CHARS);
        assert_eq!(got.matches('ж').count(), EXTRA_CHARS);
    }

    #[test]
    fn cutting_handles_short_and_empty_text() {
        assert_eq!(last_chars("abc", 2), "bc");
        assert_eq!(last_chars("abc", 3), "abc");
        assert_eq!(last_chars("abc", 9), "abc");
        assert_eq!(last_chars("abc", 0), "");
        assert_eq!(last_chars("", 2), "");
        assert_eq!(first_chars("héllo", 2), "hé");
        assert_eq!(first_chars("hé", 9), "hé");
        assert_eq!(first_chars("hé", 0), "");
    }
}
