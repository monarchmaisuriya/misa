//! Decides whether one window is private, from what accessibility says about it.
//!
//! A read that fails is not the same as an attribute that is not there. When a
//! browser does not answer, its window counts as private.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use cidre::{arc, ax, cf, ns, os};

use super::{is_identifier_private, shared_detector};

/// Browser names, matched against whole words of an app name.
const BROWSER_WORDS: &[&str] = &[
    "arc",
    "brave",
    "chrome",
    "chromium",
    "comet",
    "duckduckgo",
    "edge",
    "firefox",
    "librewolf",
    "opera",
    "orion",
    "safari",
    "tor",
    "vivaldi",
    "waterfox",
    "zen",
];

pub(super) fn is_browser(app_name: &str) -> bool {
    app_name
        .to_lowercase()
        .split_whitespace()
        .any(|word| BROWSER_WORDS.contains(&word))
}

/// What reading a text attribute gave.
#[derive(Debug, PartialEq)]
enum TextAttr {
    Value(String),
    Missing,
    Failed,
}

impl TextAttr {
    fn read(element: &ax::UiElement, attr: &ax::Attr) -> Self {
        match element.attr_value(attr) {
            Ok(value) if value.get_type_id() == cf::String::type_id() => {
                // Safety: the type is checked above.
                let text: &cf::String = unsafe { std::mem::transmute(&*value) };
                Self::Value(text.to_string())
            }
            Ok(_) => Self::Missing,
            Err(error) => Self::from_error(error),
        }
    }

    fn from_error(error: os::Error) -> Self {
        if is_missing(error) {
            Self::Missing
        } else {
            Self::Failed
        }
    }
}

/// Whether an accessibility error says that the attribute is not there, as
/// opposed to the app not answering.
fn is_missing(error: os::Error) -> bool {
    error == ax::err::NO_VALUE || error == ax::err::ATTR_UNSUPPORTED
}

/// `None` when the answer depends on an attribute that could not be read.
fn judge(
    title: &TextAttr,
    identifier: &TextAttr,
    is_private_title: impl FnOnce(&str) -> bool,
) -> Option<bool> {
    if matches!(identifier, TextAttr::Value(id) if is_identifier_private(id)) {
        return Some(true);
    }
    if matches!(title, TextAttr::Value(text) if is_private_title(text)) {
        return Some(true);
    }
    if *title == TextAttr::Failed || *identifier == TextAttr::Failed {
        return None;
    }
    Some(false)
}

/// A window's title, and whether the window is private.
#[derive(Debug)]
pub(crate) struct CheckedWindow {
    pub title: Option<String>,
    pub private: bool,
}

pub(crate) fn check_window(app_name: &str, pid: i32, window: &ax::UiElement) -> CheckedWindow {
    let title = TextAttr::read(window, ax::attr::title());
    let identifier = TextAttr::read(window, ax::attr::id());
    let private = judge(&title, &identifier, |text| {
        shared_detector().is_incognito(app_name, pid, text)
    })
    .unwrap_or_else(|| is_browser(app_name));
    CheckedWindow {
        title: match title {
            TextAttr::Value(text) => Some(text),
            _ => None,
        },
        private,
    }
}

/// Check the window an app has focused.
pub(crate) fn check_focused_window(app_name: &str, pid: i32) -> CheckedWindow {
    let app = ax::UiElement::with_app_pid(pid);
    match app.attr_value(ax::attr::focused_window()) {
        Ok(value) if value.get_type_id() == ax::UiElement::type_id() => {
            check_window(app_name, pid, as_element(&value))
        }
        Err(error) if !is_missing(error) => CheckedWindow {
            title: None,
            private: is_browser(app_name),
        },
        _ => CheckedWindow {
            title: None,
            private: false,
        },
    }
}

/// Whether a button, field or other element sits in a private window. An
/// element of a browser whose window is not known counts as private.
pub(crate) fn is_element_private(element: &ax::UiElement) -> bool {
    let Ok(pid) = element.pid() else {
        return true;
    };
    let app_name = ns::RunningApp::with_pid(pid)
        .and_then(|app| app.localized_name())
        .map(|name| name.to_string())
        .unwrap_or_default();
    match element.attr_value(ax::attr::window()) {
        Ok(value) if value.get_type_id() == ax::UiElement::type_id() => {
            check_window(&app_name, pid, as_element(&value)).private
        }
        _ => is_browser(&app_name),
    }
}

/// The caller has checked that `value` is an accessibility element.
fn as_element(value: &arc::R<cf::Type>) -> &ax::UiElement {
    // Safety: see above.
    unsafe { std::mem::transmute(&**value) }
}

/// Whether the focused window is private, and whether that has changed.
///
/// One thread notices the change, others act later: a text buffer is written
/// out after a pause, the clipboard is polled, a screenshot reuses a frame. So
/// it is not enough to know the state now. Each of them remembers the last
/// `changes` it saw.
#[derive(Debug, Default)]
pub struct PrivateFocus {
    private: AtomicBool,
    changes: AtomicU64,
}

impl PrivateFocus {
    pub const fn new() -> Self {
        Self {
            private: AtomicBool::new(false),
            changes: AtomicU64::new(0),
        }
    }

    pub(crate) fn set(&self, private: bool) {
        if self.private.swap(private, Ordering::SeqCst) != private {
            self.changes.fetch_add(1, Ordering::SeqCst);
        }
    }

    pub(crate) fn is_private(&self) -> bool {
        self.private.load(Ordering::SeqCst)
    }

    pub fn changes(&self) -> u64 {
        self.changes.load(Ordering::SeqCst)
    }

    /// Whether a private window had focus at any time since `seen` was last
    /// updated. Updates `seen`.
    pub(crate) fn was_private_since(&self, seen: &mut u64) -> bool {
        let changes = self.changes();
        let changed = std::mem::replace(seen, changes) != changes;
        changed || self.is_private()
    }
}

/// The focus state of this Mac.
pub static PRIVATE_FOCUS: PrivateFocus = PrivateFocus::new();

#[cfg(test)]
mod tests {
    use super::*;

    fn value(text: &str) -> TextAttr {
        TextAttr::Value(text.to_string())
    }

    fn has_marker(title: &str) -> bool {
        title.contains("Private")
    }

    #[test]
    fn a_window_that_did_not_answer_is_not_called_normal() {
        let docs = value("Docs");
        assert_eq!(judge(&docs, &TextAttr::Failed, has_marker), None);
        assert_eq!(judge(&TextAttr::Failed, &TextAttr::Missing, has_marker), None);
    }

    #[test]
    fn a_missing_attribute_does_not_make_a_window_private() {
        assert_eq!(judge(&value("Docs"), &TextAttr::Missing, has_marker), Some(false));
        assert_eq!(judge(&TextAttr::Missing, &TextAttr::Missing, has_marker), Some(false));
    }

    #[test]
    fn one_private_mark_is_enough() {
        let arc_id = value("bigIncognitoBrowserWindow-1");
        assert_eq!(judge(&TextAttr::Failed, &arc_id, has_marker), Some(true));
        assert_eq!(judge(&value("Private"), &TextAttr::Failed, has_marker), Some(true));
    }

    #[test]
    fn a_timeout_is_a_failed_read_and_an_absent_attribute_is_not() {
        assert_eq!(TextAttr::from_error(ax::err::CANNOT_COMPLETE), TextAttr::Failed);
        assert_eq!(TextAttr::from_error(ax::err::NO_VALUE), TextAttr::Missing);
        assert_eq!(TextAttr::from_error(ax::err::ATTR_UNSUPPORTED), TextAttr::Missing);
    }

    #[test]
    fn a_window_of_a_process_that_is_gone_is_private_only_for_a_browser() {
        // No process has this id, so every read fails.
        let pid = i32::MAX;
        assert!(check_focused_window("Orion", pid).private);
        assert!(!check_focused_window("TextEdit", pid).private);
    }

    #[test]
    fn a_visit_to_a_private_window_is_noticed_after_it_ended() {
        let focus = PrivateFocus::new();
        let mut seen = focus.changes();
        assert!(!focus.was_private_since(&mut seen));

        focus.set(true);
        assert!(focus.was_private_since(&mut seen));
        assert!(focus.was_private_since(&mut seen), "still focused");

        focus.set(false);
        assert!(focus.was_private_since(&mut seen), "ended since the last look");
        assert!(!focus.was_private_since(&mut seen));

        focus.set(true);
        focus.set(false);
        assert!(focus.was_private_since(&mut seen), "began and ended in between");
    }
}
