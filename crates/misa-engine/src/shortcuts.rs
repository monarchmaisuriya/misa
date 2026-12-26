//! Misa's global shortcuts. macOS hands every pressed global shortcut to one
//! shared event channel, so a second reader would steal the first one's
//! presses. This module is the only reader: one thread reads the channel and
//! passes each press to the worker of the slot it belongs to, so a slow
//! handler (dictation turning a clip into text) never delays another slot.

use std::sync::Mutex;

use misa_writing::keys::{KeyCombo, Mods};

/// One global shortcut Misa may register.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Dictation,
    Selection,
    Snippets,
    Palette,
    Rewrite,
    Assist,
    Talk,
}

impl Slot {
    pub const ALL: [Slot; 7] = [Slot::Dictation, Slot::Selection, Slot::Snippets, Slot::Palette, Slot::Rewrite, Slot::Assist, Slot::Talk];

    fn index(self) -> usize {
        match self {
            Slot::Dictation => 0,
            Slot::Selection => 1,
            Slot::Snippets => 2,
            Slot::Palette => 3,
            Slot::Rewrite => 4,
            Slot::Assist => 5,
            Slot::Talk => 6,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Slot::Dictation => "dictation",
            Slot::Selection => "selected-text popup",
            Slot::Snippets => "snippet picker",
            Slot::Palette => "action palette",
            Slot::Rewrite => "dictate and rewrite",
            Slot::Assist => "Desktop Assist",
            Slot::Talk => "talk to Assist",
        }
    }
}

/// The slot a pressed shortcut's id belongs to. `ids` holds each slot's
/// registered id, 0 for none, so 0 never matches.
pub fn slot_for(id: u32, ids: [u32; Slot::ALL.len()]) -> Option<Slot> {
    if id == 0 {
        return None;
    }
    Slot::ALL.into_iter().find(|slot| ids[slot.index()] == id)
}

/// What a slot's shortcut is doing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    /// The slot has no shortcut: its setting is off, or the menu bar has not
    /// set it yet.
    Off,
    Registered,
    /// macOS refused the shortcut, usually because another app holds it.
    Taken(String),
    /// Another of Misa's own shortcuts, named here, already has the same
    /// keys.
    TakenByMisa(&'static str),
    /// A macOS keyboard shortcut that is switched on has the same keys; this
    /// names it. macOS would answer the press itself, so the slot is left
    /// without a shortcut.
    OwnedBySystem(String),
    /// The key cannot be a global shortcut.
    Invalid(String),
    /// Global shortcuts could not be set up at all.
    SetupFailed(String),
}

/// Each slot's last synced key and what came of it.
static STATUS: Mutex<[(Option<KeyCombo>, Status); Slot::ALL.len()]> =
    Mutex::new([const { (None, Status::Off) }; Slot::ALL.len()]);

/// What `slot`'s shortcut is doing with `key`: `Off` until `sync` has run
/// for that key. Any thread may ask.
pub fn status(slot: Slot, key: Option<KeyCombo>) -> Status {
    status_of(&STATUS.lock().unwrap_or_else(|e| e.into_inner())[slot.index()], key)
}

fn status_of(synced: &(Option<KeyCombo>, Status), key: Option<KeyCombo>) -> Status {
    if synced.0 == key {
        synced.1.clone()
    } else {
        Status::Off
    }
}

/// One of macOS's own keyboard shortcuts, as `AppleSymbolicHotKeys` in the
/// `com.apple.symbolichotkeys` preferences stores it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SystemShortcut {
    pub id: u32,
    pub enabled: bool,
    /// macOS virtual key code; 65535 when the shortcut has no key.
    pub key_code: i64,
    pub modifiers: i64,
}

const SHIFT: i64 = 1 << 17;
const CONTROL: i64 = 1 << 18;
const OPTION: i64 = 1 << 19;
const COMMAND: i64 = 1 << 20;

fn modifier_mask(mods: Mods) -> i64 {
    [(mods.shift, SHIFT), (mods.control, CONTROL), (mods.option, OPTION), (mods.command, COMMAND)]
        .into_iter()
        .filter_map(|(held, mask)| held.then_some(mask))
        .sum()
}

/// What a macOS shortcut does, by its id. macOS does not document the ids;
/// these are the ones public lists agree on. Every other id gets the
/// general text.
fn system_shortcut_name(id: u32) -> &'static str {
    match id {
        27 => "move focus to next window",
        28..=31 | 184 => "screenshots",
        32 => "Mission Control",
        33 => "application windows",
        36 => "Show Desktop",
        60 | 61 => "input source switching",
        64 => "Spotlight search",
        65 => "Finder search window",
        160 => "Launchpad",
        163 => "Notification Centre",
        175 => "Do Not Disturb",
        _ => "a macOS keyboard shortcut",
    }
}

/// The macOS shortcut that is switched on with exactly `key`'s keys, by
/// name. Only Shift, Control, Option and Command are compared: the stored
/// modifiers also carry bits such as Fn that a key combination never names.
pub fn system_owner(shortcuts: &[SystemShortcut], key: KeyCombo) -> Option<&'static str> {
    let compared = SHIFT | CONTROL | OPTION | COMMAND;
    shortcuts
        .iter()
        .filter(|s| s.enabled && s.key_code == i64::from(key.code) && s.modifiers & compared == modifier_mask(key.mods))
        .map(|s| s.id)
        .min()
        .map(system_shortcut_name)
}

/// The same key written the way the global shortcut library reads it. Only
/// the names that differ between the two are listed.
pub fn hotkey_text(key: KeyCombo) -> String {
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
pub use macos::{on, sync};

#[cfg(target_os = "macos")]
mod macos {
    use std::cell::RefCell;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::str::FromStr;
    use std::sync::{mpsc, Mutex, Once};
    use std::thread;

    use global_hotkey::hotkey::HotKey;
    use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
    use misa_writing::keys::KeyCombo;
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::DowncastTarget;
    use objc2_foundation::{ns_string, NSArray, NSDictionary, NSNumber, NSString, NSUserDefaults};
    use tracing::{info, warn};

    use super::{hotkey_text, slot_for, system_owner, Slot, Status, SystemShortcut, STATUS};

    /// Each slot's registered shortcut id; 0 when none is registered.
    static IDS: [AtomicU32; Slot::ALL.len()] = [const { AtomicU32::new(0) }; Slot::ALL.len()];
    static WORKERS: Mutex<[Option<mpsc::Sender<HotKeyState>>; Slot::ALL.len()]> = Mutex::new([const { None }; Slot::ALL.len()]);
    static DISPATCH: Once = Once::new();

    /// Runs `handler` on its own thread, named `thread_name`, for every press
    /// and release of `slot`'s shortcut, in order. Call once per slot.
    pub fn on(slot: Slot, thread_name: &str, handler: impl Fn(HotKeyState) + Send + 'static) {
        let (sender, presses) = mpsc::channel::<HotKeyState>();
        let spawned = thread::Builder::new().name(thread_name.into()).spawn(move || {
            for state in presses {
                handler(state);
            }
        });
        if let Err(e) = spawned {
            warn!("shortcuts: could not start {thread_name}: {e}");
            return;
        }
        WORKERS.lock().unwrap_or_else(|e| e.into_inner())[slot.index()] = Some(sender);
        DISPATCH.call_once(|| {
            if let Err(e) = thread::Builder::new().name("misa-shortcuts".into()).spawn(dispatch) {
                warn!("shortcuts: could not start the shortcut thread: {e}");
            }
        });
    }

    fn dispatch() {
        let events = GlobalHotKeyEvent::receiver();
        while let Ok(event) = events.recv() {
            let ids = Slot::ALL.map(|slot| IDS[slot.index()].load(Ordering::SeqCst));
            let Some(slot) = slot_for(event.id(), ids) else { continue };
            let workers = WORKERS.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(worker) = &workers[slot.index()] {
                let _ = worker.send(event.state());
            }
        }
    }

    fn child<T: DowncastTarget>(dictionary: &NSDictionary, key: &str) -> Option<Retained<T>> {
        dictionary.objectForKey(&NSString::from_str(key))?.downcast().ok()
    }

    /// The shortcuts stored in the `com.apple.symbolichotkeys` preferences
    /// `domain`. An entry that stores no key is left out.
    pub(super) fn system_shortcuts_in(domain: &NSDictionary<NSString, AnyObject>) -> Result<Vec<SystemShortcut>, String> {
        let stored = domain
            .objectForKey(ns_string!("AppleSymbolicHotKeys"))
            .and_then(|stored| stored.downcast::<NSDictionary>().ok())
            .ok_or("it has no AppleSymbolicHotKeys dictionary")?;
        let (ids, entries) = stored.to_vecs();
        let shortcut = |(id, entry): (Retained<AnyObject>, Retained<AnyObject>)| {
            let id = id.downcast::<NSString>().ok()?.to_string().parse().ok()?;
            let entry = entry.downcast::<NSDictionary>().ok()?;
            let enabled = child::<NSNumber>(&entry, "enabled")?.boolValue();
            let value = child::<NSDictionary>(&entry, "value")?;
            let parameters = child::<NSArray>(&value, "parameters")?;
            let number = |i| parameters.objectAtIndex(i).downcast::<NSNumber>().ok().map(|n| n.longLongValue());
            if parameters.count() < 3 {
                return None;
            }
            Some(SystemShortcut { id, enabled, key_code: number(1)?, modifiers: number(2)? })
        };
        Ok(ids.into_iter().zip(entries).filter_map(shortcut).collect())
    }

    /// macOS's own keyboard shortcuts as they are set now. When they cannot
    /// be read, nothing counts as a clash, and the log says so once.
    fn system_shortcuts() -> Vec<SystemShortcut> {
        static SAID: Once = Once::new();
        let read = NSUserDefaults::standardUserDefaults()
            .persistentDomainForName(ns_string!("com.apple.symbolichotkeys"))
            .ok_or_else(|| "there are no com.apple.symbolichotkeys preferences".to_string())
            .and_then(|domain| system_shortcuts_in(&domain));
        read.unwrap_or_else(|e| {
            SAID.call_once(|| warn!("shortcuts: could not read the macOS keyboard shortcuts, so a clash with one goes unnoticed: {e}"));
            Vec::new()
        })
    }

    /// The shortcut to ask macOS for, or why none is asked for.
    pub(super) fn wanted(key: Option<KeyCombo>, system: &[SystemShortcut]) -> Result<HotKey, Status> {
        let key = key.ok_or(Status::Off)?;
        if let Some(owner) = system_owner(system, key) {
            return Err(Status::OwnedBySystem(owner.into()));
        }
        HotKey::from_str(&hotkey_text(key)).map_err(|e| Status::Invalid(format!("{key} can't be a global shortcut: {e}")))
    }

    type Asked = (Option<KeyCombo>, Result<HotKey, Status>);

    /// The other slot that already holds `new`'s keys.
    pub(super) fn slot_holding(hotkeys: &[Option<HotKey>; Slot::ALL.len()], slot: Slot, new: HotKey) -> Option<Slot> {
        Slot::ALL.into_iter().find(|other| *other != slot && hotkeys[other.index()].is_some_and(|held| held.id() == new.id()))
    }

    struct Registered {
        manager: Option<GlobalHotKeyManager>,
        /// The key each slot was last synced to and what was asked for it.
        /// `None` also after macOS refused the shortcut, so the next sync
        /// asks again: the app or slot that held the key may have let go.
        synced: [Option<Asked>; Slot::ALL.len()],
        hotkeys: [Option<HotKey>; Slot::ALL.len()],
    }

    thread_local! {
        static REGISTERED: RefCell<Registered> = const {
            RefCell::new(Registered { manager: None, synced: [const { None }; Slot::ALL.len()], hotkeys: [const { None }; Slot::ALL.len()] })
        };
    }

    /// Gives `slot` the shortcut `key`, or none, and records the slot's
    /// status. Call on the main thread (Carbon hot keys need its event
    /// loop); it only re-registers when what is wanted changes.
    pub fn sync(slot: Slot, key: Option<KeyCombo>) {
        let system = if key.is_some() { system_shortcuts() } else { Vec::new() };
        let Some(status) = register(slot, (key, wanted(key, &system))) else { return };
        let what = slot.label();
        let new = (key, status.clone());
        {
            let mut all = STATUS.lock().unwrap_or_else(|e| e.into_inner());
            if all[slot.index()] == new {
                return;
            }
            all[slot.index()] = new;
        }
        let key = key.map(|key| key.to_string()).unwrap_or_default();
        if slot == Slot::Rewrite {
            let issue = match &status {
                Status::Registered | Status::Off => None,
                Status::Taken(_) => Some("another app already uses this shortcut".into()),
                Status::TakenByMisa(other) => Some(format!("already used by Misa’s {other}")),
                Status::OwnedBySystem(owner) => Some(format!("already used by macOS ({owner})")),
                Status::Invalid(reason) | Status::SetupFailed(reason) => Some(reason.clone()),
            };
            if let Some(issue) = issue {
                crate::writing::overlay::failure(format!("Cannot register {key} for rewriting: {issue}. Choose another shortcut."));
            }
        }
        match status {
            Status::Off => info!("{what}: shortcut off"),
            Status::Registered => info!("{what}: shortcut {key}"),
            Status::Taken(e) => warn!("{what}: {key} is taken by another app: {e}"),
            Status::TakenByMisa(other) => warn!("{what}: {key} is already Misa's {other} shortcut, so it is not registered"),
            Status::OwnedBySystem(owner) => warn!("{what}: {key} is used by macOS ({owner}), so it is not registered"),
            Status::Invalid(e) => warn!("{what}: {e}"),
            Status::SetupFailed(e) => warn!("{what}: the shortcut could not be set up: {e}"),
        }
    }

    /// The slot's new status, or `None` when `asked` is what it already has.
    fn register(slot: Slot, asked: Asked) -> Option<Status> {
        REGISTERED.with(|cell| {
            let mut registered = cell.borrow_mut();
            let i = slot.index();
            if registered.synced[i].as_ref() == Some(&asked) {
                return None;
            }
            let wanted = asked.1.clone();
            registered.synced[i] = Some(asked);
            if registered.manager.is_none() {
                match GlobalHotKeyManager::new() {
                    Ok(manager) => registered.manager = Some(manager),
                    Err(e) => return Some(Status::SetupFailed(e.to_string())),
                }
            }
            let Registered { manager, hotkeys, synced } = &mut *registered;
            let Some(manager) = manager.as_ref() else { return Some(Status::SetupFailed("no shortcut manager".into())) };
            if let Some(old) = hotkeys[i].take() {
                if matches!(slot, Slot::Dictation | Slot::Rewrite) {
                    crate::voice::cancel_shortcut();
                }
                IDS[i].store(0, Ordering::SeqCst);
                if let Err(e) = manager.unregister(old) {
                    warn!("shortcuts: could not release the old shortcut: {e}");
                }
            }
            let new = match wanted {
                Ok(new) => new,
                Err(status) => return Some(status),
            };
            if let Some(other) = slot_holding(hotkeys, slot, new) {
                synced[i] = None;
                return Some(Status::TakenByMisa(other.label()));
            }
            Some(match manager.register(new) {
                Ok(()) => {
                    IDS[i].store(new.id(), Ordering::SeqCst);
                    hotkeys[i] = Some(new);
                    Status::Registered
                }
                Err(e) => {
                    synced[i] = None;
                    Status::Taken(e.to_string())
                }
            })
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use global_hotkey::hotkey::{Code, Modifiers};
        use misa_writing::keys::key_names;

        fn key(text: &str) -> KeyCombo {
            KeyCombo::parse(text).unwrap()
        }

        const FINDER_SEARCH: SystemShortcut = SystemShortcut { id: 65, enabled: true, key_code: 49, modifiers: 786432 };

        #[test]
        fn every_key_misa_names_can_be_a_global_shortcut() {
            for name in key_names() {
                wanted(Some(key(&format!("Control+Option+{name}"))), &[]).unwrap_or_else(|e| panic!("{name}: {e:?}"));
            }
        }

        #[test]
        fn the_default_shortcuts_convert() {
            let d = misa_config::Shortcuts::default();
            for key in [d.selection_popup_key, d.snippet_picker_key, d.palette_key] {
                wanted(Some(key), &[]).unwrap();
            }
            assert_eq!(
                wanted(misa_config::DictationKey::default().0, &[]),
                Ok(HotKey::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::KeyD))
            );
        }

        #[test]
        fn the_dictation_names_older_versions_stored_ask_for_the_same_keys() {
            let asked = |name: &str| wanted(misa_config::DictationKey::parse(name).unwrap().0, &[]);
            let ctrl_opt = Some(Modifiers::CONTROL | Modifiers::ALT);
            assert_eq!(asked("ctrl+option+space"), Ok(HotKey::new(ctrl_opt, Code::Space)));
            assert_eq!(asked("ctrl+option+d"), Ok(HotKey::new(ctrl_opt, Code::KeyD)));
            assert_eq!(asked("ctrl+shift+space"), Ok(HotKey::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::Space)));
            assert_eq!(asked("off"), Err(Status::Off));
        }

        #[test]
        fn a_key_another_slot_holds_names_that_slot_and_a_slots_own_key_does_not() {
            let held = wanted(Some(key("Control+Option+D")), &[]).unwrap();
            let hotkeys = [Some(held), None, None, None, None, None, None];
            assert_eq!(slot_holding(&hotkeys, Slot::Selection, held), Some(Slot::Dictation));
            assert_eq!(slot_holding(&hotkeys, Slot::Dictation, held), None);
            let free = wanted(Some(key("Control+Option+S")), &[]).unwrap();
            assert_eq!(slot_holding(&hotkeys, Slot::Selection, free), None);
        }

        #[test]
        fn two_keys_one_macos_shortcut_owns_are_different_asks() {
            let system = [SystemShortcut { id: 28, enabled: true, key_code: 20, modifiers: (1 << 17) | (1 << 20) }, SystemShortcut { id: 30, enabled: true, key_code: 21, modifiers: (1 << 17) | (1 << 20) }];
            let (first, second) = (Some(key("Command+Shift+3")), Some(key("Command+Shift+4")));
            assert_eq!(wanted(first, &system), wanted(second, &system));
            let (a, b): (Asked, Asked) = ((first, wanted(first, &system)), (second, wanted(second, &system)));
            assert_ne!(a, b);
        }

        #[test]
        fn no_key_asks_for_no_shortcut() {
            assert_eq!(wanted(None, &[FINDER_SEARCH]), Err(Status::Off));
        }

        #[test]
        fn a_key_macos_owns_is_not_asked_for_and_names_its_owner() {
            assert_eq!(
                wanted(Some(key("Control+Option+Space")), &[FINDER_SEARCH]),
                Err(Status::OwnedBySystem("Finder search window".into()))
            );
            assert!(wanted(Some(key("Control+Option+D")), &[FINDER_SEARCH]).is_ok());
        }

        fn number(value: i64) -> Retained<AnyObject> {
            NSNumber::new_i64(value).into()
        }

        fn dictionary(pairs: Vec<(&str, Retained<AnyObject>)>) -> Retained<NSDictionary<NSString, AnyObject>> {
            let keys: Vec<Retained<NSString>> = pairs.iter().map(|(key, _)| NSString::from_str(key)).collect();
            let keys: Vec<&NSString> = keys.iter().map(|key| &**key).collect();
            let values: Vec<Retained<AnyObject>> = pairs.into_iter().map(|(_, value)| value).collect();
            NSDictionary::from_retained_objects(&keys, &values)
        }

        fn entry(enabled: bool, parameters: &[i64]) -> Retained<AnyObject> {
            let parameters: Vec<Retained<AnyObject>> = parameters.iter().map(|value| number(*value)).collect();
            let value = dictionary(vec![("parameters", NSArray::from_retained_slice(&parameters).into()), ("type", NSString::from_str("standard").into())]);
            dictionary(vec![("enabled", NSNumber::new_bool(enabled).into()), ("value", value.into())]).into()
        }

        #[test]
        fn the_stored_macos_shortcuts_are_read_with_their_key_and_switch() {
            let stored = dictionary(vec![
                ("65", entry(true, &[32, 49, 786432])),
                ("60", entry(false, &[32, 49, 262144])),
                ("79", dictionary(vec![("enabled", NSNumber::new_bool(true).into())]).into()),
                ("not a number", entry(true, &[32, 49, 0])),
            ]);
            let domain = dictionary(vec![("AppleSymbolicHotKeys", stored.into())]);
            let mut read = system_shortcuts_in(&domain).unwrap();
            read.sort_by_key(|shortcut| shortcut.id);
            assert_eq!(read, [SystemShortcut { id: 60, enabled: false, key_code: 49, modifiers: 262144 }, FINDER_SEARCH]);
        }

        #[test]
        fn preferences_without_the_shortcut_dictionary_are_an_error() {
            let domain = dictionary(vec![("AppleSymbolicHotKeys", number(1))]);
            assert_eq!(system_shortcuts_in(&domain), Err("it has no AppleSymbolicHotKeys dictionary".to_string()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_press_goes_to_the_slot_whose_id_it_carries() {
        let ids = [11, 22, 33, 44, 55, 66, 77];
        assert_eq!(slot_for(11, ids), Some(Slot::Dictation));
        assert_eq!(slot_for(22, ids), Some(Slot::Selection));
        assert_eq!(slot_for(33, ids), Some(Slot::Snippets));
        assert_eq!(slot_for(44, ids), Some(Slot::Palette));
        assert_eq!(slot_for(55, ids), Some(Slot::Rewrite));
        assert_eq!(slot_for(66, ids), Some(Slot::Assist));
        assert_eq!(slot_for(77, ids), Some(Slot::Talk));
        assert_eq!(slot_for(88, ids), None);
    }

    #[test]
    fn an_unregistered_slot_never_takes_a_press() {
        assert_eq!(slot_for(0, [0, 22, 0, 0, 0, 0, 0]), None);
        assert_eq!(slot_for(5, [0; Slot::ALL.len()]), None);
    }

    fn key(text: &str) -> KeyCombo {
        KeyCombo::parse(text).unwrap()
    }

    fn system(id: u32, enabled: bool, key_code: i64, modifiers: i64) -> SystemShortcut {
        SystemShortcut { id, enabled, key_code, modifiers }
    }

    #[test]
    fn a_key_equal_to_an_enabled_macos_shortcut_is_owned_by_it() {
        let shortcuts = [system(64, true, 49, COMMAND), system(65, true, 49, CONTROL | OPTION)];
        assert_eq!(system_owner(&shortcuts, key("Control+Option+Space")), Some("Finder search window"));
        assert_eq!(system_owner(&shortcuts, key("Command+Space")), Some("Spotlight search"));
    }

    #[test]
    fn a_disabled_missing_or_different_macos_shortcut_owns_nothing() {
        let wanted = key("Control+Option+Space");
        assert_eq!(system_owner(&[], wanted), None);
        assert_eq!(system_owner(&[system(65, false, 49, CONTROL | OPTION)], wanted), None);
        assert_eq!(system_owner(&[system(65, true, 2, CONTROL | OPTION)], wanted), None);
        assert_eq!(system_owner(&[system(65, true, 49, CONTROL | OPTION | SHIFT)], wanted), None);
        assert_eq!(system_owner(&[system(65, true, 49, CONTROL)], wanted), None);
        assert_eq!(system_owner(&[system(164, true, 65535, 0)], key("Control+Space")), None);
    }

    #[test]
    fn modifier_bits_a_key_never_names_are_ignored() {
        let fn_key = 1 << 23;
        let mission_control = [system(32, true, 126, fn_key | CONTROL)];
        assert_eq!(system_owner(&mission_control, key("Control+Up")), Some("Mission Control"));
    }

    #[test]
    fn a_macos_shortcut_with_no_known_name_gets_the_general_text() {
        let shortcuts = [system(9999, true, 2, CONTROL | OPTION)];
        assert_eq!(system_owner(&shortcuts, key("Control+Option+D")), Some("a macOS keyboard shortcut"));
    }

    #[test]
    fn two_macos_shortcuts_on_one_key_name_the_lower_id() {
        let both = [system(65, true, 49, CONTROL | OPTION), system(61, true, 49, CONTROL | OPTION)];
        assert_eq!(system_owner(&both, key("Control+Option+Space")), Some("input source switching"));
    }

    #[test]
    fn a_status_answers_only_for_the_key_it_was_synced_with() {
        let space = Some(key("Control+Option+Space"));
        assert_eq!(status(Slot::Dictation, space), Status::Off);
        let owned = Status::OwnedBySystem("Finder search window".into());
        assert_eq!(status_of(&(space, owned.clone()), space), owned);
        assert_eq!(status_of(&(space, owned), Some(key("Control+Option+D"))), Status::Off);
    }
}
