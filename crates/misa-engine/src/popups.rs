//! The selected-text popup, the snippet picker and the action palette, each
//! opened by its own global shortcut from the menu-bar program. The keys
//! come from `[shortcuts]` in the settings.

#[cfg(target_os = "macos")]
pub use macos::{open_popup, start, sync};

/// The same key written the way the global shortcut library reads it. Only
/// the names that differ between the two are listed.
pub fn hotkey_text(key: misa_writing::keys::KeyCombo) -> String {
    key.to_string()
        .split('+')
        .map(|part| match part {
            "Grave" => "Backquote",
            "Return" => "Enter",
            "LeftBracket" => "BracketLeft",
            "RightBracket" => "BracketRight",
            "Delete" => "Backspace",
            other => other,
        })
        .collect::<Vec<_>>()
        .join("+")
}

#[cfg(target_os = "macos")]
mod macos {
    use super::hotkey_text;
    use crate::shortcuts::{Slot, Synced};
    use global_hotkey::hotkey::HotKey;
    use global_hotkey::HotKeyState;
    use misa_writing::keys::KeyCombo;
    use std::path::{Path, PathBuf};
    use std::str::FromStr;
    use tracing::warn;

    /// Registers what the three popup shortcuts do. Call once at startup.
    pub fn start(data_dir: PathBuf) {
        crate::snippets::install_paster(crate::clipboard::paste_into_front_app);
        crate::writing::actions::install_copier(crate::clipboard::put_text);
        crate::writing::actions::install_remover(crate::clipboard::delete_selection);
        for (slot, thread, mode, with_selection) in [
            (Slot::Selection, "misa-selection-shortcut", "selection", true),
            (Slot::Snippets, "misa-snippets-shortcut", "snippets", false),
            (Slot::Palette, "misa-palette-shortcut", "palette", true),
        ] {
            let data_dir = data_dir.clone();
            crate::shortcuts::on(slot, thread, move |state| {
                if state != HotKeyState::Pressed {
                    return;
                }
                if with_selection {
                    match crate::clipboard::copy_selection() {
                        Ok(Some(text)) => crate::selection::hold(text),
                        Ok(None) => {}
                        Err(e) => warn!("popup: could not copy the selected text: {e}"),
                    }
                }
                open_popup(&data_dir, mode);
            });
        }
    }

    pub fn open_popup(data_dir: &Path, mode: &str) {
        let opened = std::env::current_exe()
            .and_then(|program| program.canonicalize())
            .map_err(|e| format!("failed to find this program: {e}"))
            .and_then(|program| crate::tray_menu::timeline_app(&program))
            .and_then(|app| crate::window_launch::start_popup(&app, data_dir, mode));
        if let Err(e) = opened {
            warn!("popup: could not open the {mode} popup: {e}");
        }
    }

    pub(super) fn hotkey_for(key: KeyCombo) -> Result<HotKey, String> {
        HotKey::from_str(&hotkey_text(key)).map_err(|e| format!("{key} can't be a global shortcut: {e}"))
    }

    /// Makes the registered shortcuts match the settings. Must run on the
    /// main thread.
    pub fn sync(shortcuts: &misa_config::Shortcuts) {
        for (what, slot, on, key) in [
            ("selected-text popup", Slot::Selection, shortcuts.selection_popup, shortcuts.selection_popup_key),
            ("snippet picker", Slot::Snippets, shortcuts.snippet_picker, shortcuts.snippet_picker_key),
            ("action palette", Slot::Palette, shortcuts.palette, shortcuts.palette_key),
        ] {
            let hotkey = match on.then(|| hotkey_for(key)).transpose() {
                Ok(hotkey) => hotkey,
                Err(e) => {
                    crate::shortcuts::sync(slot, None);
                    warn!("{what}: {e}");
                    continue;
                }
            };
            match crate::shortcuts::sync(slot, hotkey) {
                Synced::Unchanged => {}
                Synced::Off => tracing::info!("{what}: shortcut off"),
                Synced::Registered => tracing::info!("{what}: shortcut {key}"),
                Synced::Taken(e) => warn!("{what}: {key} is taken by another app: {e}"),
                Synced::SetupFailed(e) => warn!("{what}: the shortcut could not be set up: {e}"),
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use misa_writing::keys::key_names;

        #[test]
        fn every_key_misa_names_can_be_a_global_shortcut() {
            for name in key_names() {
                let key = KeyCombo::parse(&format!("Control+Option+{name}")).unwrap();
                hotkey_for(key).unwrap_or_else(|e| panic!("{name}: {e}"));
            }
        }

        #[test]
        fn the_default_shortcuts_convert() {
            let d = misa_config::Shortcuts::default();
            for key in [d.selection_popup_key, d.snippet_picker_key, d.palette_key] {
                hotkey_for(key).unwrap();
            }
        }
    }
}
