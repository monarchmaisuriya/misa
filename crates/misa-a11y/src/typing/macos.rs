use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};
use std::sync::Arc;
use std::time::Duration;

use cidre::{arc, ax, cf, cg, ns};

use super::{
    is_own_event, split_at_utf16, FocusedField, Held, ScreenRect, TapEvent, Verdict,
    OWN_EVENT_MARK,
};
use crate::incognito::window::is_element_private;
use crate::tree::macos_lines::AXUIElementCopyParameterizedAttributeValue;

/// `kCGEventSourceUserData`.
const USER_DATA: cg::EventField = cg::EventField(42);
const KEY_BACKSPACE: u16 = 51;
/// A field with more text than this is not read: splitting it on every key
/// would cost more than the help is worth.
const MOST_UTF16_UNITS: usize = 200_000;
/// How long one question to another app may take.
const ANSWER_WITHIN_SECS: f32 = 0.25;
/// macOS accepts at most 20 UTF-16 units on one key event.
const UNITS_PER_EVENT: usize = 20;
const BETWEEN_EVENTS: Duration = Duration::from_millis(2);
const HELD_MASK: u64 =
    cg::EventFlags::SHIFT.0 | cg::EventFlags::CTRL.0 | cg::EventFlags::ALT.0 | cg::EventFlags::CMD.0;

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C-unwind" {
    fn CGEventPost(tap: u32, event: &cg::Event);
    fn CGEventKeyboardSetUnicodeString(event: &mut cg::Event, length: usize, text: *const u16);
}

fn text_of(value: &cf::Type) -> Option<String> {
    if value.get_type_id() != cf::String::type_id() {
        return None;
    }
    let text: &cf::String = unsafe { std::mem::transmute(value) };
    Some(text.to_string())
}

fn text_attr(element: &ax::UiElement, attr: &ax::Attr) -> Option<String> {
    element.attr_value(attr).ok().and_then(|v| text_of(&v))
}

fn ax_value(value: &cf::Type) -> Option<&ax::Value> {
    if value.get_type_id() != ax::Value::type_id() {
        return None;
    }
    Some(unsafe { std::mem::transmute::<&cf::Type, &ax::Value>(value) })
}

fn screen_rect(rect: cg::Rect) -> ScreenRect {
    ScreenRect {
        x: rect.origin.x,
        y: rect.origin.y,
        width: rect.size.width,
        height: rect.size.height,
    }
}

fn bounds_for_range(element: &ax::UiElement, location: isize, length: isize) -> Option<ScreenRect> {
    let range = ax::Value::with_cf_range(&cf::Range {
        loc: location,
        len: length,
    });
    let parameter: &cf::Type = unsafe { std::mem::transmute(&*range) };
    let mut out: Option<arc::R<cf::Type>> = None;
    let status = unsafe {
        AXUIElementCopyParameterizedAttributeValue(
            element,
            ax::param_attr::bounds_for_range(),
            parameter,
            &mut out,
        )
    };
    if !status.is_ok() {
        return None;
    }
    let out = out?;
    let rect = screen_rect(ax_value(&out)?.cg_rect()?);
    // Some apps answer with an empty rectangle at the screen corner when
    // they cannot place the range.
    let placed = rect.height > 0.0 && (rect.x != 0.0 || rect.y != 0.0);
    placed.then_some(rect)
}

fn frame_of(element: &ax::UiElement) -> Option<ScreenRect> {
    let pos = element.attr_value(ax::attr::pos()).ok()?;
    let size = element.attr_value(ax::attr::size()).ok()?;
    let (pos, size) = (ax_value(&pos)?.cg_point()?, ax_value(&size)?.cg_size()?);
    Some(ScreenRect {
        x: pos.x,
        y: pos.y,
        width: size.width,
        height: size.height,
    })
}

fn caret_of(element: &ax::UiElement, location: usize) -> Option<ScreenRect> {
    let location = location as isize;
    if let Some(rect) = bounds_for_range(element, location, 0) {
        return Some(ScreenRect { width: 0.0, ..rect });
    }
    // The end of the character before the cursor is the cursor's place.
    if location > 0 {
        if let Some(rect) = bounds_for_range(element, location - 1, 1) {
            return Some(ScreenRect {
                x: rect.x + rect.width,
                width: 0.0,
                ..rect
            });
        }
    }
    frame_of(element)
}

fn last_chars(text: &str, most: usize) -> &str {
    match text.char_indices().rev().nth(most.saturating_sub(1)) {
        Some((at, _)) if most > 0 => &text[at..],
        _ if most == 0 => "",
        _ => text,
    }
}

fn first_chars(text: &str, most: usize) -> &str {
    match text.char_indices().nth(most) {
        Some((at, _)) => &text[..at],
        None => text,
    }
}

/// Reads the element with keyboard focus. `None` when nothing has focus or
/// the app does not answer. A password field is reported with no text.
/// `most_chars` caps the text kept on each side of the cursor.
/// Bundle identifier of the app in front, or empty when it has none.
pub fn front_app_id() -> String {
    cidre::objc::ar_pool(|| {
        ns::Workspace::shared()
            .running_apps()
            .iter()
            .find(|app| app.is_active())
            .and_then(|app| app.bundle_id())
            .map(|id| id.to_string())
            .unwrap_or_default()
    })
}

/// `may_read` is asked with the app's bundle identifier and whether the
/// window is private, before any text is read. When it says no, the field
/// comes back with no text, no selection and no cursor place.
pub fn read_focused_field(
    most_chars: usize,
    may_read: &dyn Fn(&str, bool) -> bool,
) -> Option<FocusedField> {
    let system = ax::UiElement::sys_wide();
    let focused = system.attr_value(ax::attr::focused_ui_element()).ok()?;
    if focused.get_type_id() != ax::UiElement::type_id() {
        return None;
    }
    let element: &ax::UiElement = unsafe { std::mem::transmute(&*focused) };
    let _ = element.set_messaging_timeout_secs(ANSWER_WITHIN_SECS);

    let pid = element.pid().ok()?;
    let app = ns::RunningApp::with_pid(pid);
    let app_id = app
        .as_ref()
        .and_then(|a| a.bundle_id())
        .map(|s| s.to_string())
        .unwrap_or_default();
    let app_name = app
        .as_ref()
        .and_then(|a| a.localized_name())
        .map(|s| s.to_string())
        .unwrap_or_default();
    let role = text_attr(element, ax::attr::role()).unwrap_or_default();
    let subrole = text_attr(element, ax::attr::subrole()).unwrap_or_default();
    let secure = subrole == "AXSecureTextField";

    let mut field = FocusedField {
        pid,
        app_id,
        app_name,
        role,
        secure,
        private_window: is_element_private(element),
        readable: false,
        before: String::new(),
        after: String::new(),
        selected: String::new(),
        caret: None,
    };
    if secure || !may_read(&field.app_id, field.private_window) {
        return Some(field);
    }
    field.caret = frame_of(element);

    let range = element
        .attr_value(ax::attr::selected_text_range())
        .ok()
        .and_then(|v| ax_value(&v)?.cf_range());
    let value = text_attr(element, ax::attr::value());
    let (Some(range), Some(value)) = (range, value) else {
        // Some apps give only the selection; actions on selected text still
        // work with that.
        field.selected = text_attr(element, ax::attr::selected_text()).unwrap_or_default();
        return Some(field);
    };
    if range.loc < 0 || range.len < 0 || value.len() > MOST_UTF16_UNITS {
        return Some(field);
    }
    let (location, length) = (range.loc as usize, range.len as usize);
    let Some((before, selected, after)) = split_at_utf16(&value, location, length) else {
        return Some(field);
    };
    field.readable = true;
    field.before = last_chars(before, most_chars).to_string();
    field.selected = selected.to_string();
    field.after = first_chars(after, most_chars).to_string();
    if let Some(caret) = caret_of(element, location + length) {
        field.caret = Some(caret);
    }
    Some(field)
}

fn flags_of(held: Held) -> cg::EventFlags {
    let mut bits = 0;
    for (on, flag) in [
        (held.shift, cg::EventFlags::SHIFT),
        (held.control, cg::EventFlags::CTRL),
        (held.option, cg::EventFlags::ALT),
        (held.command, cg::EventFlags::CMD),
    ] {
        if on {
            bits |= flag.0;
        }
    }
    cg::EventFlags(bits)
}

fn held_of(flags: cg::EventFlags) -> Held {
    Held {
        control: flags.contains(cg::EventFlags::CTRL),
        option: flags.contains(cg::EventFlags::ALT),
        shift: flags.contains(cg::EventFlags::SHIFT),
        command: flags.contains(cg::EventFlags::CMD),
    }
}

fn post_marked(code: u16, down: bool, held: Held, text: Option<&[u16]>) -> Result<(), String> {
    let mut event =
        cg::Event::keyboard(None, code, down).ok_or("macOS did not make the key event")?;
    event.set_flags(flags_of(held));
    if let Some(units) = text {
        unsafe { CGEventKeyboardSetUnicodeString(&mut event, units.len(), units.as_ptr()) };
    }
    event.set_field_i64(USER_DATA, OWN_EVENT_MARK);
    unsafe { CGEventPost(cg::EventTapLocation::Hid as u32, &event) };
    Ok(())
}

/// Presses one key with the given modifiers held, as Misa's own key.
pub fn press_key(code: u16, held: Held) -> Result<(), String> {
    post_marked(code, true, held, None)?;
    post_marked(code, false, held, None)
}

/// Presses backspace `times` times in the front app.
pub fn press_backspace(times: usize) -> Result<(), String> {
    for _ in 0..times {
        press_key(KEY_BACKSPACE, Held::default())?;
        std::thread::sleep(BETWEEN_EVENTS);
    }
    Ok(())
}

/// Types `text` into the front app as Misa's own keys. Text with a line
/// break is refused: a typed Return sends the message in a chat app, so
/// such text is pasted by the caller instead.
pub fn type_text(text: &str) -> Result<(), String> {
    if text.contains(['\n', '\r']) {
        return Err("text with a line break is pasted, not typed".into());
    }
    let units: Vec<u16> = text.encode_utf16().collect();
    let mut at = 0;
    while at < units.len() {
        let mut end = (at + UNITS_PER_EVENT).min(units.len());
        // Never cut a character that takes two units in half.
        if end < units.len() && (0xD800..0xDC00).contains(&units[end - 1]) {
            end -= 1;
        }
        let chunk = &units[at..end];
        post_marked(0, true, Held::default(), Some(chunk))?;
        post_marked(0, false, Held::default(), Some(chunk))?;
        std::thread::sleep(BETWEEN_EVENTS);
        at = end;
    }
    Ok(())
}

struct TapState<'a> {
    stop: &'a AtomicBool,
    tap: AtomicPtr<cg::EventTap>,
    handler: &'a mut dyn FnMut(TapEvent) -> Verdict,
}

extern "C" fn key_tap_callback<'e>(
    _proxy: *mut cg::EventTapProxy,
    event_type: cg::EventType,
    event: &'e mut cg::Event,
    state: *mut TapState<'_>,
) -> Option<&'e cg::Event> {
    let state = unsafe { &mut *state };
    if state.stop.load(Ordering::Acquire) {
        return Some(event);
    }
    // macOS switches a slow tap off and then holds every key back until it
    // is switched on again.
    if event_type == cg::EventType::TAP_DISABLED_BY_TIMEOUT {
        let tap = state.tap.load(Ordering::Acquire);
        if !tap.is_null() {
            unsafe { (*tap).set_enabled(true) };
        }
        return Some(event);
    }
    if is_own_event(event.field_i64(USER_DATA)) {
        return Some(event);
    }
    let flags = event.flags();
    let held = held_of(flags);
    let code = event.field_i64(cg::EventField::KEYBOARD_EVENT_KEYCODE) as u16;
    let seen = if event_type == cg::EventType::KEY_DOWN {
        let repeat = event.field_i64(cg::EventField::KEYBOARD_EVENT_AUTOREPEAT) != 0;
        TapEvent::KeyDown { code, held, repeat }
    } else if event_type == cg::EventType::FLAGS_CHANGED {
        TapEvent::Modifier { code, held }
    } else if event_type == cg::EventType::LEFT_MOUSE_DOWN {
        TapEvent::MouseDown
    } else if event_type == cg::EventType::LEFT_MOUSE_UP {
        TapEvent::MouseUp
    } else {
        return Some(event);
    };
    let verdict = (state.handler)(seen);
    if !matches!(seen, TapEvent::KeyDown { .. }) {
        return Some(event);
    }
    match verdict {
        Verdict::Pass => Some(event),
        Verdict::Swallow => None,
        Verdict::PassWithoutModifiers => {
            event.set_flags(cg::EventFlags(flags.0 & !HELD_MASK));
            Some(event)
        }
    }
}

/// Watches keys before the front app gets them, on the calling thread,
/// until `stop` is set. `handler` runs for every key and must answer at
/// once: macOS holds the key back while it runs, so it reads no other app
/// and waits on nothing. Keys Misa typed itself are never shown to it.
///
/// Fails when macOS refuses the tap, which is what a missing Accessibility
/// grant looks like.
pub fn run_key_tap(
    stop: Arc<AtomicBool>,
    mut handler: impl FnMut(TapEvent) -> Verdict,
) -> Result<(), String> {
    let mut state = TapState {
        stop: &stop,
        tap: AtomicPtr::new(std::ptr::null_mut()),
        handler: &mut handler,
    };
    let mask = cg::EventType::KEY_DOWN.mask()
        | cg::EventType::FLAGS_CHANGED.mask()
        | cg::EventType::LEFT_MOUSE_DOWN.mask()
        | cg::EventType::LEFT_MOUSE_UP.mask();
    let mut tap = cg::EventTap::new(
        cg::EventTapLocation::Session,
        cg::EventTapPlacement::HeadInsert,
        cg::EventTapOpts::DEFAULT,
        mask,
        key_tap_callback,
        &mut state as *mut TapState<'_>,
    )
    .ok_or("macOS refused the key tap; Misa needs the Accessibility permission")?;
    let source = cf::MachPort::run_loop_src(&tap, 0)
        .ok_or("macOS did not make the key tap's run loop source")?;
    let run_loop = cf::RunLoop::current();
    run_loop.add_src(&source, cf::RunLoopMode::default());
    state
        .tap
        .store(&mut *tap as *mut cg::EventTap, Ordering::Release);

    while !stop.load(Ordering::Acquire) {
        cf::RunLoop::run_in_mode(cf::RunLoopMode::default(), 0.01, true);
    }

    // Stop delivery first, then let a callback that already started finish
    // while the source is gone.
    state.tap.store(std::ptr::null_mut(), Ordering::Release);
    tap.set_enabled(false);
    run_loop.remove_src(&source, cf::RunLoopMode::default());
    source.invalidate();
    tap.invalidate();
    cf::RunLoop::run_in_mode(cf::RunLoopMode::default(), 0.0, true);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_near_the_cursor_is_capped_by_characters() {
        assert_eq!(last_chars("héllo", 3), "llo");
        assert_eq!(last_chars("héllo", 4), "éllo");
        assert_eq!(last_chars("héllo", 9), "héllo");
        assert_eq!(last_chars("héllo", 0), "");
        assert_eq!(first_chars("héllo", 2), "hé");
        assert_eq!(first_chars("héllo", 9), "héllo");
        assert_eq!(first_chars("héllo", 0), "");
    }

    #[test]
    fn held_keys_survive_the_trip_through_event_flags() {
        let held = Held {
            control: true,
            option: false,
            shift: true,
            command: false,
        };
        assert_eq!(held_of(flags_of(held)), held);
        assert_eq!(held_of(flags_of(Held::default())), Held::default());
    }

    #[test]
    fn typing_refuses_a_line_break() {
        assert!(type_text("one\ntwo").is_err());
        assert!(type_text("one\rtwo").is_err());
    }
}
