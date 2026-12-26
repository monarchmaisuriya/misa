//! The clipboard moves Misa makes in the app in front: pasting text there
//! (dictation, snippets) and copying its selected text (the selected-text
//! popup). Each puts the user's clipboard back afterwards unless something
//! else wrote to it meanwhile.

#[cfg(target_os = "macos")]
pub use macos::{copy_selection, delete_selection, paste_if_focused, paste_into_front_app, put_text, read_text};

#[cfg(target_os = "macos")]
mod macos {
    use std::thread;
    use std::time::{Duration, Instant};

    use anyhow::{anyhow, bail, Result};
    use cidre::cg;
    use objc2::rc::Retained;
    use objc2::runtime::ProtocolObject;
    use objc2_app_kit::{NSPasteboard, NSPasteboardItem, NSPasteboardTypeString, NSPasteboardWriting};
    use objc2_foundation::{NSArray, NSData, NSString};
    use tracing::warn;

    use crate::voice::should_restore_clipboard;

    /// The macOS key codes for V (Cmd-V pastes) and C (Cmd-C copies).
    const KEY_V: cg::KeyCode = 9;
    const KEY_C: cg::KeyCode = 8;
    const KEY_DELETE: u16 = 0x33;
    /// How long the pasted text stays on the clipboard before the old items return.
    const RESTORE_AFTER: Duration = Duration::from_millis(500);
    /// How long the app in front gets to answer Cmd-C.
    const COPY_WAIT: Duration = Duration::from_millis(300);

    /// Presses Cmd-C in the app in front and returns the text it copied;
    /// `None` when nothing was selected (the clipboard did not change in time).
    /// The user's clipboard is put back right after.
    pub fn copy_selection() -> Result<Option<String>> {
        let board = NSPasteboard::generalPasteboard();
        if !cg::event::access::post_preflight() {
            bail!("Misa may not press keys (Accessibility is off)");
        }
        let saved = saved_items(&board);
        let before = board.changeCount();
        press_with_cmd(KEY_C)?;
        let deadline = Instant::now() + COPY_WAIT;
        while board.changeCount() == before && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        if board.changeCount() == before {
            return Ok(None);
        }
        let string_type = unsafe { NSPasteboardTypeString };
        let text = board.stringForType(string_type).map(|text| text.to_string());
        if saved.is_empty() {
            board.clearContents();
        } else {
            restore_items(&board, saved);
        }
        Ok(text.filter(|text| !text.trim().is_empty()))
    }

    /// Puts the text on the clipboard, presses Cmd-V in the app in front, then
    /// puts the old clipboard back unless something else wrote to it meanwhile.
    pub fn paste_into_front_app(text: &str) -> Result<()> {
        paste_if_focused(text, || true)
    }

    pub fn paste_if_focused(text: &str, same_target: impl Fn() -> bool) -> Result<()> {
        let board = NSPasteboard::generalPasteboard();
        let saved = saved_items(&board);
        board.clearContents();
        let string_type = unsafe { NSPasteboardTypeString };
        if !board.setString_forType(&NSString::from_str(text), string_type) {
            bail!("could not put the text on the clipboard");
        }
        let ours = board.changeCount();
        if !cg::event::access::post_preflight() {
            bail!("Misa may not press keys (Accessibility is off); the text is on the clipboard");
        }
        let sent = if !same_target() {
            Err(anyhow!("The field or cursor changed. Dictate again in the intended field."))
        } else if board.changeCount() != ours {
            Err(anyhow!("The clipboard changed before Misa could paste. Try again."))
        } else {
            press_cmd_v()
        };
        if sent.is_ok() { thread::sleep(RESTORE_AFTER); }
        if should_restore_clipboard(ours, board.changeCount()) {
            if saved.is_empty() { board.clearContents(); } else { restore_items(&board, saved); }
        }
        sent
    }

    /// Leaves the text on the clipboard (the Copy and Cut actions).
    pub fn put_text(text: &str) -> Result<()> {
        let board = NSPasteboard::generalPasteboard();
        board.clearContents();
        let string_type = unsafe { NSPasteboardTypeString };
        if !board.setString_forType(&NSString::from_str(text), string_type) {
            bail!("could not put the text on the clipboard");
        }
        Ok(())
    }

    /// The text on the clipboard now, if it holds text. Nothing when the app
    /// that copied it marked it as a secret or as short-lived, the way
    /// password managers do.
    pub fn read_text() -> Option<String> {
        let board = NSPasteboard::generalPasteboard();
        if board.types().is_some_and(|kinds| kinds.iter().any(|kind| super::is_private_kind(&kind.to_string()))) {
            return None;
        }
        let string_type = unsafe { NSPasteboardTypeString };
        board.stringForType(string_type).map(|text| text.to_string())
    }

    /// Presses Delete in the app in front, which removes its selected text.
    pub fn delete_selection() -> Result<()> {
        if !cg::event::access::post_preflight() {
            bail!("Misa may not press keys (Accessibility is off)");
        }
        misa_a11y::typing::press_key(KEY_DELETE, misa_a11y::typing::Held::default()).map_err(|e| anyhow!(e))
    }

    type SavedItem = Vec<(Retained<NSString>, Retained<NSData>)>;

    fn saved_items(board: &NSPasteboard) -> Vec<SavedItem> {
        let Some(items) = board.pasteboardItems() else { return Vec::new() };
        items
            .iter()
            .map(|item| {
                item.types()
                    .iter()
                    .filter_map(|kind| item.dataForType(&kind).map(|data| (kind.clone(), data)))
                    .collect()
            })
            .collect()
    }

    fn restore_items(board: &NSPasteboard, saved: Vec<SavedItem>) {
        let items: Vec<Retained<ProtocolObject<dyn NSPasteboardWriting>>> = saved
            .into_iter()
            .map(|entries| {
                let item = NSPasteboardItem::new();
                for (kind, data) in entries {
                    item.setData_forType(&data, &kind);
                }
                ProtocolObject::from_retained(item)
            })
            .collect();
        board.clearContents();
        if !board.writeObjects(&NSArray::from_retained_slice(&items)) {
            warn!("clipboard: the old clipboard could not be put back");
        }
    }

    fn press_cmd_v() -> Result<()> {
        press_with_cmd(KEY_V)
    }

    /// Misa's own keys go out through the one place that marks them, so the
    /// recorder and the writing helper do not read them as the person's.
    fn press_with_cmd(key: u16) -> Result<()> {
        let held = misa_a11y::typing::Held { command: true, ..Default::default() };
        misa_a11y::typing::press_key(key, held).map_err(|e| anyhow!(e))
    }
}

/// True for a pasteboard type that marks what was copied as a secret or as
/// short-lived, by the shared convention at nspasteboard.org, or as copied
/// from a password manager that uses its own marker.
fn is_private_kind(kind: &str) -> bool {
    matches!(kind, "org.nspasteboard.ConcealedType" | "org.nspasteboard.TransientType" | "com.agilebits.onepassword")
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_copy_marked_secret_or_short_lived_is_never_read() {
        for kind in ["org.nspasteboard.ConcealedType", "org.nspasteboard.TransientType", "com.agilebits.onepassword"] {
            assert!(super::is_private_kind(kind), "{kind}");
        }
        assert!(!super::is_private_kind("public.utf8-plain-text"));
    }
}
