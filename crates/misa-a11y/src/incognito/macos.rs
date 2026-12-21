//! macOS incognito detector using AppleScript window properties.
//!
//! Chromium-based browsers (Chrome, Edge, Brave, Vivaldi, Opera) expose `mode`
//! and `incognito` properties on each window.  We iterate **all** windows and
//! match by title, since the captured window may not be the front window.
//! This is **locale-independent** and reliable for those browsers.
//!
//! Arc is **not** handled here — Arc 1.138+ broke its AppleScript bridge
//! entirely.  Arc incognito detection is handled in the tree walker via
//! `AXIdentifier` (which contains "bigIncognitoBrowserWindow" for incognito).
//!
//! Every browser's title is checked first for a private marker, via
//! [`super::titles::is_title_private`].

use std::collections::{HashMap, HashSet};
use std::io;
use std::process::{Command, Output, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use tracing::debug;

use super::titles::is_title_private;
use super::IncognitoDetector;

/// How long a cached AppleScript result is considered valid.
///
/// AppleScript calls take ~150-200 ms.  Caching avoids repeated round-trips
/// within a single capture cycle (typically 1-3 s).
const CACHE_TTL: Duration = Duration::from_secs(2);

/// Chromium-based browser names (lowercased) for which the AppleScript
/// window properties API is available.  Arc is excluded — its AppleScript
/// bridge is broken since v1.138.
const CHROMIUM_BROWSERS: &[&str] = &[
    "google chrome",
    "chrome",
    "chromium",
    "microsoft edge",
    "edge",
    "brave browser",
    "brave",
    "vivaldi",
    "opera",
    "comet",
];

/// Maps an app name to the AppleScript application identifier.
fn applescript_app_name(app_name: &str) -> &str {
    let lower = app_name.to_lowercase();
    match lower.as_str() {
        "chrome" => "Google Chrome",
        "edge" => "Microsoft Edge",
        "brave" => "Brave Browser",
        _ => app_name, // "Google Chrome", "Vivaldi", "Opera" work as-is
    }
}

/// Run a script, stopping it after [`APPLESCRIPT_TIMEOUT`].
fn run_applescript(script: &str) -> io::Result<Output> {
    let mut child = Command::new("osascript")
        .arg("-e")
        .arg(script)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let start = Instant::now();
    while child.try_wait()?.is_none() {
        if start.elapsed() >= APPLESCRIPT_TIMEOUT {
            child.kill()?;
            child.wait()?;
            return Err(io::ErrorKind::TimedOut.into());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    child.wait_with_output()
}

/// How long a failed AppleScript call is remembered. A failure usually means
/// macOS has not been told whether misa may control the browser, and that does
/// not change from one capture to the next.
const FAILURE_TTL: Duration = Duration::from_secs(60);

/// The longest an AppleScript call may take. Without a limit, a permission
/// prompt nobody answers would hold up every capture.
const APPLESCRIPT_TIMEOUT: Duration = Duration::from_secs(1);

/// One browser's private window titles, from a single AppleScript call.
struct BatchCache {
    /// `None` when the call failed.
    incognito_window_titles: Option<HashSet<String>>,
    timestamp: Instant,
}

impl BatchCache {
    fn is_fresh(&self) -> bool {
        let ttl = match self.incognito_window_titles {
            Some(_) => CACHE_TTL,
            None => FAILURE_TTL,
        };
        self.timestamp.elapsed() < ttl
    }
}

pub struct MacOSIncognitoDetector {
    /// Keyed by lowercased app name.
    cache: Mutex<HashMap<String, BatchCache>>,
}

impl MacOSIncognitoDetector {
    pub fn new() -> Self {
        Self {
            cache: Mutex::new(HashMap::new()),
        }
    }

    /// Returns `true` if the app name (lowercased) is a known Chromium
    /// browser that supports window property queries (excludes Arc).
    fn is_chromium_browser(app_name: &str) -> bool {
        let lower = app_name.to_lowercase();
        CHROMIUM_BROWSERS.iter().any(|b| lower.contains(b))
    }

    /// Query all incognito window titles via AppleScript.
    fn query_incognito_titles(app_name: &str) -> Option<HashSet<String>> {
        let as_name = applescript_app_name(app_name);

        let script = format!(
            r#"if application "{name}" is running then
    tell application "{name}"
        set result_list to ""
        repeat with w in every window
            set dominated to false
            try
                if mode of w is "incognito" then set dominated to true
            end try
            if not dominated then
                try
                    if incognito of w then set dominated to true
                end try
            end if
            if dominated then
                if result_list is "" then
                    set result_list to name of w
                else
                    set result_list to result_list & "~~~" & name of w
                end if
            end if
        end repeat
        if result_list is "" then return "none"
        return result_list
    end tell
else
    return "not_running"
end if"#,
            name = as_name,
        );

        let output = match run_applescript(&script) {
            Ok(o) => o,
            Err(e) => {
                debug!("incognito: osascript did not finish for {}: {}", as_name, e);
                return None;
            }
        };

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            debug!(
                "incognito: osascript failed for {} (exit={}): {}",
                as_name,
                output.status,
                stderr.trim()
            );
            return None;
        }

        let result = String::from_utf8_lossy(&output.stdout).trim().to_string();

        match result.as_str() {
            "not_running" => {
                debug!("incognito: {} is not running, skipping", as_name);
                None
            }
            "none" => {
                debug!("incognito: {} has no incognito windows", as_name);
                Some(HashSet::new())
            }
            _ => {
                let titles: HashSet<String> = result.split("~~~").map(|s| s.to_string()).collect();
                debug!(
                    "incognito: {} has {} incognito window(s): {:?}",
                    as_name,
                    titles.len(),
                    titles,
                );
                Some(titles)
            }
        }
    }

    /// Check if a window title belongs to an incognito window, using the
    /// batch cache.  One AppleScript call per browser per TTL interval.
    fn check_with_cache(&self, app_name: &str, window_title: &str) -> bool {
        let key = app_name.to_lowercase();
        // Held during the query, so monitors captured at the same time share
        // one AppleScript call.
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        if !cache.get(&key).is_some_and(BatchCache::is_fresh) {
            cache.insert(
                key.clone(),
                BatchCache {
                    incognito_window_titles: Self::query_incognito_titles(app_name),
                    timestamp: Instant::now(),
                },
            );
        }
        cache[&key]
            .incognito_window_titles
            .iter()
            .flatten()
            .any(|name| is_same_window_title(window_title, name))
    }
}

/// Whether a window title belongs to the window AppleScript calls `name`.
///
/// AppleScript reports only the page title. The accessibility title adds more
/// after it, for example "Page - Google Chrome (Incognito)".
fn is_same_window_title(window_title: &str, name: &str) -> bool {
    window_title == name
        || (!name.is_empty()
            && window_title
                .strip_prefix(name)
                .is_some_and(|rest| rest.starts_with(" - ")))
}

impl IncognitoDetector for MacOSIncognitoDetector {
    fn is_incognito(&self, app_name: &str, _process_id: i32, window_title: &str) -> bool {
        // The title marker is checked first and is final: AppleScript finding
        // no match does not prove that a window is normal.
        is_title_private(window_title)
            || (Self::is_chromium_browser(app_name)
                && self.check_with_cache(app_name, window_title))
    }

    // Arc's is_url_incognito is no longer needed — AXIdentifier handles it.
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_chromium_browser() {
        assert!(MacOSIncognitoDetector::is_chromium_browser("Google Chrome"));
        assert!(MacOSIncognitoDetector::is_chromium_browser("google chrome"));
        assert!(MacOSIncognitoDetector::is_chromium_browser(
            "Microsoft Edge"
        ));
        assert!(MacOSIncognitoDetector::is_chromium_browser("Brave Browser"));
        assert!(MacOSIncognitoDetector::is_chromium_browser("Vivaldi"));
        // Arc is NOT in the list — handled via AXIdentifier
        assert!(!MacOSIncognitoDetector::is_chromium_browser("Arc"));
        assert!(!MacOSIncognitoDetector::is_chromium_browser("Firefox"));
        assert!(!MacOSIncognitoDetector::is_chromium_browser("Safari"));
        assert!(!MacOSIncognitoDetector::is_chromium_browser("TextEdit"));
    }

    #[test]
    fn test_applescript_app_name_mapping() {
        assert_eq!(applescript_app_name("Chrome"), "Google Chrome");
        assert_eq!(applescript_app_name("Edge"), "Microsoft Edge");
        assert_eq!(applescript_app_name("Brave"), "Brave Browser");
        assert_eq!(applescript_app_name("Google Chrome"), "Google Chrome");
    }

    #[test]
    fn test_fallback_to_title_for_firefox() {
        let detector = MacOSIncognitoDetector::new();
        assert!(detector.is_incognito("Firefox", 0, "Mozilla Firefox (Private Browsing)"));
        assert!(!detector.is_incognito("Firefox", 0, "Reddit - Mozilla Firefox"));
    }

    #[test]
    fn test_fallback_to_title_for_safari() {
        let detector = MacOSIncognitoDetector::new();
        assert!(!detector.is_incognito("Safari", 0, "Apple"));
    }

    #[test]
    fn test_batch_cache_with_window_titles() {
        let detector = detector_with_private_titles(&["Secret Page", "Dog"]);
        assert!(detector.is_incognito("Google Chrome", 0, "Dog"));
        assert!(detector.is_incognito("Google Chrome", 0, "Secret Page"));
        assert!(!detector.is_incognito("Google Chrome", 0, "GitHub"));
    }

    fn detector_with_private_titles(titles: &[&str]) -> MacOSIncognitoDetector {
        let detector = MacOSIncognitoDetector::new();
        detector.cache.lock().unwrap().insert(
            "google chrome".to_string(),
            BatchCache {
                incognito_window_titles: Some(titles.iter().map(|t| t.to_string()).collect()),
                timestamp: Instant::now(),
            },
        );
        detector
    }

    #[test]
    fn title_marker_wins_when_applescript_finds_no_match() {
        let detector = detector_with_private_titles(&[]);
        assert!(detector.is_incognito("Google Chrome", 0, "Bank - Google Chrome (Incognito)"));
        assert!(!detector.is_incognito("Google Chrome", 0, "Docs - Google Chrome"));
    }

    #[test]
    fn applescript_name_matches_the_longer_accessibility_title() {
        let detector = detector_with_private_titles(&["Bank", ""]);
        assert!(detector.is_incognito("Google Chrome", 0, "Bank - Google Chrome (X)"));
        assert!(!detector.is_incognito("Google Chrome", 0, "Bankruptcy - Google Chrome"));
    }

    #[test]
    fn a_failed_query_is_remembered_longer_than_an_answer() {
        let aged = |titles| BatchCache {
            incognito_window_titles: titles,
            timestamp: Instant::now() - Duration::from_secs(10),
        };
        assert!(!aged(Some(HashSet::new())).is_fresh());
        assert!(aged(None).is_fresh());
    }

    #[test]
    fn a_script_that_never_finishes_is_stopped() {
        let start = Instant::now();
        let error = run_applescript("delay 30").unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(start.elapsed() < Duration::from_secs(10));
    }
}
