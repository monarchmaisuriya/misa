//! The small panel writing help draws at the cursor: a suggestion, a typo
//! card, an emoji row, a notice, or a bar of buttons beside a selection.
//! The panel never takes the keyboard from the app being typed in.
//!
//! AppKit runs on the main thread only, so every call here hands its work
//! to the main queue. That queue is served only while the menu bar runs.

use misa_a11y::typing::ScreenRect;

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
    /// `dim` draws the text in the lighter colour used for a suggestion.
    Text { text: String, dim: bool },
    /// Buttons as (action id, title). A press sends the id to the service.
    Bar { items: Vec<(String, String)> },
}

const GAP: f64 = 3.0;

/// Turns a rectangle measured from the top-left of the main display into
/// AppKit's bottom-left space.
pub fn to_appkit(rect: ScreenRect, main_display_height: f64) -> Rect {
    Rect { x: rect.x, y: main_display_height - rect.y - rect.height, width: rect.width, height: rect.height }
}

/// Where the panel's bottom-left corner goes: just under the cursor, above
/// it when there is no room below, and never off the screen's sides. With no
/// cursor place it sits low in the middle of the screen.
pub fn place(caret: Option<Rect>, size: (f64, f64), screen: Rect) -> (f64, f64) {
    let (width, height) = size;
    let Some(caret) = caret else {
        return (screen.x + (screen.width - width) / 2.0, screen.y + screen.height * 0.15);
    };
    let below = caret.y - height - GAP;
    let y = if below >= screen.y { below } else { caret.y + caret.height + GAP };
    let furthest_right = (screen.x + screen.width - width).max(screen.x);
    (caret.x.clamp(screen.x, furthest_right), y)
}

#[cfg(target_os = "macos")]
pub use macos::{correction, hide, show};

#[cfg(not(target_os = "macos"))]
mod other {
    use super::*;
    pub fn show(_view: View, _caret: Option<ScreenRect>, _presses: std::sync::mpsc::Sender<String>) {}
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
        NSBackingStoreType, NSButton, NSColor, NSControl, NSControlSize, NSFont, NSPanel, NSPopUpMenuWindowLevel, NSScreen,
        NSSpellChecker, NSTextField, NSView, NSWindowCollectionBehavior, NSWindowStyleMask,
    };
    use objc2_foundation::{MainThreadMarker, NSObject, NSPoint, NSRect, NSSize, NSString};
    use std::cell::RefCell;
    use std::sync::mpsc::{self, Sender};
    use std::time::Duration;

    const PAD_X: f64 = 8.0;
    const PAD_Y: f64 = 4.0;
    const MAX_TEXT_WIDTH: f64 = 460.0;
    const FONT_SIZE: f64 = 13.0;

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
        panel.setHasShadow(true);
        panel.setBackgroundColor(Some(&NSColor::windowBackgroundColor()));
        panel.setCollectionBehavior(NSWindowCollectionBehavior::CanJoinAllSpaces | NSWindowCollectionBehavior::FullScreenAuxiliary);
        // SAFETY: the panel is kept in PARTS for the life of the program, so
        // it must not free itself when ordered out.
        unsafe { panel.setReleasedWhenClosed(false) };
        Parts { panel, target: BarTarget::new(mtm), views: Vec::new() }
    }

    /// Builds the views for `view` and returns the panel's size.
    fn fill(parts: &mut Parts, view: &View, presses: Sender<String>, mtm: MainThreadMarker) -> (f64, f64) {
        for old in parts.views.drain(..) {
            old.removeFromSuperview();
        }
        let Some(content) = parts.panel.contentView() else {
            return (0.0, 0.0);
        };
        let font = NSFont::systemFontOfSize(FONT_SIZE);
        match view {
            View::Text { text, dim } => {
                let label = NSTextField::labelWithString(&NSString::from_str(text), mtm);
                label.setFont(Some(&font));
                let colour = if *dim { NSColor::secondaryLabelColor() } else { NSColor::labelColor() };
                label.setTextColor(Some(&colour));
                label.setMaximumNumberOfLines(6);
                label.setPreferredMaxLayoutWidth(MAX_TEXT_WIDTH);
                let size = label.sizeThatFits(NSSize::new(MAX_TEXT_WIDTH, 400.0));
                label.setFrame(NSRect::new(NSPoint::new(PAD_X, PAD_Y), size));
                content.addSubview(&label);
                parts.views.push(Retained::into_super(Retained::into_super(label)));
                parts.panel.setIgnoresMouseEvents(true);
                (size.width + PAD_X * 2.0, size.height + PAD_Y * 2.0)
            }
            View::Bar { items } => {
                *parts.target.ivars().ids.borrow_mut() = items.iter().map(|(id, _)| id.clone()).collect();
                *parts.target.ivars().presses.borrow_mut() = Some(presses);
                let target: &AnyObject = &parts.target;
                let mut x = PAD_X;
                let mut tallest: f64 = 0.0;
                for (index, (_, title)) in items.iter().enumerate() {
                    // SAFETY: `pressed:` is defined on BarTarget above and
                    // takes the sending control.
                    let button = unsafe {
                        NSButton::buttonWithTitle_target_action(&NSString::from_str(title), Some(target), Some(sel!(pressed:)), mtm)
                    };
                    button.setTag(index as isize);
                    button.setControlSize(NSControlSize::Small);
                    button.setFont(Some(&font));
                    button.sizeToFit();
                    let size = button.frame().size;
                    button.setFrameOrigin(NSPoint::new(x, PAD_Y));
                    x += size.width + GAP;
                    tallest = tallest.max(size.height);
                    content.addSubview(&button);
                    parts.views.push(Retained::into_super(Retained::into_super(button)));
                }
                parts.panel.setIgnoresMouseEvents(false);
                (x - GAP + PAD_X, tallest + PAD_Y * 2.0)
            }
        }
    }

    fn rect_of(frame: NSRect) -> Rect {
        Rect { x: frame.origin.x, y: frame.origin.y, width: frame.size.width, height: frame.size.height }
    }

    fn show_on_main(view: View, caret: Option<ScreenRect>, presses: Sender<String>) {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let screens = NSScreen::screens(mtm);
        // The first screen is the main display, whose height turns top-left
        // coordinates into AppKit's.
        let Some(main_display) = screens.firstObject() else {
            return;
        };
        let caret = caret.map(|rect| to_appkit(rect, main_display.frame().size.height));
        let holds = |screen: &Rect, at: &Rect| {
            at.x >= screen.x && at.x < screen.x + screen.width && at.y >= screen.y && at.y < screen.y + screen.height
        };
        let screen = caret
            .and_then(|at| screens.iter().map(|screen| rect_of(screen.frame())).find(|screen| holds(screen, &at)))
            .unwrap_or_else(|| rect_of(main_display.frame()));

        PARTS.with(|slot| {
            let mut slot = slot.borrow_mut();
            let parts = slot.get_or_insert_with(|| new_parts(mtm));
            let size = fill(parts, &view, presses, mtm);
            if size.0 <= 0.0 {
                parts.panel.orderOut(None);
                return;
            }
            let (x, y) = place(caret, size, screen);
            parts.panel.setFrame_display(NSRect::new(NSPoint::new(x, y), NSSize::new(size.0, size.1)), true);
            parts.panel.orderFrontRegardless();
        });
    }

    /// Shows `view` at the cursor. A button press sends its action id on
    /// `presses`.
    pub fn show(view: View, caret: Option<ScreenRect>, presses: Sender<String>) {
        DispatchQueue::main().exec_async(move || show_on_main(view, caret, presses));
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
}
