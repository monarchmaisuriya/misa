//! What writing help draws at the cursor: a suggestion as faint text that
//! continues the line, a typo card, an emoji row, a notice, or a bar of
//! buttons beside a selection. The panel never takes the keyboard from the
//! app being typed in.
//!
//! AppKit runs on the main thread only, so every call here hands its work
//! to the main queue. That queue is served only while the menu bar runs.

use misa_a11y::typing::{ScreenRect, TextStyle};
use misa_writing::settings::{Appearance, SuggestionStyle};

/// A rectangle in AppKit's screen space: points, origin at the bottom-left
/// corner of the main display.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// What the panel shows.
#[derive(Debug, Clone, PartialEq)]
pub enum View {
    /// A suggestion. `accept_key` is the name of the key that takes it,
    /// drawn after the text; `None` draws no key. `style` is the field's own.
    Suggestion { text: String, accept_key: Option<String>, style: TextStyle },
    /// A card or a notice.
    Text { text: String },
    /// A toolbar of buttons as (id, title). A press sends the id to the
    /// service. The ids `bar:more` and `bar:close` are the bar's own.
    Bar { items: Vec<(String, String)> },
    /// An action's result before it replaces anything: the action's title,
    /// the text, and buttons as (id, title). `quiet` text is a status or a
    /// fault, not a result.
    Result { title: String, body: String, quiet: bool, buttons: Vec<(String, String)> },
}

/// How a field takes more text than its line has room for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FieldShape {
    /// The text goes on in the next line.
    #[default]
    Wraps,
    /// The field holds one line, however tall it is drawn.
    OneLine,
    /// The field gets wider with its text.
    Grows,
}

/// Where the focused field and its cursor are, measured from the top-left
/// of the main display.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Anchor {
    pub caret: Option<ScreenRect>,
    /// `caret` is a guess from the field's frame.
    pub estimated: bool,
    pub frame: Option<ScreenRect>,
    /// Where the selected text is, when the app says.
    pub selection: Option<ScreenRect>,
    /// The field holds no text.
    pub empty: bool,
    /// Nonblank text remains somewhere in the field.
    pub occupied: bool,
    pub same_line: bool,
    pub explicit: bool,
    pub shape: FieldShape,
}

/// How a suggestion is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GhostMode {
    /// Text alone, continuing the line at the cursor.
    Inline,
    /// The text in a small filled label beside the cursor or the field.
    Label,
}

const GAP: f64 = 3.0;
const LABEL_GAP: f64 = 4.0;
const CARD_GAP: f64 = 8.0;

/// Turns a rectangle measured from the top-left of the main display into
/// AppKit's bottom-left space.
pub fn to_appkit(rect: ScreenRect, main_display_height: f64) -> Rect {
    Rect { x: rect.x, y: main_display_height - rect.y - rect.height, width: rect.width, height: rect.height }
}

fn under(anchor: Option<Rect>, size: (f64, f64), screen: Rect, gap: f64) -> (f64, f64) {
    let (width, height) = size;
    let Some(anchor) = anchor else {
        return (screen.x + (screen.width - width) / 2.0, screen.y + screen.height * 0.15);
    };
    let below = anchor.y - height - gap;
    let y = if below >= screen.y { below } else { anchor.y + anchor.height + gap };
    let furthest_right = (screen.x + screen.width - width).max(screen.x);
    (anchor.x.clamp(screen.x, furthest_right), y)
}

/// Where the panel's bottom-left corner goes: just under the cursor, above
/// it when there is no room below, and never off the screen's sides. With no
/// cursor place it sits low in the middle of the screen.
pub fn place(caret: Option<Rect>, size: (f64, f64), screen: Rect) -> (f64, f64) {
    under(caret, size, screen, GAP)
}

/// Where a suggestion's label goes: under the leading edge of the field or
/// cursor it belongs to, above when there is no room below.
pub fn place_label(beside: Option<Rect>, size: (f64, f64), screen: Rect) -> (f64, f64) {
    under(beside, size, screen, LABEL_GAP)
}

// Prefer the selection's start. If it is offscreen, use the largest visible part.
fn bar_display(at: Rect, screens: impl Iterator<Item = Rect>) -> Option<usize> {
    let mut best = None;
    let mut area = 0.0;
    for (index, screen) in screens.enumerate() {
        if holds(&screen, &at) {
            return Some(index);
        }
        let width = (screen.x + screen.width).min(at.x + at.width) - screen.x.max(at.x);
        let height = (screen.y + screen.height).min(at.y + at.height) - screen.y.max(at.y);
        if width > 0.0 && height > 0.0 && width * height > area {
            area = width * height;
            best = Some(index);
        }
    }
    best
}

fn holds(screen: &Rect, at: &Rect) -> bool {
    at.x >= screen.x && at.x < screen.x + screen.width && at.y >= screen.y && at.y < screen.y + screen.height
}

fn suggestion_label(at: Option<Rect>, size: (f64, f64), screen: Rect) -> Option<Rect> {
    let (x, y) = place_label(at, size, screen);
    (y >= screen.y && y + size.1 <= screen.y + screen.height && size.0 <= screen.width)
        .then_some(Rect { x, y, width: size.0, height: size.1 })
}

fn place_bar(at: Option<Rect>, size: (f64, f64), screen: Rect) -> (f64, f64) {
    let Some(at) = at else { return place_card(None, size, screen) };
    let above = at.y + at.height + CARD_GAP;
    let top = (screen.y + screen.height - size.1).max(screen.y);
    let y = if above <= top { above } else { at.y - size.1 - CARD_GAP };
    let right = (screen.x + screen.width - size.0).max(screen.x);
    (at.x.clamp(screen.x, right), y.clamp(screen.y, top))
}

/// Where a result card goes: under the selected text, above
/// when there is no room below.
pub fn place_card(beside: Option<Rect>, size: (f64, f64), screen: Rect) -> (f64, f64) {
    under(beside, size, screen, CARD_GAP)
}

/// What the toolbar and a result card are placed beside: the selected text
/// when the app says where it is, and else what any panel is placed beside.
pub fn card_anchor(anchor: &Anchor) -> Option<ScreenRect> {
    anchor.selection.or_else(|| beside(anchor))
}

/// The app said where the cursor is.
pub fn caret_is_exact(anchor: &Anchor) -> bool {
    anchor.caret.is_some() && !anchor.estimated
}

/// What a panel or label is placed beside: the cursor when the app said
/// where it is, and else the whole field, since a guessed cursor may be far
/// from the text being typed.
pub fn beside(anchor: &Anchor) -> Option<ScreenRect> {
    match anchor.caret {
        Some(caret) if !anchor.estimated => Some(caret),
        _ => anchor.frame,
    }
}

/// A suggestion of more than one line cannot continue a line, and a guessed
/// cursor is not a place to draw text over the app's own text. In an empty
/// field the guess is the field's start, where the first word goes.
pub fn ghost_mode(style: SuggestionStyle, text: &str, anchor: &Anchor) -> GhostMode {
    let placed = caret_is_exact(anchor) || (anchor.caret.is_some() && anchor.empty);
    if style == SuggestionStyle::Inline && !anchor.same_line && placed && !text.contains(['\n', '\r']) {
        GhostMode::Inline
    } else {
        GhostMode::Label
    }
}

/// How much taller a label is than the line of the same text in an app: 19
/// points against 18 for the system font at 16.
const LABEL_OVER_LINE: f64 = 1.15;

// With later paragraphs, wrapping would cover the next row. Only use
// a measured row in the visible part of the field.
fn available_row(caret: Rect, field: Option<Rect>, screen: Rect, height: f64) -> bool {
    let inside = |r: Rect| holds(&r, &caret) && caret.y + caret.height <= r.y + r.height;
    height <= caret.height * LABEL_OVER_LINE && inside(screen) && field.is_some_and(inside)
}

/// A label beside the text is drawn only for a person who chose that look or
/// pressed the key for a suggestion.
fn allow_label(style: SuggestionStyle, anchor: &Anchor) -> bool {
    style == SuggestionStyle::Label || anchor.explicit
}

/// The suggestion's text size in points: `fixed` when it is set, else the
/// field's own size, else a share of the cursor's height, which is the app's
/// line height. A zoomed page can report a size it does not draw, so the
/// field's size counts only when it suits the cursor.
pub fn ghost_font_size(caret_height: f64, fixed: u32, reported: Option<f64>) -> f64 {
    if fixed != 0 {
        return f64::from(fixed);
    }
    reported
        .filter(|size| *size > 0.0 && (1.0..=1.7).contains(&(caret_height / size)))
        .unwrap_or((caret_height * 0.78).clamp(9.0, 40.0))
}

/// The frame of inline suggestion text of `size`: it starts at the cursor,
/// is centred on the cursor's line, and is cut at the screen's right edge.
/// `None` when nothing of it would be on the screen.
pub fn inline_frame(caret: Rect, size: (f64, f64), screen: Rect) -> Option<Rect> {
    let (width, height) = size;
    let room = screen.x + screen.width - caret.x;
    let width = width.min(room);
    (width > 0.0).then_some(Rect { x: caret.x, y: caret.y + (caret.height - height) / 2.0, width, height })
}

/// The room an inline suggestion has: lines after the first run from `left`
/// to `right`, and there are at most `max_lines` of them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GhostRoom {
    pub left: f64,
    pub right: f64,
    pub max_lines: usize,
}

/// The space between a field's edge and its text, when the app does not say.
const FIELD_INSET: f64 = 8.0;
const MAX_GHOST_LINES: usize = 4;

/// A suggestion stays inside its field: it ends short of the field's right
/// edge and wraps to the field's left edge. A one-line field gets one line,
/// and so does a field that grows, up to the screen's edge. No line goes
/// below the screen. With no field it is one line to the screen's edge.
pub fn ghost_room(caret: Rect, field: Option<Rect>, screen: Rect, shape: FieldShape) -> GhostRoom {
    let screen_right = screen.x + screen.width;
    let Some(field) = field.filter(|_| shape != FieldShape::Grows) else {
        return GhostRoom { left: caret.x, right: screen_right, max_lines: 1 };
    };
    let line = caret.height.max(1.0);
    let by_field = if shape == FieldShape::OneLine || field.height < line * 1.8 { 1 } else { MAX_GHOST_LINES };
    let by_screen = ((caret.y - screen.y) / line).floor().max(0.0) as usize + 1;
    GhostRoom {
        left: (field.x + FIELD_INSET).min(caret.x),
        right: (field.x + field.width - FIELD_INSET).min(screen_right),
        max_lines: by_field.min(by_screen),
    }
}

/// Splits a suggestion into lines of whole words: the first line has
/// `first` points of room and later ones `full`. A first word with no room
/// starts on the next line, leaving the first empty. The text ends at the
/// first word that has no room on the last line, or is wider than a line.
/// Empty when no word fits.
pub fn ghost_lines(text: &str, first: f64, full: f64, max_lines: usize, width_of: &dyn Fn(&str) -> f64) -> Vec<String> {
    let mut lines = vec![String::new()];
    for word in text.split_inclusive(char::is_whitespace) {
        let room = if lines.len() == 1 { first } else { full };
        let line = &lines[lines.len() - 1];
        let longer = format!("{line}{word}");
        if width_of(longer.trim_end()) <= room {
            let last = lines.len() - 1;
            lines[last] = longer;
        } else if lines.len() == max_lines || width_of(word.trim_end()) > full {
            break;
        } else {
            lines.push(word.to_string());
        }
    }
    let mut lines: Vec<String> = lines.iter().map(|line| line.trim_end().to_string()).collect();
    while lines.last().is_some_and(|line| line.is_empty()) {
        lines.pop();
    }
    lines
}

/// The start of `text` whose words are the ones in `lines`. The accept keys
/// type the whole suggestion, so one drawn in part is cut to this first.
pub fn drawn_part<'a>(text: &'a str, lines: &[String]) -> &'a str {
    let mut end = 0;
    for _ in lines.iter().flat_map(|line| line.split_whitespace()) {
        let rest = &text[end..];
        let word = rest.len() - rest.trim_start().len();
        end += word + rest[word..].find(char::is_whitespace).unwrap_or(rest.len() - word);
    }
    &text[..end]
}

/// How long the fade-in runs, in seconds. 0 means none.
pub fn fade_seconds(fade_ms: u64, reduce_motion: bool) -> f64 {
    if reduce_motion {
        0.0
    } else {
        fade_ms as f64 / 1_000.0
    }
}

/// The SF Symbol drawn beside an action's title on the bar.
/// Whether a button writes its title. A toolbar button with an icon is
/// the icon alone unless names are asked for; a result button always
/// writes it, and so does a button with no icon.
pub fn bar_writes_title(toolbar: bool, labels: bool, has_icon: bool) -> bool {
    !has_icon || !toolbar || labels
}

pub fn bar_symbol(action_id: &str) -> Option<&'static str> {
    Some(match action_id {
        "rephrase" => "arrow.triangle.2.circlepath",
        "fix_grammar" => "text.badge.checkmark",
        "shorten" => "arrow.down.right.and.arrow.up.left",
        "tone_formal" => "briefcase",
        "tone_friendly" => "face.smiling",
        "translate" => "globe",
        "synonyms" => "text.magnifyingglass",
        "trim_lines" => "text.alignleft",
        "sort_lines" => "arrow.up.arrow.down",
        "count" => "number",
        "calculate" => "function",
        "search_web" => "magnifyingglass",
        "copy" => "doc.on.doc",
        "cut" => "scissors",
        "bar:more" => "ellipsis",
        "bar:close" => "xmark",
        "result:retry" => "arrow.clockwise",
        "result:copy" => "doc.on.doc",
        "result:replace" => "checkmark",
        id if id.starts_with("case_") => "textformat",
        id if id.starts_with("custom:") => "wand.and.stars",
        _ => return None,
    })
}

#[cfg(target_os = "macos")]
pub use macos::{failure, finish_listening, listening, waveform, voice_status, correction, hide, show, show_if, spelled_right};

#[cfg(not(target_os = "macos"))]
mod other {
    use super::*;
    pub fn show(_view: View, _anchor: Anchor, _look: Appearance, _presses: std::sync::mpsc::Sender<String>) {}
    pub fn show_if(_view: View, _anchor: Anchor, _look: Appearance, _presses: std::sync::mpsc::Sender<String>,
        _current: impl FnOnce() -> bool + Send + 'static, _shown: impl FnOnce(bool, Option<String>) + Send + 'static) {}
    pub fn hide() {}
    pub fn correction(_word: String, _wait: std::time::Duration) -> Option<String> {
        None
    }
    pub fn spelled_right(_word: String, _wait: std::time::Duration) -> Option<bool> {
        None
    }
}
#[cfg(not(target_os = "macos"))]
pub use other::{correction, hide, show, show_if, spelled_right};

#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use dispatch2::DispatchQueue;
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadOnly};
    use objc2_app_kit::{
        NSAnimatablePropertyContainer, NSAnimationContext, NSBackingStoreType, NSBezelStyle, NSBox, NSBoxType, NSButton,
        NSCellImagePosition,
        NSColor, NSControl, NSControlSize, NSFont, NSImage, NSPanel, NSPopUpMenuWindowLevel, NSScreen, NSSpellChecker,
        NSTextField, NSTitlePosition, NSView, NSWindowCollectionBehavior, NSWindowStyleMask, NSWorkspace,
    };
    use objc2_foundation::{MainThreadMarker, NSObject, NSPoint, NSRect, NSSize, NSString};
    use std::cell::RefCell;
    use std::sync::mpsc::{self, Sender};
    use std::time::Duration;

    /// Cards, notices and labels share one corner radius.
    const RADIUS: f64 = 6.0;
    const BAR_RADIUS: f64 = 10.0;
    const RESULT_RADIUS: f64 = 8.0;
    const RESULT_WIDTH: f64 = 440.0;
    const RESULT_PAD: f64 = 12.0;
    const RESULT_GAP: f64 = 12.0;
    const RESULT_ACTION_HEIGHT: f64 = 28.0;
    const RESULT_LABEL_SIZE: f64 = 11.0;
    const RESULT_LINES: isize = 14;
    const PAD_X: f64 = 8.0;
    const PAD_Y: f64 = 5.0;
    const LABEL_PAD_X: f64 = 6.0;
    const LABEL_PAD_Y: f64 = 3.0;
    const BORDER: f64 = 1.0;
    const MAX_TEXT_WIDTH: f64 = 460.0;
    const FONT_SIZE: f64 = 13.0;
    /// A text field draws its text this far inside its own frame.
    const TEXT_INSET: f64 = 2.0;
    const KEY_GAP: f64 = 6.0;
    const KEY_PAD_X: f64 = 3.0;
    const KEY_RADIUS: f64 = 3.0;

    /// What is drawn behind the views.
    #[derive(Clone, Copy, PartialEq)]
    enum Backdrop {
        /// Nothing: the app shows through around the text.
        Clear,
        /// A plain filled shape with this corner radius, for a suggestion
        /// that is not inline.
        Label(f64),
        /// A bordered, shadowed shape with this corner radius, for cards,
        /// notices and the bar.
        Panel(f64),
    }

    struct BarState {
        ids: RefCell<Vec<String>>,
        presses: RefCell<Option<Sender<String>>>,
    }

    define_class!(
        // SAFETY: NSObject has no subclassing requirements and BarTarget does
        // not implement Drop.
        #[unsafe(super = NSObject)]
        #[thread_kind = MainThreadOnly]
        #[ivars = BarState]
        struct BarTarget;

        impl BarTarget {
            #[unsafe(method(pressed:))]
            fn pressed(&self, sender: &NSControl) {
                let id = self.ivars().ids.borrow().get(sender.tag() as usize).cloned();
                match id.as_deref() {
                    Some("cancel-dictation") => { crate::voice::cancel_shortcut(); return; }
                    Some("close-error") => { close_error(); return; }
                    _ => {}
                }
                if let (Some(id), Some(presses)) = (id, self.ivars().presses.borrow().as_ref()) {
                    // The service may have stopped; a press then does nothing.
                    let _ = presses.send(id);
                }
            }
        }
    );

    impl BarTarget {
        fn new(mtm: MainThreadMarker) -> Retained<Self> {
            let this = Self::alloc(mtm).set_ivars(BarState { ids: RefCell::new(Vec::new()), presses: RefCell::new(None) });
            // SAFETY: NSObject's init has this signature.
            unsafe { msg_send![super(this), init] }
        }
    }

    struct Parts {
        panel: Retained<NSPanel>,
        target: Retained<BarTarget>,
        views: Vec<Retained<NSView>>,
    }

    thread_local! {
        static PARTS: RefCell<Option<Parts>> = const { RefCell::new(None) };
    }

    thread_local! {
        static BARS: RefCell<Vec<Retained<NSBox>>> = const { RefCell::new(Vec::new()) };
        static VOICE: RefCell<Option<Parts>> = const { RefCell::new(None) };
        static ERRORS: RefCell<(Option<Parts>, std::collections::VecDeque<String>)> = RefCell::default();
    }

    // The typing panel is cleared on keystrokes. Recording and error notices
    // must stay visible independently, without taking the editor's focus.
    fn status_panel(slot: &mut Option<Parts>, message: Option<&str>, error: bool, top: bool) {
        if !error { BARS.with(|bars| bars.borrow_mut().clear()); }
        let Some(message) = message else {
            if let Some(parts) = slot { parts.panel.orderOut(None); }
            return;
        };
        let Some(mtm) = MainThreadMarker::new() else { return };
        let Some(screen) = NSScreen::mainScreen(mtm) else { return };
        let screen = rect_of(screen.visibleFrame());
        let parts = slot.get_or_insert_with(|| new_parts(mtm));
        let Some(content) = parts.panel.contentView() else { return };
        for old in parts.views.drain(..) { old.removeFromSuperview(); }
        let shape = add_backdrop(parts, &content, Backdrop::Panel(12.0), mtm);
        let words = NSTextField::wrappingLabelWithString(&NSString::from_str(message), mtm);
        words.setFont(Some(&NSFont::systemFontOfSize(FONT_SIZE)));
        words.setTextColor(Some(&NSColor::labelColor()));
        let limit = (screen.width - 140.0).clamp(120.0, 380.0);
        words.setPreferredMaxLayoutWidth(limit);
        let size = words.sizeThatFits(NSSize::new(limit, screen.height / 2.0));
        let meter = if !error && message.starts_with("Listening") { 56.0 } else { 0.0 };
        let button = if error { ("close-error", "Dismiss") } else { ("cancel-dictation", "Cancel") };
        let (tx, _) = mpsc::channel();
        let row = add_bar(parts, &content, &[(button.0.into(), button.1.into())], false, true, false,
            tx, (size.width + meter + 24.0, 9.0), mtm);
        let width = size.width + meter + row.0 + 36.0;
        let height = size.height.max(row.1) + 18.0;
        words.setFrame(NSRect::new(NSPoint::new(14.0, (height - size.height) / 2.0), size));
        keep(parts, &content, Retained::into_super(Retained::into_super(words)));
        if let Some(shape) = shape {
            shape.setFrame(NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(width, height)));
        }
        if meter > 0.0 {
            BARS.with(|bars| {
                for i in 0..12 {
                    let bar = rounded_box(1.0, &NSColor::secondaryLabelColor(), None, mtm);
                    bar.setFrame(NSRect::new(NSPoint::new(size.width + 22.0 + i as f64 * 4.0, height / 2.0 - 1.0), NSSize::new(2.0, 2.0)));
                    keep(parts, &content, Retained::into_super(bar.clone()));
                    bars.borrow_mut().push(bar);
                }
            });
        }
        let y = if error || top { screen.y + screen.height - height - 16.0 } else { screen.y + 24.0 };
        parts.panel.setFrame_display(NSRect::new(NSPoint::new(screen.x + (screen.width - width) / 2.0, y),
            NSSize::new(width, height)), true);
        parts.panel.orderFrontRegardless();
    }

    pub fn voice_status(message: &str, placement: misa_config::dictation::Overlay) {
        use misa_config::dictation::Overlay;
        if placement == Overlay::Hidden { return; }
        let text = message.to_owned();
        DispatchQueue::main().exec_async(move || VOICE.with(|slot| {
            status_panel(&mut slot.borrow_mut(), Some(&text), false, placement == Overlay::Top);
        }));
    }

    pub fn waveform(levels: [f32; 12]) {
        DispatchQueue::main().exec_async(move || BARS.with(|bars| {
            for (bar, level) in bars.borrow().iter().zip(levels) {
                let mut frame = bar.frame();
                let height = 2.0 + 15.0 * f64::from(level);
                frame.origin.y += (frame.size.height - height) / 2.0;
                frame.size.height = height;
                bar.setFrame(frame);
            }
        }));
    }

    pub fn finish_listening() {
        // Only the dictation worker waits here. Let earlier Cancel clicks finish before committing.
        DispatchQueue::main().exec_sync(|| VOICE.with(|slot| status_panel(&mut slot.borrow_mut(), None, false, false)));
    }

    pub fn listening(message: Option<&'static str>) {
        DispatchQueue::main().exec_async(move || VOICE.with(|slot| status_panel(&mut slot.borrow_mut(), message, false, false)));
    }

    pub fn failure(message: String) {
        tracing::warn!("{}", message);
        DispatchQueue::main().exec_async(move || ERRORS.with(|slot| {
            let (panel, queue) = &mut *slot.borrow_mut();
            queue.push_back(message);
            if queue.len() == 1 { status_panel(panel, queue.front().map(String::as_str), true, true); }
        }));
    }

    fn close_error() {
        DispatchQueue::main().exec_async(|| ERRORS.with(|slot| {
            let (panel, queue) = &mut *slot.borrow_mut();
            queue.pop_front();
            status_panel(panel, queue.front().map(String::as_str), true, true);
        }));
    }

    fn new_parts(mtm: MainThreadMarker) -> Parts {
        let style = NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel;
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(10.0, 10.0));
        let panel =
            NSPanel::initWithContentRect_styleMask_backing_defer(NSPanel::alloc(mtm), frame, style, NSBackingStoreType::Buffered, false);
        panel.setFloatingPanel(true);
        panel.setBecomesKeyOnlyIfNeeded(true);
        panel.setHidesOnDeactivate(false);
        // The editor keeps focus while the pointer is over the action bar.
        panel.setAllowsToolTipsWhenApplicationIsInactive(true);
        panel.setLevel(NSPopUpMenuWindowLevel);
        // The window itself draws nothing: inline text has the app showing
        // through, and every other look draws its own rounded backdrop.
        panel.setOpaque(false);
        panel.setBackgroundColor(Some(&NSColor::clearColor()));
        panel.setCollectionBehavior(NSWindowCollectionBehavior::CanJoinAllSpaces | NSWindowCollectionBehavior::FullScreenAuxiliary);
        // SAFETY: the panel is kept in PARTS for the life of the program, so
        // it must not free itself when ordered out.
        unsafe { panel.setReleasedWhenClosed(false) };
        Parts { panel, target: BarTarget::new(mtm), views: Vec::new() }
    }

    fn keep(parts: &mut Parts, content: &NSView, view: Retained<NSView>) {
        content.addSubview(&view);
        parts.views.push(view);
    }

    fn rounded_box(radius: f64, fill: &NSColor, border: Option<&NSColor>, mtm: MainThreadMarker) -> Retained<NSBox> {
        let shape = NSBox::new(mtm);
        shape.setBoxType(NSBoxType::Custom);
        shape.setTitlePosition(NSTitlePosition::NoTitle);
        shape.setCornerRadius(radius);
        shape.setFillColor(fill);
        match border {
            Some(colour) => {
                shape.setBorderColor(colour);
                shape.setBorderWidth(BORDER);
            }
            None => shape.setBorderWidth(0.0),
        }
        shape
    }

    /// Adds the backdrop for a panel of `size`. It is added before the other
    /// views so it sits behind them.
    fn add_backdrop(parts: &mut Parts, content: &NSView, backdrop: Backdrop, mtm: MainThreadMarker) -> Option<Retained<NSBox>> {
        let shape = match backdrop {
            Backdrop::Clear => return None,
            Backdrop::Label(radius) => rounded_box(radius, &NSColor::textBackgroundColor(), None, mtm),
            Backdrop::Panel(radius) => {
                rounded_box(radius, &NSColor::windowBackgroundColor(), Some(&NSColor::separatorColor()), mtm)
            }
        };
        keep(parts, content, Retained::into_super(shape.clone()));
        Some(shape)
    }

    fn label(text: &str, font: &NSFont, colour: &NSColor, mtm: MainThreadMarker) -> Retained<NSTextField> {
        let label = NSTextField::labelWithString(&NSString::from_str(text), mtm);
        label.setFont(Some(font));
        label.setTextColor(Some(colour));
        label
    }

    /// Adds text with its bottom-left corner at `at`, then the accept key
    /// in an outlined keycap, and returns the size of both together.
    ///
    /// `inline` text stays on one line and its first character, not the
    /// text field's frame, starts at `at.0`. Other text wraps.
    #[allow(clippy::too_many_arguments)]
    fn add_text(
        parts: &mut Parts,
        content: &NSView,
        text: &str,
        accept_key: Option<&str>,
        font: &NSFont,
        colour: &NSColor,
        at: (f64, f64),
        inline: bool,
        mtm: MainThreadMarker,
    ) -> (f64, f64) {
        let words = label(text, font, colour, mtm);
        let (text_size, lead) = if inline {
            words.setMaximumNumberOfLines(1);
            words.sizeToFit();
            (words.frame().size, TEXT_INSET)
        } else {
            words.setMaximumNumberOfLines(6);
            words.setPreferredMaxLayoutWidth(MAX_TEXT_WIDTH);
            (words.sizeThatFits(NSSize::new(MAX_TEXT_WIDTH, 400.0)), 0.0)
        };
        let mut width = text_size.width - lead * 2.0;
        let mut height = text_size.height;

        let key = accept_key.map(|name| {
            let key = label(name, &NSFont::systemFontOfSize((font.pointSize() * 0.72).max(8.0)), colour, mtm);
            key.sizeToFit();
            key
        });
        if let Some(key) = &key {
            height = height.max(key.frame().size.height);
        }
        words.setFrame(NSRect::new(NSPoint::new(at.0 - lead, at.1 + (height - text_size.height) / 2.0), text_size));
        keep(parts, content, Retained::into_super(Retained::into_super(words)));

        if let Some(key) = key {
            let key_size = key.frame().size;
            let cap_frame = NSRect::new(
                NSPoint::new(at.0 + width + KEY_GAP, at.1 + (height - key_size.height) / 2.0),
                NSSize::new(key_size.width + KEY_PAD_X * 2.0, key_size.height),
            );
            let cap = rounded_box(KEY_RADIUS, &NSColor::clearColor(), Some(colour), mtm);
            cap.setFrame(cap_frame);
            key.setFrameOrigin(NSPoint::new(cap_frame.origin.x + KEY_PAD_X, cap_frame.origin.y));
            keep(parts, content, Retained::into_super(cap));
            keep(parts, content, Retained::into_super(Retained::into_super(key)));
            width += KEY_GAP + cap_frame.size.width;
        }
        (width, height)
    }

    /// Adds buttons from `at` rightwards and returns their size. On a
    /// `toolbar` a button shows its edge only under the pointer, and the
    /// close button is a lone icon after a divider.
    #[allow(clippy::too_many_arguments)]
    fn add_bar(
        parts: &mut Parts,
        content: &NSView,
        items: &[(String, String)],
        icons: bool,
        labels: bool,
        toolbar: bool,
        presses: Sender<String>,
        at: (f64, f64),
        mtm: MainThreadMarker,
    ) -> (f64, f64) {
        *parts.target.ivars().ids.borrow_mut() = items.iter().map(|(id, _)| id.clone()).collect();
        *parts.target.ivars().presses.borrow_mut() = Some(presses);
        let target: Retained<BarTarget> = parts.target.clone();
        let target: &AnyObject = &target;
        let font = NSFont::systemFontOfSize(FONT_SIZE);
        let mut x = at.0;
        let mut tallest: f64 = 0.0;
        for (index, (id, title)) in items.iter().enumerate() {
            // SAFETY: `pressed:` is defined on BarTarget above and
            // takes the sending control.
            let button = unsafe {
                NSButton::buttonWithTitle_target_action(&NSString::from_str(title), Some(target), Some(sel!(pressed:)), mtm)
            };
            button.setTag(index as isize);
            button.setControlSize(NSControlSize::Small);
            button.setFont(Some(&font));
            let closes = toolbar && id == "bar:close";
            if toolbar {
                button.setBezelStyle(NSBezelStyle::AccessoryBarAction);
                button.setShowsBorderOnlyWhileMouseInside(true);
            }
            // A symbol this macOS does not have leaves the title alone.
            let symbol = bar_symbol(id).filter(|_| icons || closes).and_then(|name| {
                NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(name), Some(&NSString::from_str(title)))
            });
            if let Some(symbol) = symbol {
                button.setImage(Some(&symbol));
                if closes || !bar_writes_title(toolbar, labels, true) {
                    button.setTitle(&NSString::from_str(""));
                    button.setImagePosition(NSCellImagePosition::ImageOnly);
                    button.setToolTip(Some(&NSString::from_str(title)));
                } else {
                    button.setImagePosition(NSCellImagePosition::ImageLeading);
                }
            }
            button.sizeToFit();
            let size = button.frame().size;
            button.setFrameOrigin(NSPoint::new(x, at.1));
            x += size.width + GAP;
            tallest = tallest.max(size.height);
            keep(parts, content, Retained::into_super(Retained::into_super(button)));
        }
        (x - GAP - at.0, tallest)
    }

    /// The named font at `size`, or the system font when this Mac has none by
    /// that name. The system font's own name starts with a full stop, and
    /// asking for it by name gives another font.
    fn font_named(name: Option<&str>, size: f64) -> Retained<NSFont> {
        name.filter(|name| !name.starts_with('.'))
            .and_then(|name| NSFont::fontWithName_size(&NSString::from_str(name), size))
            .unwrap_or_else(|| NSFont::systemFontOfSize(size))
    }

    fn rect_of(frame: NSRect) -> Rect {
        Rect { x: frame.origin.x, y: frame.origin.y, width: frame.size.width, height: frame.size.height }
    }

    fn show_on_main(view: View, anchor: Anchor, look: Appearance, presses: Sender<String>, fit: &mut Option<String>) -> bool {
        let Some(mtm) = MainThreadMarker::new() else {
            return false;
        };
        let screens = NSScreen::screens(mtm);
        // The first screen is the main display, whose height turns top-left
        // coordinates into AppKit's.
        let Some(main_display) = screens.firstObject() else {
            return false;
        };
        let display_height = main_display.frame().size.height;
        let caret = anchor.caret.map(|rect| to_appkit(rect, display_height));
        let beside = beside(&anchor).map(|rect| to_appkit(rect, display_height));
        let card_at = card_anchor(&anchor).map(|rect| to_appkit(rect, display_height));
        let screen = if matches!(view, View::Bar { .. }) || (anchor.occupied && matches!(view, View::Suggestion { .. })) {
            let index = card_at.and_then(|at| bar_display(at, screens.iter().map(|s| rect_of(s.frame()))));
            rect_of(screens.objectAtIndex(index.unwrap_or(0)).visibleFrame())
        } else {
            caret
                .or(beside)
                .and_then(|at| screens.iter().map(|screen| rect_of(screen.frame())).find(|screen| holds(screen, &at)))
                .unwrap_or_else(|| rect_of(main_display.frame()))
        };

        PARTS.with(|slot| {
            let mut slot = slot.borrow_mut();
            let parts = slot.get_or_insert_with(|| new_parts(mtm));
            for old in parts.views.drain(..) {
                old.removeFromSuperview();
            }
            let Some(content) = parts.panel.contentView() else {
                return false;
            };
            // False while only the start of a suggestion is drawn: its keys
            // would type words that are not on screen.
            let mut whole = true;

            // Draws `inner` on a backdrop with `pad` around it and returns
            // the size of the whole.
            let padded = |parts: &mut Parts, backdrop, pad: (f64, f64), inner: &mut dyn FnMut(&mut Parts) -> (f64, f64)| {
                let shape = add_backdrop(parts, &content, backdrop, mtm);
                let inner = inner(parts);
                let size = (inner.0 + pad.0 * 2.0, inner.1 + pad.1 * 2.0);
                if let Some(shape) = shape {
                    shape.setFrame(NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(size.0, size.1)));
                }
                size
            };
            let (backdrop, frame) = match &view {
                View::Suggestion { text, accept_key, style } => {
                    let label_colour = NSColor::labelColor().colorWithAlphaComponent(look.opacity);
                    let ink = style.colour.filter(|[.., alpha]| *alpha > 0.0);
                    let ghost_colour = ink.map_or_else(
                        || label_colour.clone(),
                        |[red, green, blue, alpha]| NSColor::colorWithSRGBRed_green_blue_alpha(red, green, blue, alpha * look.opacity),
                    );
                    // Light text means a dark field, whatever this Mac's own look is.
                    let fill_colour = match ink {
                        Some([red, green, blue, _]) if red + green + blue > 1.5 => NSColor::blackColor(),
                        Some(_) => NSColor::whiteColor(),
                        None => NSColor::textBackgroundColor(),
                    };
                    let ghost_size = ghost_font_size(caret.map_or(FONT_SIZE / 0.78, |caret| caret.height), look.text_size, style.size);
                    let field = anchor.frame.map(|rect| to_appkit(rect, display_height));
                    let font = font_named(style.font.as_deref(), ghost_size);
                    let measure = |text: &str| {
                        let words = label(text, &font, &ghost_colour, mtm);
                        words.sizeToFit();
                        words.frame().size
                    };
                    let width_of = |text: &str| if text.is_empty() { 0.0 } else { measure(text).width - TEXT_INSET * 2.0 };
                    let inline = match (ghost_mode(look.style, text, &anchor), caret) {
                        (GhostMode::Inline, Some(caret)) => {
                            let mut room = ghost_room(caret, field, screen, anchor.shape);
                            if anchor.occupied {
                                room.max_lines = 1;
                            }
                            let first = (room.right - caret.x).max(0.0);
                            let lines = ghost_lines(text, first, room.right - room.left, room.max_lines, &width_of);
                            let visible = !anchor.occupied || available_row(caret, field, screen, measure(text).height);
                            let part = drawn_part(text, &lines);
                            whole = part.len() == text.trim_end().len();
                            if visible && !whole && !anchor.explicit && !part.is_empty() {
                                *fit = Some(part.to_string());
                            }
                            (visible && (whole || fit.is_some())).then_some((caret, room, first, lines))
                        }
                        _ => None,
                    };
                    match inline {
                    Some((caret, room, first, lines)) => {
                        let within = Rect { x: screen.x, y: screen.y, width: room.right - screen.x, height: screen.height };
                        if lines.len() <= 1 {
                            let Some(line) = lines.first() else {
                                parts.panel.orderOut(None);
                                return false;
                            };
                            // The key follows text that leaves room for it.
                            let key_width = accept_key.as_deref().map_or(0.0, |key| width_of(key) + KEY_GAP + KEY_PAD_X * 2.0);
                            let key = accept_key.as_deref().filter(|_| width_of(line) + key_width <= first);
                            let size = add_text(parts, &content, line, key, &font, &ghost_colour, (0.0, 0.0), true, mtm);
                            (Backdrop::Clear, inline_frame(caret, size, within))
                        } else {
                            // One row per line, each as tall as the app's
                            // own line. A row below the field is over other
                            // content, so it gets a fill to stay readable.
                            let row = caret.height.max(1.0);
                            let text_height = measure("Ag").height;
                            let bottom = caret.y - row * (lines.len() - 1) as f64;
                            let field_bottom = field.map_or(f64::MIN, |field| field.y);
                            for (index, line) in lines.iter().enumerate().filter(|(_, line)| !line.is_empty()) {
                                let x = if index == 0 { caret.x - room.left } else { 0.0 };
                                let y = row * (lines.len() - 1 - index) as f64;
                                if bottom + y < field_bottom {
                                    let fill = rounded_box(0.0, &fill_colour, None, mtm);
                                    fill.setFrame(NSRect::new(
                                        NSPoint::new(0.0, y),
                                        NSSize::new(width_of(line) + TEXT_INSET * 2.0, row),
                                    ));
                                    keep(parts, &content, Retained::into_super(fill));
                                }
                                let at = (x, y + (row - text_height) / 2.0);
                                add_text(parts, &content, line, None, &font, &ghost_colour, at, true, mtm);
                            }
                            let frame = Rect { x: room.left, y: bottom, width: room.right - room.left, height: row * lines.len() as f64 };
                            (Backdrop::Clear, Some(frame))
                        }
                    }
                    None if !allow_label(look.style, &anchor) => (Backdrop::Clear, None),
                    None => {
                        whole = true;
                        // Under a guessed cursor the label is a plain box
                        // with no key drawn: it is not at the text.
                        let exact = caret_is_exact(&anchor);
                        let key = accept_key.as_deref().filter(|_| exact);
                        let backdrop = Backdrop::Label(if exact { RADIUS } else { 0.0 });
                        let pad = (LABEL_PAD_X, LABEL_PAD_Y);
                        let size = padded(parts, backdrop, pad, &mut |parts| {
                            add_text(parts, &content, text, key, &font, &label_colour, pad, false, mtm)
                        });
                        let at = if anchor.occupied { field.or(beside) } else { beside };
                        (backdrop, suggestion_label(at, size, screen))
                    }
                    }
                }
                View::Text { text } => {
                    let size = padded(parts, Backdrop::Panel(RADIUS), (PAD_X, PAD_Y), &mut |parts| {
                        add_text(parts, &content, text, None, &NSFont::systemFontOfSize(FONT_SIZE), &NSColor::labelColor(), (PAD_X, PAD_Y), false, mtm)
                    });
                    let (x, y) = place(beside, size, screen);
                    (Backdrop::Panel(RADIUS), Some(Rect { x, y, width: size.0, height: size.1 }))
                }
                View::Bar { items } => {
                    let size = padded(parts, Backdrop::Panel(BAR_RADIUS), (PAD_X, PAD_Y), &mut |parts| {
                        add_bar(parts, &content, items, look.bar_icons, look.bar_labels, true, presses.clone(), (PAD_X, PAD_Y), mtm)
                    });
                    let (x, y) = place_bar(card_at, size, screen);
                    (Backdrop::Panel(BAR_RADIUS), Some(Rect { x, y, width: size.0, height: size.1 }))
                }
                View::Result { title, body, quiet, buttons } => {
                    // The result owns its action hierarchy; the selection toolbar stays compact.
                    let shape = add_backdrop(parts, &content, Backdrop::Panel(RESULT_RADIUS), mtm);
                    let width = RESULT_WIDTH.min(screen.width - RESULT_PAD * 2.0);
                    let inner = width - RESULT_PAD * 2.0;
                    let words = NSTextField::wrappingLabelWithString(&NSString::from_str(body), mtm);
                    words.setSelectable(false);
                    words.setFont(Some(&NSFont::systemFontOfSize(FONT_SIZE)));
                    let ink = if *quiet { NSColor::secondaryLabelColor() } else { NSColor::labelColor() };
                    words.setTextColor(Some(&ink));
                    words.setMaximumNumberOfLines(RESULT_LINES);
                    words.setPreferredMaxLayoutWidth(inner);
                    let words_height = words.sizeThatFits(NSSize::new(inner, 600.0)).height;
                    let has_actions = buttons.iter().any(|(id, _)| id != "bar:close");
                    let words_y = RESULT_PAD + if has_actions { RESULT_ACTION_HEIGHT + RESULT_GAP } else { 0.0 };
                    words.setFrame(NSRect::new(NSPoint::new(RESULT_PAD, words_y), NSSize::new(inner, words_height)));
                    keep(parts, &content, Retained::into_super(Retained::into_super(words)));
                    let head = label(title, &NSFont::systemFontOfSize(RESULT_LABEL_SIZE), &NSColor::secondaryLabelColor(), mtm);
                    let head_y = words_y + words_height + RESULT_GAP;
                    head.setFrame(NSRect::new(NSPoint::new(RESULT_PAD, head_y + 6.0), NSSize::new(inner - RESULT_ACTION_HEIGHT, 16.0)));
                    let size = (width, head_y + RESULT_ACTION_HEIGHT + RESULT_PAD);
                    keep(parts, &content, Retained::into_super(Retained::into_super(head)));
                    *parts.target.ivars().ids.borrow_mut() = buttons.iter().map(|(id, _)| id.clone()).collect();
                    *parts.target.ivars().presses.borrow_mut() = Some(presses.clone());
                    let mut left = RESULT_PAD;
                    for (index, (id, original_title)) in buttons.iter().enumerate() {
                        let (caption, hint) = match id.as_str() {
                            "result:retry" => ("Retry", Some("⌘R")),
                            "result:copy" => ("Copy", Some("⌘C")),
                            "result:replace" => ("Replace", Some("↩")),
                            "bar:close" => ("Close", None),
                            _ => (original_title.as_str(), None),
                        };
                        let primary = id == "result:replace";
                        let closes = id == "bar:close";
                        let button = unsafe {
                            NSButton::buttonWithTitle_target_action(&NSString::from_str(caption), Some(&parts.target), Some(sel!(pressed:)), mtm)
                        };
                        button.setTag(index as isize);
                        button.setFont(Some(&NSFont::systemFontOfSize(RESULT_LABEL_SIZE + 1.0)));
                        button.setBezelStyle(NSBezelStyle::AccessoryBarAction);
                        button.setBordered(primary);
                        button.setToolTip(Some(&NSString::from_str(original_title)));
                        if closes {
                            if let Some(image) = NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str("xmark"), Some(&NSString::from_str("Close"))) {
                                button.setImage(Some(&image));
                                button.setImagePosition(NSCellImagePosition::ImageOnly);
                                button.setTitle(&NSString::from_str(""));
                            }
                        }
                        button.sizeToFit();
                        let button_width = if closes { RESULT_ACTION_HEIGHT } else { (button.frame().size.width + 12.0).max(48.0) };
                        let hint_width = if hint.is_some() { 24.0 } else { 0.0 };
                        let x = if closes { width - RESULT_PAD - button_width }
                            else if primary { width - RESULT_PAD - button_width - hint_width }
                            else { left };
                        let y = if closes { head_y } else { RESULT_PAD };
                        button.setFrame(NSRect::new(NSPoint::new(x, y), NSSize::new(button_width, RESULT_ACTION_HEIGHT)));
                        if let Some(hint) = hint {
                            let key = label(hint, &NSFont::systemFontOfSize(RESULT_LABEL_SIZE), &NSColor::secondaryLabelColor(), mtm);
                            key.setFrame(NSRect::new(NSPoint::new(x + button_width, y + 6.0), NSSize::new(hint_width, 16.0)));
                            keep(parts, &content, Retained::into_super(Retained::into_super(button)));
                            keep(parts, &content, Retained::into_super(Retained::into_super(key)));
                        } else {
                            keep(parts, &content, Retained::into_super(Retained::into_super(button)));
                        }
                        if !primary && !closes { left += button_width + hint_width + 8.0; }
                    }
                    if let Some(shape) = shape {
                        shape.setFrame(NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(size.0, size.1)));
                    }
                    let (x, y) = place_card(card_at, size, screen);
                    (Backdrop::Panel(RESULT_RADIUS), Some(Rect { x, y, width: size.0, height: size.1 }))
                }
            };
            let Some(frame) = frame.filter(|frame| frame.width > 0.0 && frame.height > 0.0) else {
                parts.panel.orderOut(None);
                return false;
            };
            parts.panel.setIgnoresMouseEvents(!matches!(view, View::Bar { .. } | View::Result { .. }));
            parts.panel.setHasShadow(matches!(backdrop, Backdrop::Panel(_)));
            parts.panel.setFrame_display(
                NSRect::new(NSPoint::new(frame.x, frame.y), NSSize::new(frame.width, frame.height)),
                true,
            );
            // The shadow follows what is drawn, which just changed.
            parts.panel.invalidateShadow();

            // Only a panel that was hidden fades in: redrawing a shown one
            // on every key must not make it blink.
            let fade = fade_seconds(look.fade_ms, NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion());
            if parts.panel.isVisible() {
                return whole;
            }
            if fade > 0.0 {
                parts.panel.setAlphaValue(0.0);
                parts.panel.orderFrontRegardless();
                NSAnimationContext::beginGrouping();
                NSAnimationContext::currentContext().setDuration(fade);
                parts.panel.animator().setAlphaValue(1.0);
                NSAnimationContext::endGrouping();
            } else {
                parts.panel.setAlphaValue(1.0);
                parts.panel.orderFrontRegardless();
            }
            whole && parts.panel.isVisible()
        })
    }

    /// Shows `view` at the cursor or beside the field. A button press sends
    /// its action id on `presses`.
    pub fn show(view: View, anchor: Anchor, look: Appearance, presses: Sender<String>) {
        show_if(view, anchor, look, presses, || true, |_, _| {});
    }

    pub fn show_if(view: View, anchor: Anchor, look: Appearance, presses: Sender<String>,
        current: impl FnOnce() -> bool + Send + 'static, shown: impl FnOnce(bool, Option<String>) + Send + 'static) {
        DispatchQueue::main().exec_async(move || {
            if current() {
                let mut fit = None;
                let visible = show_on_main(view, anchor, look, presses, &mut fit);
                shown(visible, fit);
            }
        });
    }

    pub fn hide() {
        DispatchQueue::main().exec_async(|| {
            PARTS.with(|slot| {
                if let Some(parts) = slot.borrow().as_ref() {
                    parts.panel.orderOut(None);
                }
            });
        });
    }

    fn correction_on_main(word: &str) -> Option<String> {
        let checker = NSSpellChecker::sharedSpellChecker();
        let text = NSString::from_str(word);
        let wrong = checker.checkSpellingOfString_startingAt(&text, 0);
        if wrong.length == 0 {
            return None;
        }
        let language = checker.language();
        let fix = checker
            .correctionForWordRange_inString_language_inSpellDocumentWithTag(wrong, &text, &language, 0)
            .map(|fix| fix.to_string())
            .or_else(|| {
                checker
                    .guessesForWordRange_inString_language_inSpellDocumentWithTag(wrong, &text, Some(&language), 0)
                    .and_then(|guesses| guesses.firstObject())
                    .map(|guess| guess.to_string())
            })?;
        (!fix.is_empty() && fix != word).then_some(fix)
    }

    /// The macOS spelling fix for one word, or None when the word is spelled
    /// right, has no fix, or the main thread did not answer within `wait`.
    pub fn correction(word: String, wait: Duration) -> Option<String> {
        let (reply, answer) = mpsc::channel();
        DispatchQueue::main().exec_async(move || {
            // The caller may have stopped waiting.
            let _ = reply.send(correction_on_main(&word));
        });
        answer.recv_timeout(wait).ok().flatten()
    }

    /// Whether macOS finds `word` spelled right, or None when the main
    /// thread did not answer within `wait`.
    pub fn spelled_right(word: String, wait: Duration) -> Option<bool> {
        let (reply, answer) = mpsc::channel();
        DispatchQueue::main().exec_async(move || {
            let checker = NSSpellChecker::sharedSpellChecker();
            let wrong = checker.checkSpellingOfString_startingAt(&NSString::from_str(&word), 0);
            // The caller may have stopped waiting.
            let _ = reply.send(wrong.length == 0);
        });
        answer.recv_timeout(wait).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Rect = Rect { x: 0.0, y: 0.0, width: 1000.0, height: 800.0 };

    #[test]
    fn a_top_left_rectangle_becomes_bottom_left() {
        let rect = ScreenRect { x: 10.0, y: 100.0, width: 2.0, height: 20.0 };
        assert_eq!(to_appkit(rect, 800.0), Rect { x: 10.0, y: 680.0, width: 2.0, height: 20.0 });
    }

    #[test]
    fn the_panel_sits_just_under_the_cursor() {
        let caret = Rect { x: 300.0, y: 500.0, width: 2.0, height: 18.0 };
        assert_eq!(place(Some(caret), (200.0, 24.0), SCREEN), (300.0, 500.0 - 24.0 - GAP));
    }

    #[test]
    fn the_panel_goes_above_a_cursor_on_the_last_line() {
        let caret = Rect { x: 300.0, y: 10.0, width: 2.0, height: 18.0 };
        assert_eq!(place(Some(caret), (200.0, 24.0), SCREEN).1, 10.0 + 18.0 + GAP);
    }

    #[test]
    fn the_panel_stays_inside_the_screen_sides() {
        let caret = Rect { x: 950.0, y: 500.0, width: 2.0, height: 18.0 };
        assert_eq!(place(Some(caret), (200.0, 24.0), SCREEN).0, 800.0);
        let second_screen = Rect { x: -1200.0, y: 0.0, width: 1200.0, height: 800.0 };
        let far_left = Rect { x: -1300.0, y: 500.0, width: 2.0, height: 18.0 };
        assert_eq!(place(Some(far_left), (200.0, 24.0), second_screen).0, -1200.0);
    }

    #[test]
    fn with_no_cursor_place_the_panel_is_centred_low() {
        assert_eq!(place(None, (200.0, 24.0), SCREEN), (400.0, 120.0));
    }
    const CARET: Rect = Rect { x: 300.0, y: 500.0, width: 0.0, height: 20.0 };

    #[test]
    fn suggestion_text_is_sized_from_the_cursor_height_unless_a_size_is_set() {
        assert!((ghost_font_size(20.0, 0, None) - 15.6).abs() < 1e-9);
        assert_eq!(ghost_font_size(4.0, 0, None), 9.0, "never smaller than 9");
        assert_eq!(ghost_font_size(300.0, 0, None), 40.0, "never larger than 40");
        assert_eq!(ghost_font_size(20.0, 14, Some(16.0)), 14.0);
    }

    #[test]
    fn suggestion_text_has_the_fields_own_size_unless_the_page_is_zoomed() {
        assert_eq!(ghost_font_size(30.0, 0, Some(26.0)), 26.0);
        assert_eq!(ghost_font_size(60.0, 0, Some(26.0)), 40.0, "drawn at twice the size it reports");
        assert_eq!(ghost_font_size(10.0, 0, Some(26.0)), 9.0, "drawn smaller than it reports");
        assert_eq!(ghost_font_size(20.0, 0, Some(0.0)), ghost_font_size(20.0, 0, None));
    }

    #[test]
    fn inline_text_starts_at_the_cursor_and_is_centred_on_its_line() {
        let frame = inline_frame(CARET, (120.0, 16.0), SCREEN).unwrap();
        assert_eq!(frame, Rect { x: 300.0, y: 502.0, width: 120.0, height: 16.0 });
        let taller = inline_frame(CARET, (120.0, 24.0), SCREEN).unwrap();
        assert_eq!(taller.y, 498.0);
    }

    fn ten_a_letter(text: &str) -> f64 {
        text.chars().count() as f64 * 10.0
    }

    #[test]
    fn a_suggestion_wraps_at_the_field_edge_in_whole_words() {
        let lines = ghost_lines(" by adjusting the padding", 130.0, 200.0, 4, &ten_a_letter);
        assert_eq!(lines, [" by adjusting", "the padding"]);
        // A first word with no room starts on the next line.
        assert_eq!(ghost_lines("adjusting it", 30.0, 200.0, 4, &ten_a_letter), ["", "adjusting it"]);
        // Words past the last line are left out, never half a word.
        assert_eq!(ghost_lines("one two three four", 70.0, 70.0, 2, &ten_a_letter), ["one two", "three"]);
        assert_eq!(ghost_lines("one two", 35.0, 200.0, 1, &ten_a_letter), ["one"]);
        assert!(ghost_lines("adjusting", 30.0, 200.0, 1, &ten_a_letter).is_empty());
        // A word wider than the field would be cut, so it ends the text.
        assert_eq!(ghost_lines("a incomprehensibilities b", 50.0, 100.0, 4, &ten_a_letter), ["a"]);
        assert!(ghost_lines("incomprehensibilities", 50.0, 100.0, 4, &ten_a_letter).is_empty());
    }

    #[test]
    fn a_suggestion_has_the_room_of_its_field() {
        let field = Rect { x: 100.0, y: 300.0, width: 400.0, height: 80.0 };
        let caret = Rect { x: 350.0, y: 340.0, width: 1.0, height: 18.0 };
        assert_eq!(ghost_room(caret, Some(field), SCREEN, FieldShape::Wraps), GhostRoom { left: 108.0, right: 492.0, max_lines: 4 });
        // A field one line tall never wraps.
        let one_line = Rect { height: 24.0, ..field };
        assert_eq!(ghost_room(caret, Some(one_line), SCREEN, FieldShape::Wraps).max_lines, 1);
        // No line goes below the screen.
        let low = Rect { y: 20.0, ..caret };
        assert_eq!(ghost_room(low, Some(field), SCREEN, FieldShape::Wraps).max_lines, 2);
        // A field wider than the screen ends at the screen.
        let wide = Rect { width: 2000.0, ..field };
        assert_eq!(ghost_room(caret, Some(wide), SCREEN, FieldShape::Wraps).right, 1000.0);
        // With no field it is one line from the cursor to the screen's edge.
        assert_eq!(ghost_room(caret, None, SCREEN, FieldShape::Wraps), GhostRoom { left: 350.0, right: 1000.0, max_lines: 1 });
    }

    #[test]
    fn text_in_the_fields_own_size_fits_its_row() {
        let field = Rect { x: 100.0, y: 300.0, width: 400.0, height: 200.0 };
        let caret = Rect { x: 170.0, y: 400.0, width: 0.0, height: 18.0 };
        // A 16 point label is 19 points tall, on a line of 18.
        assert!(available_row(caret, Some(field), SCREEN, 19.0));
        assert!(!available_row(caret, Some(field), SCREEN, 24.0));
    }

    #[test]
    fn a_one_line_field_gets_one_line_at_any_height() {
        for height in [24.0, 29.0, 36.0, 90.0] {
            let field = Rect { x: 100.0, y: 300.0, width: 170.0, height };
            let caret = Rect { x: 170.0, y: 300.0 + (height - 16.0) / 2.0, width: 0.0, height: 16.0 };
            let room = ghost_room(caret, Some(field), SCREEN, FieldShape::OneLine);
            assert_eq!(room.max_lines, 1, "{height}");
            let lines = ghost_lines(" and user interaction", room.right - caret.x, 154.0, room.max_lines, &ten_a_letter);
            assert_eq!(lines, [" and user"], "{height}");
        }
    }

    #[test]
    fn a_field_that_grows_with_its_text_leaves_room_past_its_edge() {
        let field = Rect { x: 100.0, y: 300.0, width: 90.0, height: 80.0 };
        let caret = Rect { x: 190.0, y: 320.0, width: 0.0, height: 30.0 };
        let room = ghost_room(caret, Some(field), SCREEN, FieldShape::Grows);
        assert_eq!(room, GhostRoom { left: 190.0, right: 1000.0, max_lines: 1 });
    }

    #[test]
    fn inline_text_is_cut_at_the_screen_edge() {
        let near_edge = Rect { x: 950.0, ..CARET };
        assert_eq!(inline_frame(near_edge, (120.0, 16.0), SCREEN).unwrap().width, 50.0);
        let past_edge = Rect { x: 1000.0, ..CARET };
        assert_eq!(inline_frame(past_edge, (120.0, 16.0), SCREEN), None);
    }

    #[test]
    fn a_label_sits_under_the_field_and_above_it_when_there_is_no_room() {
        let field = Rect { x: 200.0, y: 300.0, width: 400.0, height: 60.0 };
        assert_eq!(place_label(Some(field), (150.0, 22.0), SCREEN), (200.0, 300.0 - 22.0 - 4.0));
        let low = Rect { y: 10.0, ..field };
        assert_eq!(place_label(Some(low), (150.0, 22.0), SCREEN), (200.0, 10.0 + 60.0 + 4.0));
        let wide = Rect { x: 950.0, ..field };
        assert_eq!(place_label(Some(wide), (150.0, 22.0), SCREEN).0, 850.0);
    }

    fn anchor(caret: bool, estimated: bool, frame: bool) -> Anchor {
        Anchor {
            caret: caret.then_some(ScreenRect { x: 10.0, y: 100.0, width: 0.0, height: 20.0 }),
            estimated,
            frame: frame.then_some(ScreenRect { x: 5.0, y: 90.0, width: 400.0, height: 200.0 }),
            ..Default::default()
        }
    }

    #[test]
    fn a_guessed_cursor_takes_inline_text_only_in_an_empty_field() {
        use SuggestionStyle::Inline;
        let empty = Anchor { empty: true, ..anchor(true, true, true) };
        assert_eq!(ghost_mode(Inline, "world", &empty), GhostMode::Inline);
        assert_eq!(ghost_mode(Inline, "world", &anchor(true, true, true)), GhostMode::Label, "a field with text");
        assert_eq!(ghost_mode(Inline, "world", &Anchor { empty: true, ..anchor(false, true, true) }), GhostMode::Label);
        assert!(!caret_is_exact(&empty));
        assert!(caret_is_exact(&anchor(true, false, true)));
    }

    #[test]
    fn the_toolbar_goes_above_the_selection_and_the_result_stays_below() {
        let selection = ScreenRect { x: -700.0, y: 120.0, width: 90.0, height: 18.0 };
        let selected = Anchor { selection: Some(selection), ..anchor(true, false, true) };
        assert_eq!(card_anchor(&selected), Some(selection));
        let exact = anchor(true, false, true);
        assert_eq!(card_anchor(&exact), exact.caret);
        let at = Rect { x: 300.0, y: 500.0, width: 90.0, height: 18.0 };
        assert_eq!(place_bar(Some(at), (200.0, 24.0), SCREEN), (300.0, 526.0));
        assert_eq!(place_card(Some(at), (200.0, 24.0), SCREEN), (300.0, 500.0 - 24.0 - 8.0));
    }

    #[test]
    fn a_label_is_drawn_only_when_chosen_or_asked_for() {
        use SuggestionStyle::{Inline, Label};
        let plain = anchor(true, false, true);
        for a in [plain, Anchor { occupied: true, ..plain }, Anchor { estimated: true, ..plain }, Anchor { same_line: true, ..plain }] {
            assert!(!allow_label(Inline, &a), "{a:?}");
            assert!(allow_label(Label, &a), "{a:?}");
            assert!(allow_label(Inline, &Anchor { explicit: true, ..a }), "{a:?}");
        }
    }

    #[test]
    fn a_row_must_be_visible_and_tall_enough_before_other_text() {
        let field = Rect { x: 50.0, y: 100.0, width: 200.0, height: 200.0 };
        let caret = Rect { x: 90.0, y: 150.0, width: 1.0, height: 20.0 };
        assert!(available_row(caret, Some(field), SCREEN, 16.0));
        assert!(!available_row(caret, Some(field), SCREEN, 25.0));
        assert!(!available_row(caret, None, SCREEN, 16.0));
        assert!(!available_row(Rect { y: 290.0, ..caret }, Some(field), SCREEN, 16.0));
    }

    #[test]
    fn a_label_needs_room_outside_the_occupied_field() {
        assert_eq!(suggestion_label(Some(SCREEN), (100.0, 22.0), SCREEN), None);
        let field = Rect { y: 100.0, height: 700.0, ..SCREEN };
        assert_eq!(suggestion_label(Some(field), (100.0, 22.0), SCREEN).unwrap().y, 74.0);
    }

    #[test]
    fn the_toolbar_uses_the_display_with_visible_selected_text() {
        let left = Rect { x: -1440.0, width: 1440.0, ..SCREEN };
        let at = Rect { x: -1450.0, y: 250.0, width: 100.0, height: 20.0 };
        assert_eq!(bar_display(at, [SCREEN, left].into_iter()), Some(1));
        assert_eq!(bar_display(Rect { x: -50.0, width: 0.0, ..at }, [SCREEN, left].into_iter()), Some(1));
        assert_eq!(bar_display(at, [SCREEN].into_iter()), None);
        let wide = Rect { x: -80.0, y: -2.0, width: 200.0, height: 20.0 };
        assert_eq!(bar_display(wide, [left, SCREEN].into_iter()), Some(1));
    }

    #[test]
    fn the_toolbar_fits_the_visible_display_at_the_top_and_right_edges() {
        let screen = Rect { x: -1000.0, y: -100.0, width: 1000.0, height: 800.0 };
        let at = Rect { x: -70.0, y: 640.0, width: 50.0, height: 28.0 };
        assert_eq!(place_bar(Some(at), (200.0, 24.0), screen), (-200.0, 676.0));
        let higher = Rect { y: 641.0, ..at };
        assert_eq!(place_bar(Some(higher), (200.0, 24.0), screen), (-200.0, 609.0));
        let tall = Rect { y: -95.0, height: 790.0, ..at };
        assert_eq!(place_bar(Some(tall), (200.0, 24.0), screen), (-200.0, -100.0));
    }

    #[test]
    fn a_suggestion_too_long_for_its_field_is_cut_after_a_whole_word() {
        let part = |text: &'static str, first, full, max| drawn_part(text, &ghost_lines(text, first, full, max, &ten_a_letter));
        assert_eq!(part(" by adjusting the padding", 130.0, 200.0, 4), " by adjusting the padding");
        assert_eq!(part("adjusting it", 30.0, 200.0, 4), "adjusting it", "wrapped to the next line");
        assert_eq!(part("one two three four", 70.0, 70.0, 2), "one two three");
        assert_eq!(part("one  two", 35.0, 200.0, 1), "one");
        assert_eq!(part("adjusting", 30.0, 200.0, 1), "", "no word fits");
        assert_eq!(part("caf\u{e9} noir", 45.0, 45.0, 1), "caf\u{e9}");
    }

    #[test]
    fn a_toolbar_button_is_its_icon_alone_unless_names_are_asked_for() {
        assert!(!bar_writes_title(true, false, true));
        assert!(bar_writes_title(true, true, true), "names asked for");
        assert!(bar_writes_title(true, false, false), "no icon to stand for it");
        assert!(bar_writes_title(false, false, true), "a result button");
    }

    #[test]
    fn the_toolbar_and_result_buttons_have_icons() {
        for id in ["bar:more", "bar:close", "result:retry", "result:copy", "result:replace"] {
            assert!(bar_symbol(id).is_some(), "{id}");
        }
    }

    #[test]
    fn a_suggestion_is_inline_only_at_an_exact_cursor_on_one_line() {
        use SuggestionStyle::{Inline, Label};
        assert_eq!(ghost_mode(Inline, "world", &anchor(true, false, true)), GhostMode::Inline);
        assert_eq!(ghost_mode(Inline, "world", &anchor(true, true, true)), GhostMode::Label, "a guessed cursor");
        assert_eq!(ghost_mode(Inline, "world", &anchor(false, false, true)), GhostMode::Label);
        assert_eq!(ghost_mode(Label, "world", &anchor(true, false, true)), GhostMode::Label, "the style setting");
        assert_eq!(ghost_mode(Inline, "one\ntwo", &anchor(true, false, true)), GhostMode::Label, "two lines");
    }

    #[test]
    fn a_panel_goes_beside_an_exact_cursor_and_else_beside_the_field() {
        let exact = anchor(true, false, true);
        assert_eq!(beside(&exact), exact.caret);
        let guessed = anchor(true, true, true);
        assert_eq!(beside(&guessed), guessed.frame);
        assert_eq!(beside(&anchor(false, false, true)), anchor(false, false, true).frame);
        assert_eq!(beside(&Anchor::default()), None);
    }

    #[test]
    fn the_fade_is_skipped_when_it_is_zero_or_motion_is_reduced() {
        assert_eq!(fade_seconds(60, false), 0.06);
        assert_eq!(fade_seconds(0, false), 0.0);
        assert_eq!(fade_seconds(60, true), 0.0);
    }

    #[test]
    fn built_in_actions_have_an_icon_and_unknown_ones_have_none() {
        for action in misa_writing::actions::built_in() {
            assert!(bar_symbol(&action.id).is_some(), "{}", action.id);
        }
        assert!(bar_symbol("custom:bullets").is_some());
        assert_eq!(bar_symbol("com.example.addon:shout"), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn every_bar_icon_is_a_symbol_this_macos_has() {
        use objc2_app_kit::NSImage;
        use objc2_foundation::NSString;
        let mut ids: Vec<String> = misa_writing::actions::built_in().into_iter().map(|action| action.id).collect();
        ids.push("custom:bullets".into());
        ids.extend(["bar:more", "bar:close", "result:retry", "result:copy", "result:replace"].map(String::from));
        for id in ids {
            let name = bar_symbol(&id).unwrap();
            let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(name), None);
            assert!(image.is_some(), "{id}: no symbol named {name}");
        }
    }
}
