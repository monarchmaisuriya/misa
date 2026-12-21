//! Finds private browser windows that are on screen, focused or not.
//!
//! The window list used for screenshots carries only the page title. Chrome,
//! for example, adds its "(Incognito)" marker to the accessibility title and
//! not to the native title. So each browser is asked for its windows through
//! the accessibility API, and the answer is matched by window id.
//!
//! When a window cannot be checked it is hidden: a missing normal window does
//! less harm than a recorded private one.

use std::collections::HashMap;

use cidre::{arc, ax, cf, objc};
use tracing::debug;

use super::{is_identifier_private, shared_detector};

/// How long one accessibility call to a browser may take.
const AX_TIMEOUT_SECS: f32 = 0.5;

/// Browser names, matched against whole words of an app name.
const BROWSER_WORDS: &[&str] = &[
    "arc", "brave", "chrome", "chromium", "comet", "edge", "firefox", "opera", "safari", "vivaldi",
    "zen",
];

unsafe extern "C" {
    /// The window id of an accessibility window element. Not in Apple's public
    /// headers; there is no public call that returns it.
    fn _AXUIElementGetWindow(element: &ax::UiElement, window_id: *mut u32) -> i32;
}

/// A window from the screenshot window list.
#[derive(Debug, Clone)]
pub struct ListedWindow {
    pub id: u32,
    pub pid: i32,
    pub app_name: String,
    pub title: String,
    pub on_screen: bool,
}

/// Which of a browser's windows are private, by window id.
type PrivateById = HashMap<u32, bool>;

/// Ids of the windows to leave out of a screenshot because they are private.
pub fn private_window_ids(windows: &[ListedWindow]) -> Vec<u32> {
    windows_to_hide(windows, read_browser_windows)
}

/// Decide which windows to hide. `read_browser` returns `None` when the
/// browser's windows could not be read.
fn windows_to_hide(
    windows: &[ListedWindow],
    mut read_browser: impl FnMut(i32, &str) -> Option<PrivateById>,
) -> Vec<u32> {
    let mut browsers: HashMap<i32, Option<PrivateById>> = HashMap::new();
    for w in windows {
        if w.on_screen && is_browser(&w.app_name) {
            browsers
                .entry(w.pid)
                .or_insert_with(|| read_browser(w.pid, &w.app_name));
        }
    }

    windows
        .iter()
        .filter(|w| match browsers.get(&w.pid) {
            None => false,
            Some(None) => true,
            Some(Some(known)) => match known.get(&w.id) {
                Some(private) => *private,
                // Menus and popups have no title and are not reported. They
                // can belong to a private window when there is one.
                None => !w.title.is_empty() || known.values().any(|private| *private),
            },
        })
        .map(|w| w.id)
        .collect()
}

fn is_browser(app_name: &str) -> bool {
    app_name
        .to_lowercase()
        .split_whitespace()
        .any(|word| BROWSER_WORDS.contains(&word))
}

/// Ask a browser which of its windows are private.
fn read_browser_windows(pid: i32, app_name: &str) -> Option<PrivateById> {
    let known = objc::ar_pool(|| {
        let app = ax::UiElement::with_app_pid(pid);
        app.set_messaging_timeout_secs(AX_TIMEOUT_SECS).ok()?;
        let value = app.attr_value(ax::attr::windows()).ok()?;
        if value.get_type_id() != cf::Array::type_id() {
            return None;
        }
        // Safety: the type is checked above, and this attribute holds windows.
        let windows: arc::R<cf::ArrayOf<ax::UiElement>> = unsafe { std::mem::transmute(value) };

        let mut known = PrivateById::new();
        for window in windows.iter() {
            let _ = window.set_messaging_timeout_secs(AX_TIMEOUT_SECS);
            let title = string_attr(window, ax::attr::title());
            let identifier = string_attr(window, ax::attr::id());
            let private = identifier.as_deref().is_some_and(is_identifier_private)
                || title
                    .as_deref()
                    .is_some_and(|t| shared_detector().is_incognito(app_name, pid, t));

            let mut id = 0;
            // Safety: `id` outlives the call.
            let has_id = unsafe { _AXUIElementGetWindow(window, &mut id) } == 0;
            if !has_id && private {
                // A private window that cannot be singled out.
                return None;
            }
            if has_id && (private || title.is_some()) {
                known.insert(id, private);
            }
        }
        Some(known)
    });
    if known.is_none() {
        debug!("could not read the windows of {app_name}; leaving all of them out");
    }
    known
}

fn string_attr(element: &ax::UiElement, attr: &ax::Attr) -> Option<String> {
    let value = element.attr_value(attr).ok()?;
    (value.get_type_id() == cf::String::type_id()).then(|| {
        // Safety: the type is checked above.
        let text: &cf::String = unsafe { std::mem::transmute(&*value) };
        text.to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(id: u32, pid: i32, app_name: &str, title: &str) -> ListedWindow {
        ListedWindow {
            id,
            pid,
            app_name: app_name.to_string(),
            title: title.to_string(),
            on_screen: true,
        }
    }

    #[test]
    fn hides_a_private_window_beside_a_normal_one() {
        let windows = [
            window(1, 10, "Google Chrome", "Docs"),
            window(2, 10, "Google Chrome", "Bank"),
            window(3, 20, "TextEdit", "Notes"),
        ];
        let hidden = windows_to_hide(&windows, |_, _| Some([(1, false), (2, true)].into()));
        assert_eq!(hidden, vec![2]);
    }

    #[test]
    fn hides_every_window_of_a_browser_that_cannot_be_read() {
        let windows = [
            window(1, 10, "Safari", "Docs"),
            window(2, 10, "Safari", ""),
            window(3, 20, "TextEdit", "Notes"),
        ];
        assert_eq!(windows_to_hide(&windows, |_, _| None), vec![1, 2]);
    }

    #[test]
    fn hides_a_titled_window_the_browser_did_not_report() {
        let windows = [
            window(1, 10, "Google Chrome", "Docs"),
            window(2, 10, "Google Chrome", "Unknown"),
        ];
        let hidden = windows_to_hide(&windows, |_, _| Some([(1, false)].into()));
        assert_eq!(hidden, vec![2]);
    }

    #[test]
    fn hides_untitled_popups_only_when_the_browser_has_a_private_window() {
        let windows = [
            window(1, 10, "Google Chrome", "Docs"),
            window(2, 10, "Google Chrome", ""),
        ];
        let normal = windows_to_hide(&windows, |_, _| Some([(1, false)].into()));
        assert_eq!(normal, Vec::<u32>::new());

        let private = windows_to_hide(&windows, |_, _| Some([(1, true)].into()));
        assert_eq!(private, vec![1, 2]);
    }

    #[test]
    fn reads_each_browser_process_once_and_other_apps_never() {
        let mut off_screen = window(4, 30, "Firefox", "Hidden");
        off_screen.on_screen = false;
        let windows = [
            window(1, 10, "Google Chrome", "A"),
            window(2, 10, "Google Chrome", "B"),
            window(3, 20, "Search", "C"),
            off_screen,
        ];
        let mut read = Vec::new();
        windows_to_hide(&windows, |pid, _| {
            read.push(pid);
            Some([(1, false), (2, false)].into())
        });
        assert_eq!(read, vec![10]);
    }
}
