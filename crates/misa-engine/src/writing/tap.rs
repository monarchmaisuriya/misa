//! Decides, for one key press, whether writing help takes the key or the
//! front app gets it. The key tap calls this while macOS holds the key back,
//! so it reads only the snapshot it is given and waits on nothing.

use misa_a11y::typing::{Held, TapEvent, Verdict};
use misa_writing::keys::{KeyCombo, Mods, RIGHT_COMMAND};
use misa_writing::settings::Keys;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

/// What the service has put at the cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Panel {
    #[default]
    None,
    /// A suggestion, a typo card or an emoji row: the panel keys act on it.
    Showing,
    /// The action toolbar, opened by its shortcut: digits pick an action.
    Bar { count: usize },
    /// An action's result card, with a key for each button it shows.
    Result { replace: bool, retry: bool, copy: bool },
}

/// What the tap may do right now. The service replaces it after every read
/// of the focused field.
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    /// The focused field was read and may be watched. False right after the
    /// focus may have moved, until the new field is read.
    pub watching: bool,
    pub edit: u64,
    pub preview: u64,
    /// Actions on selected text are allowed in this app.
    pub actions: bool,
    /// The focused field is a password field: every key passes untouched.
    pub secure: bool,
    pub panel: Panel,
    pub keys: Keys,
}

impl Snapshot {
    pub fn closed(keys: Keys) -> Self {
        Self { edit: 0, preview: 0, watching: false, actions: false, secure: false, panel: Panel::None, keys }
    }
}

/// What the service does after a key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Signal {
    /// A key went to the app, so the field's text may have changed.
    Typed(u64),
    /// The pointer was released: the selection or the focus may have changed.
    Pointer,
    AcceptWord(u64),
    AcceptAll(u64),
    Dismiss,
    SuggestNow,
    LongerDraft,
    SelectionActions,
    Proofread,
    Toggle,
    PauseApp,
    /// The toolbar action at this place, counted from zero.
    BarPick(usize),
    /// Close the toolbar or the result card.
    CloseCard,
    ResultReplace,
    ResultRetry,
    ResultCopy,
}

const ESCAPE: u16 = 0x35;
const RETURN: u16 = 0x24;
const KEY_R: u16 = 0x0F;
const KEY_C: u16 = 0x08;
/// The key codes of 1 to 9, in that order.
const DIGITS: [u16; 9] = [0x12, 0x13, 0x14, 0x15, 0x17, 0x16, 0x1A, 0x1C, 0x19];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    pub verdict: Verdict,
    pub signal: Option<Signal>,
    /// The focus may have moved: no key is taken until the field is read.
    pub unsettle: bool,
}

impl Decision {
    fn pass(signal: Option<Signal>) -> Self {
        Self { verdict: Verdict::Pass, signal, unsettle: false }
    }

    fn take(signal: Signal) -> Self {
        Self { verdict: Verdict::Swallow, signal: Some(signal), unsettle: false }
    }
}

fn mods(held: Held) -> Mods {
    Mods { control: held.control, option: held.option, shift: held.shift, command: held.command }
}

fn command_signal(name: &str) -> Signal {
    match name {
        "suggest_now" => Signal::SuggestNow,
        "longer_draft" => Signal::LongerDraft,
        "selection_actions" => Signal::SelectionActions,
        "proofread" => Signal::Proofread,
        "toggle" => Signal::Toggle,
        _ => Signal::PauseApp,
    }
}

/// Remembers whether the right Command key went down with nothing else, so
/// that its release can count as a tap.
#[derive(Debug, Default)]
pub struct Tap {
    pub edits: Arc<AtomicU64>,
    pub displayed: Arc<AtomicU64>,
    right_command_alone: bool,
}

impl Tap {
    pub fn decide(&mut self, snapshot: &Snapshot, event: TapEvent) -> Decision {
        match event {
            TapEvent::Modifier { code, held } => {
                let only_command = held.command && !held.control && !held.option && !held.shift;
                if code == RIGHT_COMMAND && only_command {
                    self.right_command_alone = true;
                    return Decision::pass(None);
                }
                let tapped = code == RIGHT_COMMAND && !held.command && self.right_command_alone;
                self.right_command_alone = false;
                if tapped && snapshot.keys.proofread_on_right_command && snapshot.actions {
                    return Decision::pass(Some(Signal::Proofread));
                }
                Decision::pass(None)
            }
            TapEvent::MouseDown => {
                self.right_command_alone = false;
                Decision { verdict: Verdict::Pass, signal: None, unsettle: true }
            }
            TapEvent::MouseUp => Decision::pass(Some(Signal::Pointer)),
            TapEvent::KeyDown { code, held, .. } => {
                self.right_command_alone = false;
                self.key_down(snapshot, code, mods(held))
            }
        }
    }

    fn typed(&self) -> Signal {
        Signal::Typed(self.edits.fetch_add(1, Ordering::Relaxed) + 1)
    }

    fn key_down(&self, snapshot: &Snapshot, code: u16, held: Mods) -> Decision {
        let matches = |combo: KeyCombo| combo.matches(code, held);
        for (name, combo) in snapshot.keys.commands() {
            if !matches(combo) {
                continue;
            }
            let signal = command_signal(name);
            let allowed = match signal {
                // These two change whether help runs, so they work anywhere
                // but a password field, where no key is ever taken.
                Signal::Toggle | Signal::PauseApp => !snapshot.secure,
                Signal::SelectionActions | Signal::Proofread => snapshot.actions,
                _ => snapshot.watching,
            };
            return if allowed { Decision::take(signal) } else { Decision::pass(None) };
        }
        let plain = !(held.control || held.option || held.shift || held.command);
        let only_command = held.command && !(held.control || held.option || held.shift);
        match snapshot.panel {
            _ if snapshot.secure => {}
            Panel::Bar { .. } | Panel::Result { .. } if plain && code == ESCAPE => return Decision::take(Signal::CloseCard),
            Panel::Bar { count } if plain => {
                if let Some(place) = DIGITS.iter().position(|digit| *digit == code).filter(|place| *place < count) {
                    return Decision::take(Signal::BarPick(place));
                }
            }
            Panel::Result { replace: true, .. } if plain && code == RETURN => return Decision::take(Signal::ResultReplace),
            Panel::Result { retry: true, .. } if only_command && code == KEY_R => return Decision::take(Signal::ResultRetry),
            Panel::Result { copy: true, .. } if only_command && code == KEY_C => return Decision::take(Signal::ResultCopy),
            _ => {}
        }
        if snapshot.watching && snapshot.panel == Panel::Showing
            && snapshot.edit == self.edits.load(Ordering::Relaxed)
            && snapshot.preview == self.displayed.load(Ordering::Relaxed)
        {
            let keys = &snapshot.keys;
            if matches(keys.real_tab) {
                return Decision { verdict: Verdict::PassWithoutModifiers, signal: Some(self.typed()), unsettle: false };
            }
            if matches(keys.accept_word) {
                return Decision::take(Signal::AcceptWord(snapshot.preview));
            }
            if matches(keys.accept_all) {
                return Decision::take(Signal::AcceptAll(snapshot.preview));
            }
            if matches(keys.dismiss) {
                return Decision::take(Signal::Dismiss);
            }
        }
        // A key held with Command is a shortcut of the front app, and many
        // of those move the focus (switching apps, tabs or windows).
        Decision { verdict: Verdict::Pass, signal: Some(self.typed()), unsettle: held.command }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TAB: u16 = 0x30;
    const GRAVE: u16 = 0x32;
    const KEY_A: u16 = 0x00;

    fn snapshot(panel: Panel) -> Snapshot {
        Snapshot { edit: 0, preview: 0, watching: true, actions: true, secure: false, panel, keys: Keys::default() }
    }

    fn key(code: u16, held: Held) -> TapEvent {
        TapEvent::KeyDown { code, held, repeat: false }
    }

    fn none() -> Held {
        Held::default()
    }

    #[test]
    fn tab_goes_to_the_app_when_nothing_is_showing() {
        let decision = Tap::default().decide(&snapshot(Panel::None), key(TAB, none()));
        assert_eq!(decision.verdict, Verdict::Pass);
        assert_eq!(decision.signal, Some(Signal::Typed(1)));
    }

    #[test]
    fn panel_keys_are_taken_only_while_a_panel_shows() {
        let showing = snapshot(Panel::Showing);
        let mut tap = Tap::default();
        assert_eq!(tap.decide(&showing, key(TAB, none())), Decision::take(Signal::AcceptWord(0)));
        assert_eq!(tap.decide(&showing, key(GRAVE, none())), Decision::take(Signal::AcceptAll(0)));
        assert_eq!(tap.decide(&showing, key(ESCAPE, none())), Decision::take(Signal::Dismiss));
        assert_eq!(tap.decide(&snapshot(Panel::None), key(ESCAPE, none())).verdict, Verdict::Pass);
    }

    #[test]
    fn typing_disarms_a_suggestion_even_if_a_late_reply_republishes_it() {
        let mut tap = Tap::default();
        let old = snapshot(Panel::Showing);
        assert_eq!(tap.decide(&old, key(KEY_A, none())).verdict, Verdict::Pass);
        assert_eq!(tap.decide(&old, key(TAB, none())).verdict, Verdict::Pass);
        let fresh = Snapshot { edit: 2, preview: 3, ..old };
        tap.displayed.store(3, Ordering::Relaxed);
        assert_eq!(tap.decide(&fresh, key(TAB, none())).signal, Some(Signal::AcceptWord(3)));
    }

    #[test]
    fn a_late_partial_cannot_arm_the_next_reply_on_the_same_edit() {
        let mut tap = Tap::default();
        let partial = snapshot(Panel::Showing);
        let queued = tap.decide(&partial, key(TAB, none()));
        assert_eq!(queued.signal, Some(Signal::AcceptWord(0)));
        let final_reply = Snapshot { preview: 1, ..partial };
        tap.displayed.store(0, Ordering::Relaxed);
        assert_eq!(tap.decide(&final_reply, key(GRAVE, none())).verdict, Verdict::Pass);
    }

    #[test]
    fn the_editor_keeps_tab_until_the_current_suggestion_is_visible() {
        let mut tap = Tap::default();
        tap.displayed.store(u64::MAX, Ordering::Relaxed);
        assert_eq!(tap.decide(&snapshot(Panel::Showing), key(TAB, none())).verdict, Verdict::Pass);
    }

    #[test]
    fn the_toolbar_takes_escape_and_the_digits_of_its_actions() {
        let bar = snapshot(Panel::Bar { count: 2 });
        let mut tap = Tap::default();
        assert_eq!(tap.decide(&bar, key(DIGITS[0], none())), Decision::take(Signal::BarPick(0)));
        assert_eq!(tap.decide(&bar, key(DIGITS[1], none())), Decision::take(Signal::BarPick(1)));
        assert_eq!(tap.decide(&bar, key(DIGITS[2], none())).verdict, Verdict::Pass);
        assert_eq!(tap.decide(&bar, key(DIGITS[0], Held { shift: true, ..none() })).verdict, Verdict::Pass);
        assert_eq!(tap.decide(&bar, key(ESCAPE, none())), Decision::take(Signal::CloseCard));
        assert_eq!(tap.decide(&bar, key(KEY_A, none())).verdict, Verdict::Pass);
    }

    #[test]
    fn a_result_card_takes_its_keys_only_once_the_result_is_ready() {
        let command = Held { command: true, ..none() };
        let ready = snapshot(Panel::Result { replace: true, retry: true, copy: true });
        let mut tap = Tap::default();
        assert_eq!(tap.decide(&ready, key(RETURN, none())), Decision::take(Signal::ResultReplace));
        assert_eq!(tap.decide(&ready, key(KEY_R, command)), Decision::take(Signal::ResultRetry));
        assert_eq!(tap.decide(&ready, key(KEY_C, command)), Decision::take(Signal::ResultCopy));
        assert_eq!(tap.decide(&ready, key(ESCAPE, none())), Decision::take(Signal::CloseCard));
        let failed = snapshot(Panel::Result { replace: false, retry: true, copy: false });
        assert_eq!(tap.decide(&failed, key(KEY_R, command)), Decision::take(Signal::ResultRetry));
        assert_eq!(tap.decide(&failed, key(RETURN, none())).verdict, Verdict::Pass);
        assert_eq!(tap.decide(&failed, key(KEY_C, command)).verdict, Verdict::Pass);
        let working = snapshot(Panel::Result { replace: false, retry: false, copy: false });
        assert_eq!(tap.decide(&working, key(RETURN, none())).verdict, Verdict::Pass);
        assert_eq!(tap.decide(&working, key(KEY_C, command)).verdict, Verdict::Pass);
        assert_eq!(tap.decide(&working, key(ESCAPE, none())), Decision::take(Signal::CloseCard));
    }

    #[test]
    fn a_password_field_keeps_every_card_key() {
        let mut secure = snapshot(Panel::Bar { count: 3 });
        secure.secure = true;
        assert_eq!(Tap::default().decide(&secure, key(ESCAPE, none())).verdict, Verdict::Pass);
        assert_eq!(Tap::default().decide(&secure, key(DIGITS[0], none())).verdict, Verdict::Pass);
    }

    #[test]
    fn the_real_tab_key_reaches_the_app_without_its_modifier() {
        let held = Held { option: true, ..none() };
        let decision = Tap::default().decide(&snapshot(Panel::Showing), key(TAB, held));
        assert_eq!(decision.verdict, Verdict::PassWithoutModifiers);
    }

    #[test]
    fn no_key_is_taken_before_the_field_is_read() {
        let mut unread = snapshot(Panel::Showing);
        unread.watching = false;
        let mut tap = Tap::default();
        assert_eq!(tap.decide(&unread, key(TAB, none())).verdict, Verdict::Pass);
        let suggest_now = Held { control: true, ..none() };
        assert_eq!(tap.decide(&unread, key(GRAVE, suggest_now)).verdict, Verdict::Pass);
    }

    #[test]
    fn toggle_and_pause_work_where_help_is_not_allowed() {
        let mut closed = Snapshot::closed(Keys::default());
        closed.panel = Panel::None;
        let toggle = Held { control: true, option: true, ..none() };
        assert_eq!(Tap::default().decide(&closed, key(GRAVE, toggle)), Decision::take(Signal::Toggle));
        let pause = Held { control: true, option: true, command: true, ..none() };
        assert_eq!(Tap::default().decide(&closed, key(GRAVE, pause)), Decision::take(Signal::PauseApp));
    }

    #[test]
    fn every_key_passes_in_a_password_field() {
        let mut secure = Snapshot::closed(Keys::default());
        secure.secure = true;
        let toggle = Held { control: true, option: true, ..none() };
        assert_eq!(Tap::default().decide(&secure, key(GRAVE, toggle)), Decision::pass(None));
        let pause = Held { control: true, option: true, command: true, ..none() };
        assert_eq!(Tap::default().decide(&secure, key(GRAVE, pause)), Decision::pass(None));
    }

    #[test]
    fn selection_keys_pass_where_actions_are_not_allowed() {
        let mut no_actions = snapshot(Panel::None);
        no_actions.actions = false;
        let held = Held { option: true, shift: true, ..none() };
        assert_eq!(Tap::default().decide(&no_actions, key(GRAVE, held)).verdict, Verdict::Pass);
        assert_eq!(Tap::default().decide(&snapshot(Panel::None), key(GRAVE, held)), Decision::take(Signal::SelectionActions));
    }

    #[test]
    fn a_command_shortcut_and_a_click_unsettle_the_field() {
        let held = Held { command: true, ..none() };
        let mut tap = Tap::default();
        assert!(tap.decide(&snapshot(Panel::Showing), key(TAB, held)).unsettle);
        assert!(tap.decide(&snapshot(Panel::Showing), TapEvent::MouseDown).unsettle);
        assert!(!tap.decide(&snapshot(Panel::Showing), key(KEY_A, none())).unsettle);
    }

    fn right_command(down: bool) -> TapEvent {
        TapEvent::Modifier { code: RIGHT_COMMAND, held: Held { command: down, ..none() } }
    }

    #[test]
    fn right_command_tapped_alone_proofreads_only_when_switched_on() {
        let mut on = snapshot(Panel::None);
        on.keys.proofread_on_right_command = true;
        let mut tap = Tap::default();
        assert_eq!(tap.decide(&on, right_command(true)).signal, None);
        assert_eq!(tap.decide(&on, right_command(false)).signal, Some(Signal::Proofread));

        let off = snapshot(Panel::None);
        tap.decide(&off, right_command(true));
        assert_eq!(tap.decide(&off, right_command(false)).signal, None);
    }

    #[test]
    fn right_command_held_with_a_key_is_not_a_tap() {
        let mut on = snapshot(Panel::None);
        on.keys.proofread_on_right_command = true;
        let mut tap = Tap::default();
        tap.decide(&on, right_command(true));
        tap.decide(&on, key(KEY_A, Held { command: true, ..none() }));
        assert_eq!(tap.decide(&on, right_command(false)).signal, None);
    }
}
