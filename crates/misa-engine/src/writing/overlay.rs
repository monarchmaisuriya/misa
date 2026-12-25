//! What writing help draws at the cursor: a suggestion as faint text that
//! continues the line, a typo card, an emoji row, a notice, or a bar of
//! buttons beside a selection. The panel never takes the keyboard from the
//! app being typed in.
//!
//! AppKit runs on the main thread only, so every call here hands its work
//! to the main queue. That queue is served only while the menu bar runs.

use misa_a11y::typing::ScreenRect;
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
    /// drawn after the text; `None` draws no key.
    Suggestion { text: String, accept_key: Option<String> },
    /// A card or a notice.
    Text { text: String },
    /// Buttons as (action id, title). A press sends the id to the service.
    Bar { items: Vec<(String, String)> },
}

/// Where the focused field and its cursor are, measured from the top-left
/// of the main display.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Anchor {
    pub caret: Option<ScreenRect>,
    /// `caret` is a guess from the field's frame.
    pub estimated: bool,
    pub frame: Option<ScreenRect>,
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
/// cursor is not a place to draw text over the app.
pub fn ghost_mode(style: SuggestionStyle, text: &str, anchor: &Anchor) -> GhostMode {
    let exact = anchor.caret.is_some() && !anchor.estimated;
    if style == SuggestionStyle::Inline && exact && !text.contains(['\n', '\r']) {
        GhostMode::Inline
    } else {
        GhostMode::Label
    }
}

/// The suggestion's text size in points: `fixed` when it is set, and else
/// a share of the cursor's height, which is the app's line height.
pub fn ghost_font_size(caret_height: f64, fixed: u32) -> f64 {
    if fixed != 0 {
        return f64::from(fixed);
    }
    (caret_height * 0.78).clamp(9.0, 40.0)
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

/// How long the fade-in runs, in seconds. 0 means none.
pub fn fade_seconds(fade_ms: u64, reduce_motion: bool) -> f64 {
    if reduce_motion {
        0.0
    } else {
        fade_ms as f64 / 1_000.0
    }
}

/// The SF Symbol drawn beside an action's title on the bar.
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
        id if id.starts_with("case_") => "textformat",
        id if id.starts_with("custom:") => "wand.and.stars",
        _ => return None,
    })
}

#[cfg(target_os = "macos")]
pub use macos::{correction, hide, show};

#[cfg(not(target_os = "macos"))]
mod other {
    use super::*;
    pub fn show(_view: View, _anchor: Anchor, _look: Appearance, _presses: std::sync::mpsc::Sender<String>) {}
    pub fn hide() {}
    pub fn correction(_word: String, _wait: std::time::Duration) -> Option<String> {
        None
    }
}
#[cfg(not(target_os = "macos"))]
pub use other::{correction, hide, show};

#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use dispatch2::DispatchQueue;
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{define_class, msg_send, sel, DefinedClass, MainThreadOnly};
    use objc2_app_kit::{
        NSAnimatablePropertyContainer, NSAnimationContext, NSBackingStoreType, NSBox, NSBoxType, NSButton, NSCellImagePosition,
        NSColor, NSControl, NSControlSize, NSFont, NSImage, NSPanel, NSPopUpMenuWindowLevel, NSScreen, NSSpellChecker,
        NSTextField, NSTitlePosition, NSView, NSWindowCollectionBehavior, NSWindowStyleMask, NSWorkspace,
    };
    use objc2_foundation::{MainThreadMarker, NSObject, NSPoint, NSRect, NSSize, NSString};
    use std::cell::RefCell;
    use std::sync::mpsc::{self, Sender};
    use std::time::Duration;

    /// Every card, notice, bar and label shares one corner radius.
    const RADIUS: f64 = 6.0;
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
        /// A plain filled shape, for a suggestion that is not inline.
        Label,
        /// A bordered, shadowed shape, for cards, notices and the bar.
        Panel,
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

    fn new_parts(mtm: MainThreadMarker) -> Parts {
        let style = NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel;
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(10.0, 10.0));
        let panel =
            NSPanel::initWithContentRect_styleMask_backing_defer(NSPanel::alloc(mtm), frame, style, NSBackingStoreType::Buffered, false);
        panel.setFloatingPanel(true);
        panel.setBecomesKeyOnlyIfNeeded(true);
        panel.setHidesOnDeactivate(false);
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
            Backdrop::Label => rounded_box(RADIUS, &NSColor::textBackgroundColor(), None, mtm),
            Backdrop::Panel => rounded_box(RADIUS, &NSColor::windowBackgroundColor(), Some(&NSColor::separatorColor()), mtm),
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
        font_size: f64,
        colour: &NSColor,
        at: (f64, f64),
        inline: bool,
        mtm: MainThreadMarker,
    ) -> (f64, f64) {
        let words = label(text, &NSFont::systemFontOfSize(font_size), colour, mtm);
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
            let key = label(name, &NSFont::systemFontOfSize((font_size * 0.72).max(8.0)), colour, mtm);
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

    /// Adds the bar's buttons from `at` rightwards and returns their size.
    fn add_bar(
        parts: &mut Parts,
        content: &NSView,
        items: &[(String, String)],
        icons: bool,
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
            // A symbol this macOS does not have leaves the title alone.
            let symbol = bar_symbol(id).filter(|_| icons).and_then(|name| {
                NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(name), None)
            });
            if let Some(symbol) = symbol {
                button.setImage(Some(&symbol));
                button.setImagePosition(NSCellImagePosition::ImageLeading);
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

    fn rect_of(frame: NSRect) -> Rect {
        Rect { x: frame.origin.x, y: frame.origin.y, width: frame.size.width, height: frame.size.height }
    }

    fn show_on_main(view: View, anchor: Anchor, look: Appearance, presses: Sender<String>) {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let screens = NSScreen::screens(mtm);
        // The first screen is the main display, whose height turns top-left
        // coordinates into AppKit's.
        let Some(main_display) = screens.firstObject() else {
            return;
        };
        let display_height = main_display.frame().size.height;
        let caret = anchor.caret.map(|rect| to_appkit(rect, display_height));
        let beside = beside(&anchor).map(|rect| to_appkit(rect, display_height));
        let holds = |screen: &Rect, at: &Rect| {
            at.x >= screen.x && at.x < screen.x + screen.width && at.y >= screen.y && at.y < screen.y + screen.height
        };
        let screen = caret
            .or(beside)
            .and_then(|at| screens.iter().map(|screen| rect_of(screen.frame())).find(|screen| holds(screen, &at)))
            .unwrap_or_else(|| rect_of(main_display.frame()));

        PARTS.with(|slot| {
            let mut slot = slot.borrow_mut();
            let parts = slot.get_or_insert_with(|| new_parts(mtm));
            for old in parts.views.drain(..) {
                old.removeFromSuperview();
            }
            let Some(content) = parts.panel.contentView() else {
                return;
            };
            let ghost_colour = NSColor::labelColor().colorWithAlphaComponent(look.opacity);
            let ghost_size = ghost_font_size(caret.map_or(FONT_SIZE / 0.78, |caret| caret.height), look.text_size);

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
                View::Suggestion { text, accept_key } => match (ghost_mode(look.style, text, &anchor), caret) {
                    (GhostMode::Inline, Some(caret)) => {
                        let size =
                            add_text(parts, &content, text, accept_key.as_deref(), ghost_size, &ghost_colour, (0.0, 0.0), true, mtm);
                        (Backdrop::Clear, inline_frame(caret, size, screen))
                    }
                    _ => {
                        let pad = (LABEL_PAD_X, LABEL_PAD_Y);
                        let size = padded(parts, Backdrop::Label, pad, &mut |parts| {
                            add_text(parts, &content, text, accept_key.as_deref(), ghost_size, &ghost_colour, pad, false, mtm)
                        });
                        let (x, y) = place_label(beside, size, screen);
                        (Backdrop::Label, Some(Rect { x, y, width: size.0, height: size.1 }))
                    }
                },
                View::Text { text } => {
                    let size = padded(parts, Backdrop::Panel, (PAD_X, PAD_Y), &mut |parts| {
                        add_text(parts, &content, text, None, FONT_SIZE, &NSColor::labelColor(), (PAD_X, PAD_Y), false, mtm)
                    });
                    let (x, y) = place(beside, size, screen);
                    (Backdrop::Panel, Some(Rect { x, y, width: size.0, height: size.1 }))
                }
                View::Bar { items } => {
                    let size = padded(parts, Backdrop::Panel, (PAD_X, PAD_Y), &mut |parts| {
                        add_bar(parts, &content, items, look.bar_icons, presses.clone(), (PAD_X, PAD_Y), mtm)
                    });
                    let (x, y) = place(beside, size, screen);
                    (Backdrop::Panel, Some(Rect { x, y, width: size.0, height: size.1 }))
                }
            };
            let Some(frame) = frame.filter(|frame| frame.width > 0.0 && frame.height > 0.0) else {
                parts.panel.orderOut(None);
                return;
            };
            parts.panel.setIgnoresMouseEvents(!matches!(view, View::Bar { .. }));
            parts.panel.setHasShadow(backdrop == Backdrop::Panel);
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
                return;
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
        });
    }

    /// Shows `view` at the cursor or beside the field. A button press sends
    /// its action id on `presses`.
    pub fn show(view: View, anchor: Anchor, look: Appearance, presses: Sender<String>) {
        DispatchQueue::main().exec_async(move || show_on_main(view, anchor, look, presses));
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
        assert!((ghost_font_size(20.0, 0) - 15.6).abs() < 1e-9);
        assert_eq!(ghost_font_size(4.0, 0), 9.0, "never smaller than 9");
        assert_eq!(ghost_font_size(300.0, 0), 40.0, "never larger than 40");
        assert_eq!(ghost_font_size(20.0, 14), 14.0);
    }

    #[test]
    fn inline_text_starts_at_the_cursor_and_is_centred_on_its_line() {
        let frame = inline_frame(CARET, (120.0, 16.0), SCREEN).unwrap();
        assert_eq!(frame, Rect { x: 300.0, y: 502.0, width: 120.0, height: 16.0 });
        let taller = inline_frame(CARET, (120.0, 24.0), SCREEN).unwrap();
        assert_eq!(taller.y, 498.0);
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
        for id in ids {
            let name = bar_symbol(&id).unwrap();
            let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(name), None);
            assert!(image.is_some(), "{id}: no symbol named {name}");
        }
    }
}
