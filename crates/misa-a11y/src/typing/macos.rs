use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use cidre::{arc, ax, cf, cg, ns};

use super::{
    caret_from_bounds, caret_from_pieces, cursor_in_value, estimated_caret, is_one_line, is_own_event, purpose,
    plausible_bounds, split_at_utf16, text_tree_ask, web_engine_at, CaretLookups, FieldLabels, FocusedField, Purpose,
    Held, PieceTree, ScreenRect, TapEvent, TextStyle, TextTreeAsk, TextTreeRetry, TreePieces, Unread, Verdict,
    OWN_EVENT_MARK,
};
use crate::incognito::window::{is_browser, is_element_private};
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

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXTextMarkerRangeGetTypeID() -> usize;
    fn AXTextMarkerRangeCopyEndMarker(range: &cf::Type) -> Option<arc::R<cf::Type>>;
}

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
    Some(screen_rect(ax_value(&out)?.cg_rect()?))
}

fn string_for_range(element: &ax::UiElement, location: usize, length: usize) -> Option<String> {
    let range = ax::Value::with_cf_range(&cf::Range {
        loc: location as isize,
        len: length as isize,
    });
    let parameter: &cf::Type = unsafe { std::mem::transmute(&*range) };
    text_of(&*param_value(element, ax::param_attr::string_for_range(), parameter)?)
}

/// Splits `value` at the selection for an app that counts the selection
/// differently from its value: a web app's editable box leaves out the line
/// breaks between paragraphs. The app is asked for the text before each end
/// of the selection, and that text is found in the value.
fn counted_split<'a>(
    element: &ax::UiElement,
    value: &'a str,
    location: usize,
    length: usize,
) -> Option<(&'a str, &'a str, &'a str)> {
    if !value.contains(['\n', '\u{FFFC}']) {
        return None;
    }
    let start = cursor_in_value(value, &string_for_range(element, 0, location)?)?;
    let end = match length {
        0 => start,
        _ => cursor_in_value(value, &string_for_range(element, 0, location + length)?)?,
    };
    (start <= end).then(|| (&value[..start], &value[start..end], &value[end..]))
}

/// All queries under a field share one timeout, even in a deep editor.
struct ElementTree {
    deadline: Instant,
}

impl ElementTree {
    fn prepare(&self, node: &ax::UiElement) -> Result<(), Unread> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(Unread);
        }
        node.set_messaging_timeout_secs(left.as_secs_f32()).map_err(|_| Unread)
    }
}

impl PieceTree for ElementTree {
    type Node = arc::R<ax::UiElement>;

    fn children(&mut self, node: &Self::Node) -> Result<Vec<Self::Node>, Unread> {
        self.prepare(node)?;
        match node.children() {
            Ok(children) => Ok((0..children.len()).map(|i| children[i].retained()).collect()),
            Err(ax::err::NO_VALUE | ax::err::ATTR_UNSUPPORTED) => Ok(Vec::new()),
            Err(_) => Err(Unread),
        }
    }

    fn role(&mut self, node: &Self::Node) -> Result<String, Unread> {
        self.prepare(node)?;
        text_attr(node, ax::attr::role()).ok_or(Unread)
    }

    fn text(&mut self, node: &Self::Node) -> Result<String, Unread> {
        self.prepare(node)?;
        text_attr(node, ax::attr::value()).ok_or(Unread)
    }

    fn frame(&mut self, node: &Self::Node) -> Result<ScreenRect, Unread> {
        self.prepare(node)?;
        let pos = node.attr_value(ax::attr::pos()).map_err(|_| Unread)?;
        self.prepare(node)?;
        let size = node.attr_value(ax::attr::size()).map_err(|_| Unread)?;
        frame_from_values(&pos, &size).ok_or(Unread)
    }

    fn range_bounds(&mut self, node: &Self::Node, location: usize, length: usize) -> Option<ScreenRect> {
        self.prepare(node).ok()?;
        bounds_for_range(node, location as isize, length as isize)
    }

    fn in_time(&mut self) -> bool {
        Instant::now() < self.deadline
    }
}

fn param_value(
    element: &ax::UiElement,
    name: &cf::String,
    parameter: &cf::Type,
) -> Option<arc::R<cf::Type>> {
    let mut out: Option<arc::R<cf::Type>> = None;
    let status =
        unsafe { AXUIElementCopyParameterizedAttributeValue(element, name, parameter, &mut out) };
    if !status.is_ok() {
        return None;
    }
    out
}

/// The selection as a pair of text markers: values only the app can read,
/// which web apps use in place of character counts.
fn selected_marker_range(element: &ax::UiElement) -> Option<arc::R<cf::Type>> {
    let name = ax::Attr::with_string(cf::str!(c"AXSelectedTextMarkerRange"));
    element.attr_value(name).ok()
}

fn marker_range_bounds(element: &ax::UiElement, range: &cf::Type) -> Option<ScreenRect> {
    let out = param_value(element, cf::str!(c"AXBoundsForTextMarkerRange"), range)?;
    Some(screen_rect(ax_value(&out)?.cg_rect()?))
}

fn bounds_between_markers(
    element: &ax::UiElement,
    from: &cf::Type,
    to: &cf::Type,
) -> Option<ScreenRect> {
    let pair = cf::Array::from_type_refs(&[from, to])?;
    let range = param_value(
        element,
        cf::str!(c"AXTextMarkerRangeForUnorderedTextMarkers"),
        &pair,
    )?;
    marker_range_bounds(element, &range)
}

fn selection_bounds_by_marker(element: &ax::UiElement) -> Option<ScreenRect> {
    marker_range_bounds(element, &*selected_marker_range(element)?)
        .filter(|rect| plausible_bounds(*rect, false))
}

/// Answers the cursor questions from one element.
struct ElementLookups<'a> {
    frame: Option<ScreenRect>,
    element: &'a ax::UiElement,
    /// The text marker at the end of the selection, once it was asked for.
    end_marker: Option<Option<arc::R<cf::Type>>>,
}

impl<'a> ElementLookups<'a> {
    fn end_marker(&mut self) -> Option<(&'a ax::UiElement, &cf::Type)> {
        let element = self.element;
        let marker = self.end_marker.get_or_insert_with(|| {
            let range = selected_marker_range(element)?;
            // The range itself carries the endpoint even when the app
            // does not implement AXEndTextMarkerForTextMarkerRange.
            if range.get_type_id() == unsafe { AXTextMarkerRangeGetTypeID() } {
                return unsafe { AXTextMarkerRangeCopyEndMarker(&range) };
            }
            param_value(element, cf::str!(c"AXEndTextMarkerForTextMarkerRange"), &range)
        });
        Some((element, marker.as_deref()?))
    }
}

impl CaretLookups for ElementLookups<'_> {
    fn field_frame(&mut self) -> Option<ScreenRect> {
        self.frame
    }

    fn range_bounds(&mut self, location: usize, length: usize) -> Option<ScreenRect> {
        bounds_for_range(self.element, location as isize, length as isize)
    }

    fn line_bounds(&mut self) -> Option<ScreenRect> {
        let (element, end) = self.end_marker()?;
        let line = param_value(
            element,
            cf::str!(c"AXLineTextMarkerRangeForTextMarker"),
            end,
        )?;
        marker_range_bounds(element, &line)
    }

    fn marker_bounds(&mut self) -> Option<ScreenRect> {
        let (element, end) = self.end_marker()?;
        bounds_between_markers(element, end, end)
    }

    fn previous_marker_bounds(&mut self) -> Option<ScreenRect> {
        let (element, end) = self.end_marker()?;
        let previous = param_value(
            element,
            cf::str!(c"AXPreviousTextMarkerForTextMarker"),
            end,
        )?;
        bounds_between_markers(element, &previous, end)
    }
}

fn frame_of(element: &ax::UiElement) -> Option<ScreenRect> {
    let pos = element.attr_value(ax::attr::pos()).ok()?;
    let size = element.attr_value(ax::attr::size()).ok()?;
    frame_from_values(&pos, &size)
}

fn frame_from_values(pos: &cf::Type, size: &cf::Type) -> Option<ScreenRect> {
    let (pos, size) = (ax_value(pos)?.cg_point()?, ax_value(size)?.cg_size()?);
    Some(ScreenRect {
        x: pos.x,
        y: pos.y,
        width: size.width,
        height: size.height,
    })
}

/// Apps already asked for their text tree. Asking again makes a web app
/// rebuild the tree, which can type a half-composed word into the field
/// twice, so a request that went through is never repeated. A process is its
/// id and its start time, because macOS gives a finished process's id to a
/// later one.
static ASKED_FOR_TEXT_TREE: Mutex<Option<HashMap<i32, TextTreeRequest>>> = Mutex::new(None);

struct TextTreeRequest {
    start: ProcessStart,
    retry: TextTreeRetry,
    /// The switches the app has not taken yet; `None` until the first try
    /// worked out which ones it needs.
    unset: Option<TextTreeAsk>,
}

impl TextTreeRequest {
    fn new(start: ProcessStart) -> Self {
        Self {
            start,
            retry: TextTreeRetry::default(),
            unset: None,
        }
    }
}

/// Milliseconds on a clock that never goes back.
fn steady_ms() -> u64 {
    static FIRST_CALL: OnceLock<Instant> = OnceLock::new();
    FIRST_CALL.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// Seconds and microseconds since 1970 at which a process started.
type ProcessStart = (u64, u64);

fn process_start(pid: i32) -> Option<ProcessStart> {
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::zeroed();
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: the buffer is one `proc_bsdinfo`, and its size is passed.
    let filled = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, info.as_mut_ptr().cast(), size) };
    (filled == size).then(|| {
        // SAFETY: the call filled the whole struct.
        let info = unsafe { info.assume_init() };
        (info.pbi_start_tvsec, info.pbi_start_tvusec)
    })
}

/// True when the process may be asked at `now_ms`: the first time it is
/// seen, and again after a wait for as long as `TextTreeRetry` allows.
fn start_ask(
    asked: &mut HashMap<i32, TextTreeRequest>,
    pid: i32,
    start: ProcessStart,
    now_ms: u64,
) -> bool {
    let request = asked
        .entry(pid)
        .or_insert_with(|| TextTreeRequest::new(start));
    if request.start != start {
        *request = TextTreeRequest::new(start);
    }
    request.retry.start_try(now_ms)
}

/// Sets one switch on. False only when the app did not answer, which is
/// what an app that is still starting does; any other refusal is final.
fn switch_on(app: &mut ax::UiElement, pid: i32, name: &str) -> bool {
    let name = cf::String::from_str(name);
    let attr = ax::Attr::with_string(&name);
    match app.attr_value(attr) {
        Ok(value)
            if value.get_type_id() == cf::Boolean::type_id()
                && unsafe { std::mem::transmute::<&cf::Type, &cf::Boolean>(&value) }.value() =>
        {
            return true;
        }
        Err(e) if e == ax::err::CANNOT_COMPLETE => return false,
        _ => {}
    }
    match app.set_attr(attr, cf::Boolean::value_true()) {
        Ok(()) => true,
        Err(e) => {
            tracing::debug!("typing: pid {pid} did not take the text tree request: {e:?}");
            e != ax::err::CANNOT_COMPLETE
        }
    }
}

/// Asks the app `pid` to build its text tree. Web apps build it only for a
/// program that asks, and give no cursor place without it. A switch that is
/// already on is left alone, and none is ever set off.
///
/// This is called on every read of the focused field and never waits: a
/// process is asked once, and one that did not answer is asked again by a
/// later call.
///
/// This writes to the other app: the caller decides whether it may, and
/// passes the app's `compatibility` rule.
pub fn ask_for_text_tree(pid: i32, compatibility: bool) {
    let Some(start) = process_start(pid) else {
        return;
    };
    let mut asked = ASKED_FOR_TEXT_TREE.lock().unwrap_or_else(|e| e.into_inner());
    let requests = asked.get_or_insert_with(HashMap::new);
    if !start_ask(requests, pid, start, steady_ms()) {
        return;
    }
    let unset = requests.get(&pid).and_then(|request| request.unset);
    drop(asked);
    let unset = unset.or_else(|| {
        cidre::objc::ar_pool(|| {
            let app = ns::RunningApp::with_pid(pid)?;
            let engine = web_engine_at(Path::new(&app.bundle_url()?.path()?.to_string()));
            let bundle_id = app.bundle_id().map(|id| id.to_string()).unwrap_or_default();
            Some(text_tree_ask(engine, &bundle_id, compatibility))
        })
    });
    let mut unset = unset.unwrap_or(TextTreeAsk {
        manual: false,
        enhanced: false,
    });
    if unset.manual || unset.enhanced {
        let mut app = ax::UiElement::with_app_pid(pid);
        let _ = app.set_messaging_timeout_secs(ANSWER_WITHIN_SECS);
        unset.manual = unset.manual && !switch_on(&mut app, pid, "AXManualAccessibility");
        unset.enhanced = unset.enhanced && !switch_on(&mut app, pid, "AXEnhancedUserInterface");
    }
    let mut asked = ASKED_FOR_TEXT_TREE.lock().unwrap_or_else(|e| e.into_inner());
    let request = asked.as_mut().and_then(|requests| requests.get_mut(&pid));
    if let Some(request) = request.filter(|request| request.start == start) {
        request.unset = Some(unset);
        if !unset.manual && !unset.enhanced {
            request.retry.finish();
        }
    }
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
/// comes back with no text, no selection, no cursor place and no frame.
pub fn read_focused_field(
    most_chars: usize,
    may_read: &dyn Fn(&str, bool) -> bool,
) -> Option<FocusedField> {
    let field = focused_field(most_chars, may_read)?;
    // Which question placed the cursor, logged when it changes. No text.
    static LAST_STEP: Mutex<(i32, &str)> = Mutex::new((0, ""));
    let mut last = LAST_STEP.lock().unwrap_or_else(|e| e.into_inner());
    if *last != (field.pid, field.caret_step) {
        *last = (field.pid, field.caret_step);
        tracing::info!(
            "typing: app {} pid {} role {} purpose {:?} caret step {:?}",
            field.app_id,
            field.pid,
            field.role,
            field.purpose,
            field.caret_step
        );
    }
    drop(last);
    Some(field)
}

/// Compare the focused element and selection without reading its text.
pub fn paste_target() -> Option<impl Fn() -> bool> {
    fn target() -> Option<(arc::R<cf::Type>, arc::R<cf::Type>)> {
        let focused = ax::UiElement::sys_wide().attr_value(ax::attr::focused_ui_element()).ok()?;
        if focused.get_type_id() != ax::UiElement::type_id() { return None; }
        // SAFETY: the type id above identifies a UI element.
        let element: &ax::UiElement = unsafe { std::mem::transmute(&*focused) };
        let _ = element.set_messaging_timeout_secs(ANSWER_WITHIN_SECS);
        if text_attr(element, ax::attr::subrole()).as_deref() == Some("AXSecureTextField") {
            return None;
        }
        let role = text_attr(element, ax::attr::role())?;
        if !matches!(role.as_str(), "AXTextField" | "AXTextArea" | "AXComboBox")
            && !element.is_settable(ax::attr::value()).unwrap_or(false)
        {
            return None;
        }
        let range = element.attr_value(ax::attr::selected_text_range()).ok()
            .filter(|v| ax_value(v).and_then(|v| v.cf_range()).is_some_and(|r| r.loc >= 0 && r.len >= 0))
            .or_else(|| selected_marker_range(element))?;
        Some((focused, range))
    }
    let (element, selection) = target()?;
    Some(move || target().is_some_and(|(now, range)| element.equal(&now) && range.equal(&selection)))
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFAttributedStringGetAttributes(
        text: &cf::AttrString,
        location: isize,
        effective: *mut cf::Range,
    ) -> Option<&cf::Dictionary>;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGColorGetTypeID() -> usize;
    fn CGColorGetNumberOfComponents(colour: &cf::Type) -> usize;
    fn CGColorGetComponents(colour: &cf::Type) -> *const f64;
}

/// Red, green, blue and opacity of a grey or RGB colour.
fn colour_of(value: &cf::Type) -> Option<[f64; 4]> {
    // SAFETY: the type id is checked first, and the count says how many
    // numbers the pointer leads to.
    unsafe {
        if value.get_type_id() != CGColorGetTypeID() {
            return None;
        }
        let parts = CGColorGetComponents(value);
        if parts.is_null() {
            return None;
        }
        match std::slice::from_raw_parts(parts, CGColorGetNumberOfComponents(value)) {
            [grey, alpha] => Some([*grey, *grey, *grey, *alpha]),
            [red, green, blue, alpha] => Some([*red, *green, *blue, *alpha]),
            _ => None,
        }
    }
}

/// The style of the character before `end`.
fn style_before(element: &ax::UiElement, end: usize) -> Option<TextStyle> {
    let range = ax::Value::with_cf_range(&cf::Range { loc: end.checked_sub(1)? as isize, len: 1 });
    let parameter: &cf::Type = unsafe { std::mem::transmute(&*range) };
    let answer = param_value(element, cf::str!(c"AXAttributedStringForRange"), parameter)?;
    if answer.get_type_id() != cf::AttrString::type_id() {
        return None;
    }
    // SAFETY: the type id above says what the answer is.
    let text: &cf::AttrString = unsafe { std::mem::transmute(&*answer) };
    if text.is_empty() {
        return None;
    }
    // SAFETY: the text is not empty, so it has a first character.
    let attributes = unsafe { CFAttributedStringGetAttributes(text, 0, std::ptr::null_mut()) }?;
    let font = attributes
        .value(cf::str!(c"AXFont"))
        .filter(|value| value.get_type_id() == cf::Dictionary::type_id())
        // SAFETY: the type id was just checked.
        .map(|value| unsafe { std::mem::transmute::<&cf::Type, &cf::Dictionary>(value) });
    Some(TextStyle {
        font: font.and_then(|font| text_of(font.value(cf::str!(c"AXFontName"))?)),
        size: font
            .and_then(|font| font.value(cf::str!(c"AXFontSize")))
            .filter(|value| value.get_type_id() == cf::Number::type_id())
            // SAFETY: the type id was just checked.
            .and_then(|value| unsafe { std::mem::transmute::<&cf::Type, &cf::Number>(value) }.to_f64()),
        colour: attributes.value(cf::str!(c"AXForegroundColor")).and_then(colour_of),
    })
}

/// How many parents are asked before a field counts as outside a web page.
const MOST_PARENTS: usize = 40;

/// Whether the element sits in a web page. `None` when the app stopped
/// answering before that was settled.
fn in_web_page(element: &ax::UiElement) -> Option<bool> {
    let deadline = Instant::now() + Duration::from_secs_f32(ANSWER_WITHIN_SECS);
    let mut at = element.parent().ok()?;
    for _ in 0..MOST_PARENTS {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return None;
        }
        let _ = at.set_messaging_timeout_secs(left.as_secs_f32());
        match text_attr(&at, ax::attr::role())?.as_str() {
            "AXWebArea" => return Some(true),
            "AXWindow" | "AXApplication" => return Some(false),
            _ => at = at.parent().ok()?,
        }
    }
    None
}

/// The field's purpose, asked once for each field that gets the focus.
fn purpose_of(element: &ax::UiElement, role: &str, subrole: String, app_name: &str) -> Purpose {
    thread_local! {
        static LAST: RefCell<Option<(arc::R<ax::UiElement>, Purpose)>> = const { RefCell::new(None) };
    }
    LAST.with_borrow_mut(|last| match last {
        Some((asked, purpose)) if asked.equal(element) => *purpose,
        _ => {
            let (purpose, settled) = read_purpose(element, role, subrole, app_name);
            *last = settled.then(|| (element.retained(), purpose));
            purpose
        }
    })
}

/// The purpose, and false when the app did not answer in time.
fn read_purpose(element: &ax::UiElement, role: &str, subrole: String, app_name: &str) -> (Purpose, bool) {
    let one_line = is_one_line(role);
    let names = if one_line {
        [ax::attr::placeholder_value(), ax::attr::title(), ax::attr::desc()]
            .into_iter()
            .filter_map(|attr| text_attr(element, attr))
            .collect()
    } else {
        Vec::new()
    };
    let in_page = if one_line && is_browser(app_name) { in_web_page(element) } else { Some(true) };
    let labels = FieldLabels { role: role.to_string(), subrole, names, browser_control: in_page == Some(false) };
    (purpose(&labels), in_page.is_some())
}

fn focused_field(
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
        purpose: Purpose::Unknown,
        secure,
        private_window: is_element_private(element),
        readable: false,
        before: String::new(),
        after: String::new(),
        selected: String::new(),
        caret: None,
        caret_estimated: false,
        caret_step: "",
        selection_rect: None,
        frame: None,
        style: TextStyle::default(),
    };
    if secure || !may_read(&field.app_id, field.private_window) {
        return Some(field);
    }
    field.purpose = purpose_of(element, &field.role, subrole, &field.app_name);
    field.frame = frame_of(element);
    field.caret = field.frame.map(estimated_caret);
    field.caret_estimated = field.caret.is_some();
    if field.caret_estimated {
        field.caret_step = "estimate";
    }

    let range = element
        .attr_value(ax::attr::selected_text_range())
        .ok()
        .and_then(|v| ax_value(&v)?.cf_range());
    let value = text_attr(element, ax::attr::value());
    let (Some(range), Some(value)) = (range, value) else {
        // Some apps give only the selection; actions on selected text still
        // work with that.
        field.selected = text_attr(element, ax::attr::selected_text()).unwrap_or_default();
        if !field.selected.is_empty() {
            field.selection_rect = selection_bounds_by_marker(element);
        }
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
    let mut lookups = ElementLookups {
        element,
        frame: field.frame,
        end_marker: None,
    };
    let mut exact = caret_from_bounds(
        selected.chars().last().or_else(|| before.chars().last()),
        after.chars().next(),
        location + length,
        &mut lookups,
    );
    // A field that places its own characters counts them as its value does.
    let places_characters = matches!(exact, Some((_, "before" | "after")));
    let (before, selected, after) = (!places_characters)
        .then(|| counted_split(element, &value, location, length))
        .flatten()
        .unwrap_or((before, selected, after));
    field.before = last_chars(before, most_chars).to_string();
    field.selected = selected.to_string();
    field.after = first_chars(after, most_chars).to_string();
    if exact.is_none() {
        let end = before.len() + selected.len();
        let tree = ElementTree {
            deadline: Instant::now() + Duration::from_secs_f32(ANSWER_WITHIN_SECS),
        };
        if let Ok(mut pieces) = TreePieces::under(tree, &element.retained()) {
            if length == 0 && after == "\n" {
                if let Some((_, marker)) = lookups.end_marker() {
                    let owner = param_value(element, cf::str!(c"AXUIElementForTextMarker"), marker);
                    pieces.field_marker = owner.as_deref() == Some(&*focused);
                }
            }
            exact = caret_from_pieces(&value[..end], after, &mut pieces);
        }
    }
    if let Some((caret, step)) = exact {
        field.caret = Some(caret);
        field.caret_estimated = false;
        field.caret_step = step;
    }
    field.style = style_before(element, location + length).unwrap_or_default();
    if length > 0 {
        field.selection_rect = bounds_for_range(element, location as isize, length as isize)
            .filter(|rect| plausible_bounds(*rect, false))
            .or_else(|| selection_bounds_by_marker(element));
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
    fn a_process_is_asked_once_however_long_it_runs_and_a_reused_id_is_asked_again() {
        let mut asked = HashMap::new();
        assert!(start_ask(&mut asked, 7, (100, 5), 0));
        asked.get_mut(&7).unwrap().retry.finish();
        assert!(!start_ask(&mut asked, 7, (100, 5), 1_000));
        assert!(!start_ask(&mut asked, 7, (100, 5), 900_000));
        assert!(start_ask(&mut asked, 8, (100, 5), 900_000));
        assert!(start_ask(&mut asked, 7, (900, 0), 900_000), "a later process with the same id");
        asked.get_mut(&7).unwrap().retry.finish();
        assert!(!start_ask(&mut asked, 7, (900, 0), 901_000));
    }

    #[test]
    fn a_process_that_did_not_answer_is_asked_again_after_a_wait() {
        let mut asked = HashMap::new();
        assert!(start_ask(&mut asked, 7, (100, 5), 0));
        assert!(!start_ask(&mut asked, 7, (100, 5), 100));
        assert!(start_ask(&mut asked, 7, (100, 5), 250));
        assert!(start_ask(&mut asked, 7, (900, 0), 260), "a later process with the same id does not wait");
    }

    #[test]
    fn this_process_has_a_start_time_and_a_missing_one_has_none() {
        let own = process_start(std::process::id() as i32).expect("own start time");
        assert!(own.0 > 1_600_000_000);
        assert_eq!(process_start(i32::MAX), None);
    }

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
