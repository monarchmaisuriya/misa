//! The selected-text popup and the snippet picker, each opened by its own
//! global shortcut from the menu-bar program.

/// The selected-text popup's shortcut.
pub const SELECTION_SHORTCUT: &str = "Ctrl Option S";
/// The snippet picker's shortcut.
pub const SNIPPETS_SHORTCUT: &str = "Ctrl Option V";

#[cfg(target_os = "macos")]
pub use macos::{start, sync};

#[cfg(target_os = "macos")]
mod macos {
    use super::{SELECTION_SHORTCUT, SNIPPETS_SHORTCUT};
    use crate::shortcuts::{Slot, Synced};
    use global_hotkey::hotkey::{Code, HotKey, Modifiers};
    use global_hotkey::HotKeyState;
    use std::path::{Path, PathBuf};
    use tracing::warn;

    /// Installs the snippet paster and the two shortcut handlers. The
    /// shortcuts are registered later, by `sync`, from the settings.
    pub fn start(data_dir: PathBuf) {
        crate::snippets::install_paster(crate::clipboard::paste_into_front_app);
        let selection_dir = data_dir.clone();
        crate::shortcuts::on(Slot::Selection, "misa-selection-shortcut", move |state| {
            if state == HotKeyState::Pressed {
                // Copy before the popup takes focus, while the text is still selected.
                match crate::clipboard::copy_selection() {
                    Ok(Some(text)) => crate::selection::hold(text),
                    Ok(None) => {}
                    Err(e) => warn!("popup: could not copy the selected text: {e}"),
                }
                open_popup(&selection_dir, "selection");
            }
        });
        crate::shortcuts::on(Slot::Snippets, "misa-snippets-shortcut", move |state| {
            if state == HotKeyState::Pressed {
                open_popup(&data_dir, "snippets");
            }
        });
    }

    fn open_popup(data_dir: &Path, mode: &str) {
        let opened = std::env::current_exe()
            .and_then(|program| program.canonicalize())
            .map_err(|e| format!("failed to find this program: {e}"))
            .and_then(|program| crate::tray_menu::timeline_app(&program))
            .and_then(|app| crate::window_launch::start_popup(&app, data_dir, mode));
        if let Err(e) = opened {
            warn!("popup: could not open the {mode} popup: {e}");
        }
    }

    /// Registers or removes the two shortcuts to match the settings. Runs on
    /// the main thread, like the dictation shortcut.
    pub fn sync(shortcuts: &misa_config::Shortcuts) {
        let mods = Some(Modifiers::CONTROL | Modifiers::ALT);
        report("selected-text popup", SELECTION_SHORTCUT, crate::shortcuts::sync(
            Slot::Selection,
            shortcuts.selection_popup.then(|| HotKey::new(mods, Code::KeyS)),
        ));
        report("snippet picker", SNIPPETS_SHORTCUT, crate::shortcuts::sync(
            Slot::Snippets,
            shortcuts.snippet_picker.then(|| HotKey::new(mods, Code::KeyV)),
        ));
    }

    fn report(what: &str, name: &str, synced: Synced) {
        match synced {
            Synced::Unchanged => {}
            Synced::Off => tracing::info!("{what}: shortcut off"),
            Synced::Registered => tracing::info!("{what}: shortcut {name}"),
            Synced::Taken(e) => warn!("{what}: {name} is taken by another app: {e}"),
            Synced::SetupFailed(e) => warn!("{what}: the shortcut could not be set up: {e}"),
        }
    }
}
