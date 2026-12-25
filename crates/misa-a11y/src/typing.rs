//! Reading the text field a person is typing in, typing into it, and
//! watching keys before the front app sees them. Writing help is built on
//! these three; this file decides nothing about what to suggest.

/// Marks a key press Misa posted itself. macOS carries this number on the
/// event (`kCGEventSourceUserData`), so a tap can tell Misa's typing from
/// the person's. The value spells "MISA" in ASCII.
pub const OWN_EVENT_MARK: i64 = 0x4D49_5341;

/// True for a key press that carries Misa's mark. Every tap skips these: the
/// recorder must not store them as typing, and the writing tap must not
/// answer its own keys.
pub fn is_own_event(user_data: i64) -> bool {
    user_data == OWN_EVENT_MARK
}

/// A rectangle on screen, in points, measured from the top-left corner of
/// the main display.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScreenRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// What is known about the element with keyboard focus.
#[derive(Debug, Clone, PartialEq)]
pub struct FocusedField {
    pub pid: i32,
    /// Bundle identifier such as `com.apple.TextEdit`; empty when unknown.
    pub app_id: String,
    pub app_name: String,
    pub role: String,
    /// A password field. Its text is never read.
    pub secure: bool,
    pub private_window: bool,
    /// False when the app gave no text or no cursor place. `before`, `after`
    /// and `selected` are then empty.
    pub readable: bool,
    pub before: String,
    pub after: String,
    pub selected: String,
    /// Where the cursor is drawn: a box of no width, as tall as the line.
    pub caret: Option<ScreenRect>,
    /// True when the app did not say where the cursor is and `caret` is a
    /// guess from the field's frame.
    pub caret_estimated: bool,
    /// The whole field.
    pub frame: Option<ScreenRect>,
}

/// Whether a box an app gave for text near the cursor can be a real place.
/// Apps that cannot place a range answer with an empty box, the screen
/// corner, or a whole line.
pub fn plausible_bounds(rect: ScreenRect, one_character: bool) -> bool {
    [rect.x, rect.y, rect.width, rect.height].iter().all(|n| n.is_finite())
        && (rect.x != 0.0 || rect.y != 0.0)
        && rect.height > 0.0
        && rect.height < 400.0
        && !(one_character && rect.width > 100.0)
}

fn is_line_break(ch: char) -> bool {
    matches!(ch, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// Finds the cursor from the boxes an app gives for text ranges. `location`
/// is the cursor in UTF-16 units, `before` and `after` the characters on
/// each side of it, and `bounds` answers (location, length) with a box.
///
/// The character before the cursor is asked first, because many apps do
/// not answer for an empty range. A line break before the cursor is skipped:
/// its box is on the line above.
pub fn caret_from_bounds(
    before: Option<char>,
    after: Option<char>,
    location: usize,
    bounds: &mut dyn FnMut(usize, usize) -> Option<ScreenRect>,
) -> Option<ScreenRect> {
    if let Some(ch) = before.filter(|ch| !is_line_break(*ch)) {
        let units = ch.len_utf16();
        if let Some(start) = location.checked_sub(units) {
            if let Some(rect) = bounds(start, units).filter(|rect| plausible_bounds(*rect, true)) {
                return Some(ScreenRect { x: rect.x + rect.width, width: 0.0, ..rect });
            }
        }
    }
    if let Some(ch) = after {
        if let Some(rect) = bounds(location, ch.len_utf16()).filter(|rect| plausible_bounds(*rect, true)) {
            return Some(ScreenRect { width: 0.0, ..rect });
        }
    }
    bounds(location, 0)
        .filter(|rect| plausible_bounds(*rect, false))
        .map(|rect| ScreenRect { width: 0.0, ..rect })
}

const ESTIMATED_INSET: f64 = 4.0;
const ESTIMATED_LINE_HEIGHT: f64 = 16.0;

/// A guess at the cursor for an app that does not say where it is: the
/// start of the field's first line.
pub fn estimated_caret(frame: ScreenRect) -> ScreenRect {
    let height = ESTIMATED_LINE_HEIGHT.min(frame.height);
    let y = if frame.height < ESTIMATED_LINE_HEIGHT * 2.0 {
        frame.y + (frame.height - height) / 2.0
    } else {
        frame.y + ESTIMATED_INSET
    };
    ScreenRect { x: frame.x + ESTIMATED_INSET, y, width: 0.0, height }
}

/// The web engine an app is built on, which decides how it is asked to
/// build the text tree that cursor places are read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebEngine {
    Electron,
    /// A Chromium browser, or an app that embeds one.
    Chromium,
    Other,
}

/// Tells the engine from the names in an app bundle's `Contents/Frameworks`.
pub fn web_engine_of(framework_names: impl IntoIterator<Item = impl AsRef<str>>) -> WebEngine {
    let mut engine = WebEngine::Other;
    for name in framework_names {
        match name.as_ref() {
            "Electron Framework.framework" => return WebEngine::Electron,
            name if name.ends_with(" Framework.framework") => engine = WebEngine::Chromium,
            _ => {}
        }
    }
    engine
}

/// The engine of the app bundle at `bundle`.
pub fn web_engine_at(bundle: &std::path::Path) -> WebEngine {
    let Ok(entries) = std::fs::read_dir(bundle.join("Contents/Frameworks")) else {
        return WebEngine::Other;
    };
    web_engine_of(entries.flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()))
}

/// Which accessibility switches to set on an app so it builds its text tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextTreeAsk {
    /// `AXManualAccessibility`, which only Electron answers.
    pub manual: bool,
    /// `AXEnhancedUserInterface`, which tells the app a screen reader runs.
    /// It can change how an app behaves, so it is set only where needed.
    pub enhanced: bool,
}

/// `compatibility` is the app's own rule asking for the stronger switch.
pub fn text_tree_ask(engine: WebEngine, compatibility: bool) -> TextTreeAsk {
    TextTreeAsk {
        manual: engine == WebEngine::Electron,
        enhanced: compatibility || engine == WebEngine::Chromium,
    }
}

/// The modifier keys held with a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Held {
    pub control: bool,
    pub option: bool,
    pub shift: bool,
    pub command: bool,
}

/// One thing the key tap saw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TapEvent {
    /// A key went down. `code` is the macOS virtual key code.
    KeyDown { code: u16, held: Held, repeat: bool },
    /// A modifier key went down or up. `code` names which one.
    Modifier { code: u16, held: Held },
    MouseDown,
    MouseUp,
}

/// What the tap does with a key press. Mouse and modifier events always
/// pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// The front app gets the key.
    Pass,
    /// The front app never sees the key.
    Swallow,
    /// The front app gets the key with no modifier held.
    PassWithoutModifiers,
}

/// Splits a field's text at a cursor given in UTF-16 units, which is how
/// macOS counts. Returns the text before the selection, the selection, and
/// the text after it. `None` when the range does not fit the text.
pub fn split_at_utf16(text: &str, location: usize, length: usize) -> Option<(&str, &str, &str)> {
    let end = location.checked_add(length)?;
    let mut units = 0usize;
    let (mut start_at, mut end_at) = (None, None);
    for (at, ch) in text.char_indices() {
        if units == location {
            start_at = Some(at);
        }
        if units == end {
            end_at = Some(at);
        }
        units += ch.len_utf16();
    }
    if units == location {
        start_at = Some(text.len());
    }
    if units == end {
        end_at = Some(text.len());
    }
    let (start_at, end_at) = (start_at?, end_at?);
    Some((&text[..start_at], &text[start_at..end_at], &text[end_at..]))
}

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::{
    ask_for_text_tree, front_app_id, press_backspace, press_key, read_focused_field, run_key_tap,
    type_text,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_mark_counts_as_misas_own_key() {
        assert!(is_own_event(OWN_EVENT_MARK));
        assert!(!is_own_event(0));
        assert!(!is_own_event(OWN_EVENT_MARK + 1));
    }

    #[test]
    fn text_splits_at_a_cursor_counted_in_utf16_units() {
        assert_eq!(split_at_utf16("hello", 2, 0), Some(("he", "", "llo")));
        assert_eq!(split_at_utf16("hello", 5, 0), Some(("hello", "", "")));
        assert_eq!(split_at_utf16("hello", 1, 3), Some(("h", "ell", "o")));
        // An emoji is two UTF-16 units and four bytes.
        assert_eq!(split_at_utf16("a😀b", 3, 0), Some(("a😀", "", "b")));
        assert_eq!(split_at_utf16("a😀b", 1, 2), Some(("a", "😀", "b")));
        assert_eq!(split_at_utf16("", 0, 0), Some(("", "", "")));
    }

    #[test]
    fn a_cursor_outside_the_text_or_inside_a_character_is_refused() {
        assert_eq!(split_at_utf16("hello", 6, 0), None);
        assert_eq!(split_at_utf16("hello", 4, 3), None);
        assert_eq!(split_at_utf16("a😀b", 2, 0), None);
        assert_eq!(split_at_utf16("abc", usize::MAX, 2), None);
    }
    const CHAR: ScreenRect = ScreenRect { x: 100.0, y: 50.0, width: 8.0, height: 18.0 };

    #[test]
    fn bounds_an_app_made_up_are_refused() {
        assert!(plausible_bounds(CHAR, true));
        assert!(!plausible_bounds(ScreenRect { x: 0.0, y: 0.0, ..CHAR }, true), "the screen corner");
        assert!(plausible_bounds(ScreenRect { x: 0.0, ..CHAR }, true), "the left screen edge is a real place");
        assert!(!plausible_bounds(ScreenRect { height: 0.0, ..CHAR }, true));
        assert!(!plausible_bounds(ScreenRect { height: 400.0, ..CHAR }, true));
        assert!(!plausible_bounds(ScreenRect { x: f64::NAN, ..CHAR }, true));
        assert!(!plausible_bounds(ScreenRect { width: f64::INFINITY, ..CHAR }, false));
        assert!(!plausible_bounds(ScreenRect { width: 100.5, ..CHAR }, true), "wider than one character");
        assert!(plausible_bounds(ScreenRect { width: 100.5, ..CHAR }, false));
    }

    /// Answers `caret_from_bounds` from a list of ((location, length), box)
    /// and records what was asked.
    fn caret(
        before: Option<char>,
        after: Option<char>,
        location: usize,
        known: &[((usize, usize), ScreenRect)],
    ) -> (Option<ScreenRect>, Vec<(usize, usize)>) {
        let mut asked = Vec::new();
        let found = caret_from_bounds(before, after, location, &mut |at, length| {
            asked.push((at, length));
            known.iter().find(|(range, _)| *range == (at, length)).map(|(_, rect)| *rect)
        });
        (found, asked)
    }

    #[test]
    fn the_cursor_is_the_trailing_edge_of_the_character_before_it() {
        let after_char = ScreenRect { x: 300.0, ..CHAR };
        let (found, asked) = caret(Some('a'), Some('b'), 5, &[((4, 1), CHAR), ((5, 1), after_char), ((5, 0), after_char)]);
        assert_eq!(found, Some(ScreenRect { x: 108.0, width: 0.0, ..CHAR }));
        assert_eq!(asked, [(4, 1)], "nothing else is asked once one answer is good");
    }

    #[test]
    fn a_character_of_two_units_is_asked_for_whole() {
        let (found, asked) = caret(Some('\u{1F600}'), None, 6, &[((4, 2), CHAR)]);
        assert_eq!(found, Some(ScreenRect { x: 108.0, width: 0.0, ..CHAR }));
        assert_eq!(asked, [(4, 2)]);
    }

    #[test]
    fn after_a_line_break_the_cursor_comes_from_the_character_after_it() {
        // The line break's own box is on the line above the cursor.
        let next_line = ScreenRect { x: 20.0, y: 70.0, ..CHAR };
        let (found, asked) = caret(Some('\n'), Some('b'), 5, &[((4, 1), CHAR), ((5, 1), next_line)]);
        assert_eq!(found, Some(ScreenRect { width: 0.0, ..next_line }));
        assert_eq!(asked, [(5, 1)]);
    }

    #[test]
    fn an_empty_range_is_the_last_thing_asked() {
        let (found, asked) = caret(Some('a'), Some('b'), 5, &[((5, 0), CHAR)]);
        assert_eq!(found, Some(ScreenRect { width: 0.0, ..CHAR }));
        assert_eq!(asked, [(4, 1), (5, 1), (5, 0)]);
        let (found, asked) = caret(None, None, 0, &[]);
        assert_eq!(found, None);
        assert_eq!(asked, [(0, 0)]);
    }

    #[test]
    fn an_implausible_answer_falls_through_to_the_next_question() {
        let whole_line = ScreenRect { width: 600.0, ..CHAR };
        let corner = ScreenRect { x: 0.0, y: 0.0, ..CHAR };
        let good = ScreenRect { x: 300.0, ..CHAR };
        let (found, _) = caret(Some('a'), Some('b'), 5, &[((4, 1), whole_line), ((5, 1), corner), ((5, 0), good)]);
        assert_eq!(found, Some(ScreenRect { width: 0.0, ..good }));
    }

    #[test]
    fn a_cursor_guessed_from_the_field_sits_at_its_leading_edge() {
        let one_line = ScreenRect { x: 200.0, y: 100.0, width: 400.0, height: 24.0 };
        assert_eq!(estimated_caret(one_line), ScreenRect { x: 204.0, y: 104.0, width: 0.0, height: 16.0 });
        let tall = ScreenRect { height: 300.0, ..one_line };
        assert_eq!(estimated_caret(tall), ScreenRect { x: 204.0, y: 104.0, width: 0.0, height: 16.0 });
        let short = ScreenRect { height: 30.0, ..one_line };
        assert_eq!(estimated_caret(short).y, 107.0, "centred while under two lines tall");
        let tiny = ScreenRect { height: 10.0, ..one_line };
        assert_eq!(estimated_caret(tiny), ScreenRect { x: 204.0, y: 100.0, width: 0.0, height: 10.0 });
    }

    #[test]
    fn the_web_engine_is_told_from_the_bundled_framework_names() {
        assert_eq!(web_engine_of(["Electron Framework.framework", "Squirrel.framework"]), WebEngine::Electron);
        assert_eq!(web_engine_of(["Some Browser Framework.framework"]), WebEngine::Chromium);
        assert_eq!(web_engine_of(["Some Browser Framework.framework", "Electron Framework.framework"]), WebEngine::Electron);
        assert_eq!(web_engine_of(["Sparkle.framework", "Framework.framework", "Notes"]), WebEngine::Other);
        assert_eq!(web_engine_of(Vec::<String>::new()), WebEngine::Other);
    }

    #[test]
    fn the_web_engine_is_read_from_the_frameworks_folder_of_a_bundle() {
        let bundle = tempfile::tempdir().unwrap();
        assert_eq!(web_engine_at(bundle.path()), WebEngine::Other, "no Frameworks folder");
        let frameworks = bundle.path().join("Contents/Frameworks");
        std::fs::create_dir_all(frameworks.join("Electron Framework.framework")).unwrap();
        assert_eq!(web_engine_at(bundle.path()), WebEngine::Electron);
    }

    #[test]
    fn each_engine_is_asked_for_its_text_tree_its_own_way() {
        let ask = |manual, enhanced| TextTreeAsk { manual, enhanced };
        assert_eq!(text_tree_ask(WebEngine::Electron, false), ask(true, false));
        assert_eq!(text_tree_ask(WebEngine::Electron, true), ask(true, true));
        assert_eq!(text_tree_ask(WebEngine::Chromium, false), ask(false, true));
        assert_eq!(text_tree_ask(WebEngine::Other, false), ask(false, false), "a native app is left alone");
        assert_eq!(text_tree_ask(WebEngine::Other, true), ask(false, true));
    }
}
