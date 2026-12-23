//! App and window names to skip that can change while capture runs.

use arc_swap::ArcSwap;
use misa_core::window_pattern::{self, WindowPattern};
use std::sync::Arc;

/// A list of window patterns shared by every clone. Setting it on one clone
/// changes what all clones match, so the capture threads follow a changed
/// excluded-apps list without a restart.
#[derive(Clone)]
pub struct LiveIgnoreList(Arc<ArcSwap<Vec<WindowPattern>>>);

impl Default for LiveIgnoreList {
    fn default() -> Self {
        Self(Arc::new(ArcSwap::from_pointee(Vec::new())))
    }
}

impl std::fmt::Debug for LiveIgnoreList {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "LiveIgnoreList({} patterns)", self.0.load().len())
    }
}

impl LiveIgnoreList {
    /// Replaces the list. Each entry uses the `window_pattern` syntax.
    pub fn set(&self, raw: &[String]) {
        self.0.store(Arc::new(WindowPattern::parse_list(raw)));
    }

    /// Whether a lowercased app name and window title match the list.
    pub fn matches(&self, app_lc: &str, title_lc: &str) -> bool {
        window_pattern::matches_any(&self.0.load(), app_lc, title_lc)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_on_one_clone_reaches_the_others() {
        let list = LiveIgnoreList::default();
        let reader = list.clone();
        assert!(!reader.matches("signal", ""));
        list.set(&["Signal".to_string()]);
        assert!(reader.matches("signal", ""));
        list.set(&[]);
        assert!(!reader.matches("signal", ""));
    }
}
