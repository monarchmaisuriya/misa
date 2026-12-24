//! The text that was selected when the selected-text shortcut was pressed.
//! It stays in the recorder's memory, never in a file or a program argument,
//! until the popup takes it once, or for at most `KEEP_FOR`.

use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How long a held selection waits for the popup.
pub const KEEP_FOR: Duration = Duration::from_secs(60);
/// The most characters held; the rest of a longer selection is dropped.
pub const LONGEST: usize = 20_000;

#[derive(Default)]
pub struct Held {
    text: Option<(String, Instant)>,
}

impl Held {
    pub const fn new() -> Self {
        Self { text: None }
    }

    /// Holds `text`, replacing an older selection.
    pub fn hold(&mut self, text: String, now: Instant) {
        self.text = Some((text.chars().take(LONGEST).collect(), now));
    }

    /// Hands the held text out once, unless it waited longer than `KEEP_FOR`.
    pub fn take(&mut self, now: Instant) -> Option<String> {
        let (text, at) = self.text.take()?;
        (now.saturating_duration_since(at) <= KEEP_FOR).then_some(text)
    }
}

static HELD: Mutex<Held> = Mutex::new(Held::new());

pub fn hold(text: String) {
    HELD.lock().unwrap_or_else(|e| e.into_inner()).hold(text, Instant::now());
}

pub fn take() -> Option<String> {
    HELD.lock().unwrap_or_else(|e| e.into_inner()).take(Instant::now())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn held_text_is_handed_out_once() {
        let mut held = Held::new();
        let now = Instant::now();
        held.hold("hello".into(), now);
        assert_eq!(held.take(now), Some("hello".into()));
        assert_eq!(held.take(now), None);
    }

    #[test]
    fn held_text_expires_after_a_minute() {
        let mut held = Held::new();
        let now = Instant::now();
        held.hold("old".into(), now);
        assert_eq!(held.take(now + KEEP_FOR + Duration::from_millis(1)), None);
        held.hold("fresh".into(), now);
        assert_eq!(held.take(now + KEEP_FOR), Some("fresh".into()));
    }

    #[test]
    fn a_newer_selection_replaces_the_older_one_and_long_text_is_cut() {
        let mut held = Held::new();
        let now = Instant::now();
        held.hold("first".into(), now);
        held.hold("é".repeat(LONGEST + 5), now);
        assert_eq!(held.take(now).unwrap().chars().count(), LONGEST);
    }
}
