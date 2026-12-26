//! One control that records a key combination: press it, then press the keys.
//! The text it gives is the text `misa_writing::keys::KeyCombo` reads.

use dioxus::prelude::*;
use misa_writing::keys::{KeyCombo, Mods};

/// Keys whose name in a key press differs from their name in a combination.
const NAMED: &[(&str, &str)] = &[
    ("Equal", "Equal"),
    ("Minus", "Minus"),
    ("BracketRight", "RightBracket"),
    ("BracketLeft", "LeftBracket"),
    ("Enter", "Return"),
    ("Quote", "Quote"),
    ("Semicolon", "Semicolon"),
    ("Backslash", "Backslash"),
    ("Comma", "Comma"),
    ("Slash", "Slash"),
    ("Period", "Period"),
    ("Tab", "Tab"),
    ("Space", "Space"),
    ("Backquote", "Grave"),
    ("Backspace", "Delete"),
    ("Escape", "Escape"),
    ("ArrowLeft", "Left"),
    ("ArrowRight", "Right"),
    ("ArrowDown", "Down"),
    ("ArrowUp", "Up"),
];

const MODIFIERS: [(&str, &str); 4] = [("Control", "⌃"), ("Option", "⌥"), ("Shift", "⇧"), ("Command", "⌘")];

/// The name a combination uses for the key a press reports, by the key's place
/// on the keyboard. None for a modifier or a key no combination can use.
fn key_name<'a>(code: &'a str) -> Option<&'a str> {
    let one = |rest: &'a str, fits: fn(&u8) -> bool| (rest.len() == 1 && fits(&rest.as_bytes()[0])).then_some(rest);
    if let Some(letter) = code.strip_prefix("Key") {
        return one(letter, u8::is_ascii_uppercase);
    }
    if let Some(digit) = code.strip_prefix("Digit") {
        return one(digit, u8::is_ascii_digit);
    }
    if code.strip_prefix('F').and_then(|number| number.parse::<u8>().ok()).is_some_and(|number| (1..=12).contains(&number)) {
        return Some(code);
    }
    NAMED.iter().find(|(known, _)| *known == code).map(|(_, name)| *name)
}

/// What one key press means to a recorder that is listening.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Heard {
    /// The combination, in the one spelling Misa saves.
    Key(String),
    /// Only modifiers are down so far.
    Waiting,
    Cancelled,
    Refused(&'static str),
}

pub const NEEDS_MODIFIER: &str = "Add Control, Option or Command, so the key does not fire while you type.";

/// How to leave the recorder with the keyboard, as its hint says it.
pub fn cancel_hint(needs_modifier: bool) -> &'static str {
    if needs_modifier { "Esc cancels" } else { "⌘. cancels" }
}

/// Reads one key press. Command with Period always cancels. A global shortcut
/// needs Control, Option or Command, and Escape alone cancels it too; a key
/// that may stand alone can be Escape itself.
pub fn hear(code: &str, mods: Mods, needs_modifier: bool) -> Heard {
    let Some(name) = key_name(code) else { return Heard::Waiting };
    if name == "Period" && mods == (Mods { command: true, ..Mods::default() }) {
        return Heard::Cancelled;
    }
    if needs_modifier && !mods.any_command_modifier() {
        return if name == "Escape" && !mods.shift { Heard::Cancelled } else { Heard::Refused(NEEDS_MODIFIER) };
    }
    let held = [mods.control, mods.option, mods.shift, mods.command];
    let mut text: String = MODIFIERS.iter().zip(held).filter(|(_, held)| *held).map(|((modifier, _), _)| format!("{modifier}+")).collect();
    text.push_str(name);
    Heard::Key(text)
}

/// The caps drawn for a saved key: a sign for each modifier, then the key.
/// Empty for `off`; text that is no combination is drawn as it is.
pub fn keycaps(saved: &str) -> Vec<String> {
    if saved.eq_ignore_ascii_case("off") {
        return Vec::new();
    }
    let Ok(key) = KeyCombo::parse(saved) else { return vec![saved.to_string()] };
    key.to_string()
        .split('+')
        .map(|part| {
            let sign = MODIFIERS.iter().find(|(modifier, _)| *modifier == part).map(|(_, sign)| *sign);
            sign.unwrap_or(match part {
                "Left" => "←",
                "Right" => "→",
                "Up" => "↑",
                "Down" => "↓",
                name => name,
            })
            .to_string()
        })
        .collect()
}

/// A button that shows `saved` as caps. Pressed, it listens for the next
/// combination and gives it to `on_key`; pressing elsewhere stops it. With
/// `allow_off`, a second button gives `off`.
#[component]
pub fn KeyRecorder(
    id: String,
    label: String,
    saved: String,
    needs_modifier: bool,
    #[props(default)] allow_off: bool,
    #[props(default)] disabled: bool,
    on_key: EventHandler<String>,
) -> Element {
    // None while not listening; then the last thing heard.
    let mut heard = use_signal(|| None::<Heard>);
    let mut button = use_signal(|| None::<std::rc::Rc<MountedData>>);
    let caps = keycaps(&saved);
    let off = caps.is_empty();
    let listening = heard.read().is_some();
    rsx! {
        div { class: "flex min-w-0 max-w-full items-center gap-1.5",
            button {
                id: "{id}",
                r#type: "button",
                class: "{crate::parts::TOGGLE} min-w-24 data-[listening=true]:h-auto data-[listening=true]:min-h-8 data-[listening=true]:whitespace-normal data-[listening=true]:border-ring data-[listening=true]:ring-[3px] data-[listening=true]:ring-ring",
                disabled,
                "aria-label": if off { format!("{label}: off. Press to record a key.") } else { format!("{label}: {saved}. Press to record another key.") },
                "data-listening": listening,
                onmounted: move |event| button.set(Some(event.data())),
                onclick: move |_| {
                    heard.set((!listening).then_some(Heard::Waiting));
                    // A click alone does not move the keyboard to a button in this window.
                    if let Some(button) = button() {
                        spawn(async move {
                            let _ = button.set_focus(true).await;
                        });
                    }
                },
                onblur: move |_| heard.set(None),
                onkeydown: move |event| {
                    if !listening {
                        return;
                    }
                    event.prevent_default();
                    event.stop_propagation();
                    let held = event.modifiers();
                    let mods = Mods {
                        control: held.contains(Modifiers::CONTROL),
                        option: held.contains(Modifiers::ALT),
                        shift: held.contains(Modifiers::SHIFT),
                        command: held.contains(Modifiers::META),
                    };
                    match hear(&event.code().to_string(), mods, needs_modifier) {
                        Heard::Key(key) => {
                            heard.set(None);
                            on_key.call(key);
                        }
                        Heard::Cancelled => heard.set(None),
                        other => heard.set(Some(other)),
                    }
                },
                match heard() {
                    Some(Heard::Refused(why)) => rsx! {
                        icons::TriangleAlert {}
                        span { role: "status", class: "animate-enter-fade font-normal", "{why}" }
                    },
                    Some(_) => rsx! {
                        icons::Keyboard {}
                        span { class: "animate-enter-fade font-normal text-muted-foreground", "Press the new key ({cancel_hint(needs_modifier)})" }
                    },
                    None if off => rsx! {
                        icons::Keyboard {}
                        "Off"
                    },
                    None => rsx! {
                        for cap in caps {
                            kbd { class: "rounded-sm border bg-muted px-1.5 py-0.5 font-mono text-xs leading-none", "{cap}" }
                        }
                    },
                }
            }
            if allow_off && !off && !disabled {
                button {
                    id: "{id}:off",
                    r#type: "button",
                    class: "{crate::parts::TOGGLE}",
                    "aria-label": "Switch {label} off",
                    title: "Switch off",
                    onclick: move |_| on_key.call("off".into()),
                    icons::X {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn codes() -> Vec<String> {
        let letters = ('A'..='Z').map(|letter| format!("Key{letter}"));
        let digits = (0..=9).map(|digit| format!("Digit{digit}"));
        let function = (1..=12).map(|number| format!("F{number}"));
        letters.chain(digits).chain(function).chain(NAMED.iter().map(|(code, _)| code.to_string())).collect()
    }

    #[test]
    fn every_key_the_recorder_can_give_is_one_misa_reads_and_none_is_missing() {
        let all = Mods { control: true, option: true, shift: true, command: true };
        let mut given = Vec::new();
        for code in codes() {
            for mods in [all, Mods { option: true, ..Mods::default() }, Mods::default()] {
                let Heard::Key(text) = hear(&code, mods, false) else { panic!("{code} gives no key") };
                let read = KeyCombo::parse(&text).unwrap_or_else(|problem| panic!("{code}: {problem}"));
                assert_eq!(read.mods, mods, "{text}");
                assert_eq!(read.to_string(), text, "{code} is not in the spelling Misa saves");
            }
            given.push(key_name(&code).unwrap().to_string());
        }
        let mut known: Vec<String> = misa_writing::keys::key_names().map(str::to_string).collect();
        given.sort();
        known.sort();
        assert_eq!(given, known);
        for other in ["ShiftLeft", "MetaRight", "F13", "KeyÅ", "Digit10", "NumpadEnter", ""] {
            assert_eq!(hear(other, all, false), Heard::Waiting, "{other}");
        }
    }

    #[test]
    fn a_global_shortcut_needs_a_modifier_and_escape_alone_cancels_it() {
        let none = Mods::default();
        let shift = Mods { shift: true, ..none };
        let control = Mods { control: true, ..none };
        assert_eq!(hear("KeyK", none, true), Heard::Refused(NEEDS_MODIFIER));
        assert_eq!(hear("KeyK", shift, true), Heard::Refused(NEEDS_MODIFIER));
        assert_eq!(hear("KeyK", control, true), Heard::Key("Control+K".into()));
        assert_eq!(hear("Escape", none, true), Heard::Cancelled);
        assert_eq!(hear("Escape", control, true), Heard::Key("Control+Escape".into()));
        // Command with Period leaves either kind of recorder; no other Period does.
        let command = Mods { command: true, ..none };
        assert_eq!(hear("Period", command, true), Heard::Cancelled);
        assert_eq!(hear("Period", command, false), Heard::Cancelled);
        assert_eq!(hear("Period", Mods { shift: true, ..command }, false), Heard::Key("Shift+Command+Period".into()));
        assert_eq!(hear("Period", none, false), Heard::Key("Period".into()));
        // A writing key may stand alone, Escape too.
        assert_eq!(hear("Escape", none, false), Heard::Key("Escape".into()));
        assert_eq!(hear("Tab", shift, false), Heard::Key("Shift+Tab".into()));
    }

    #[test]
    fn the_button_names_the_key_and_off_is_offered_only_where_allowed_and_set() {
        #[component]
        fn Shown(saved: String, allow_off: bool, disabled: bool) -> Element {
            rsx! { KeyRecorder { id: "key:voice", label: "Dictation", saved, needs_modifier: true, allow_off, disabled, on_key: |_| {} } }
        }
        fn html(saved: &str, allow_off: bool, disabled: bool) -> String {
            let mut dom = VirtualDom::new_with_props(Shown, ShownProps { saved: saved.into(), allow_off, disabled });
            dom.rebuild_in_place();
            dioxus_ssr::render(&dom)
        }
        let set = html("Control+Option+Space", true, false);
        assert!(set.contains("aria-label=\"Dictation: Control+Option+Space. Press to record another key.\""), "{set}");
        assert_eq!(set.matches("<kbd").count(), 3);
        assert!(set.contains("id=\"key:voice:off\"") && set.contains("aria-label=\"Switch Dictation off\""));
        assert!(!html("Control+Option+Space", false, false).contains("key:voice:off"));
        assert!(!html("Control+Option+Space", true, true).contains("key:voice:off"));
        let off = html("off", true, false);
        assert!(off.contains("Dictation: off. Press to record a key.") && off.contains(">Off<") && !off.contains("key:voice:off"), "{off}");
    }

    #[test]
    fn a_saved_key_is_drawn_as_caps_in_one_order() {
        assert_eq!(keycaps("ctrl+option+space"), ["⌃", "⌥", "Space"]);
        assert_eq!(keycaps("Shift+Command+Left"), ["⇧", "⌘", "←"]);
        assert_eq!(keycaps("Escape"), ["Escape"]);
        assert_eq!(keycaps("off"), Vec::<String>::new());
        assert_eq!(keycaps("Option+Banana"), ["Option+Banana"]);
    }
}
