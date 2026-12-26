//! The selected-text popup, the snippet picker and the action palette, each
//! opened by its own global shortcut from the menu-bar program. The keys
//! come from `[shortcuts]` in the settings.

#[cfg(target_os = "macos")]
pub use macos::{open_popup, start, sync};

#[cfg(target_os = "macos")]
mod macos {
    use crate::shortcuts::Slot;
    use global_hotkey::HotKeyState;
    use std::path::{Path, PathBuf};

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
                        Err(e) => crate::writing::overlay::failure(format!("Could not copy selected text: {e}")),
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
            crate::writing::overlay::failure(format!("Could not open {mode}: {e}"));
        }
    }

    /// Makes the registered shortcuts match the settings. Must run on the
    /// main thread.
    pub fn sync(shortcuts: &misa_config::Shortcuts) {
        for (slot, on, key) in [
            (Slot::Selection, shortcuts.selection_popup, shortcuts.selection_popup_key),
            (Slot::Snippets, shortcuts.snippet_picker, shortcuts.snippet_picker_key),
            (Slot::Palette, shortcuts.palette, shortcuts.palette_key),
        ] {
            crate::shortcuts::sync(slot, on.then_some(key));
        }
    }
}
