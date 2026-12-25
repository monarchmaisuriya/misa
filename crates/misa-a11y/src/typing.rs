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
    /// Where the cursor is drawn, or the field's own frame when the app
    /// does not say.
    pub caret: Option<ScreenRect>,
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
    front_app_id, press_backspace, press_key, read_focused_field, run_key_tap, type_text,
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
}
