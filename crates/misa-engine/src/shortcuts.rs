//! Misa's global shortcuts. macOS hands every pressed global shortcut to one
//! shared event channel, so a second reader would steal the first one's
//! presses. This module is the only reader: one thread reads the channel and
//! passes each press to the worker of the slot it belongs to, so a slow
//! handler (dictation turning a clip into text) never delays another slot.

/// One global shortcut Misa may register.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Dictation,
    Selection,
    Snippets,
    Palette,
}

impl Slot {
    pub const ALL: [Slot; 4] = [Slot::Dictation, Slot::Selection, Slot::Snippets, Slot::Palette];

    fn index(self) -> usize {
        match self {
            Slot::Dictation => 0,
            Slot::Selection => 1,
            Slot::Snippets => 2,
            Slot::Palette => 3,
        }
    }
}

/// The slot a pressed shortcut's id belongs to. `ids` holds each slot's
/// registered id, 0 for none, so 0 never matches.
pub fn slot_for(id: u32, ids: [u32; 4]) -> Option<Slot> {
    if id == 0 {
        return None;
    }
    Slot::ALL.into_iter().find(|slot| ids[slot.index()] == id)
}

/// What `sync` did.
#[derive(Debug, PartialEq, Eq)]
pub enum Synced {
    /// The slot already had this shortcut (or this off state).
    Unchanged,
    /// The slot has no shortcut now.
    Off,
    Registered,
    /// macOS refused the shortcut, usually because another app holds it.
    Taken(String),
    /// Global shortcuts could not be set up at all.
    SetupFailed(String),
}

#[cfg(target_os = "macos")]
pub use macos::{on, sync};

#[cfg(target_os = "macos")]
mod macos {
    use std::cell::RefCell;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::{mpsc, Mutex, Once};
    use std::thread;

    use global_hotkey::hotkey::HotKey;
    use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
    use tracing::warn;

    use super::{slot_for, Slot, Synced};

    /// Each slot's registered shortcut id; 0 when none is registered.
    static IDS: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];
    static WORKERS: Mutex<[Option<mpsc::Sender<HotKeyState>>; 4]> = Mutex::new([None, None, None, None]);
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
            let ids = [0, 1, 2, 3].map(|i| IDS[i].load(Ordering::SeqCst));
            let Some(slot) = slot_for(event.id(), ids) else { continue };
            let workers = WORKERS.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(worker) = &workers[slot.index()] {
                let _ = worker.send(event.state());
            }
        }
    }

    struct Registered {
        manager: Option<GlobalHotKeyManager>,
        /// The id each slot was last synced to (`Some(None)` for off).
        synced: [Option<Option<u32>>; 4],
        hotkeys: [Option<HotKey>; 4],
    }

    thread_local! {
        static REGISTERED: RefCell<Registered> = const {
            RefCell::new(Registered { manager: None, synced: [None, None, None, None], hotkeys: [None, None, None, None] })
        };
    }

    /// Gives `slot` the shortcut `hotkey`, or none. Call on the main thread
    /// (Carbon hot keys need its event loop); it only re-registers when the
    /// wanted shortcut changes.
    pub fn sync(slot: Slot, hotkey: Option<HotKey>) -> Synced {
        REGISTERED.with(|cell| {
            let mut registered = cell.borrow_mut();
            let wanted = hotkey.map(|hotkey| hotkey.id());
            let i = slot.index();
            if registered.synced[i] == Some(wanted) {
                return Synced::Unchanged;
            }
            registered.synced[i] = Some(wanted);
            if registered.manager.is_none() {
                match GlobalHotKeyManager::new() {
                    Ok(manager) => registered.manager = Some(manager),
                    Err(e) => return Synced::SetupFailed(e.to_string()),
                }
            }
            let Registered { manager, hotkeys, .. } = &mut *registered;
            let Some(manager) = manager.as_ref() else { return Synced::SetupFailed("no shortcut manager".into()) };
            if let Some(old) = hotkeys[i].take() {
                IDS[i].store(0, Ordering::SeqCst);
                if let Err(e) = manager.unregister(old) {
                    warn!("shortcuts: could not release the old shortcut: {e}");
                }
            }
            let Some(new) = hotkey else { return Synced::Off };
            match manager.register(new) {
                Ok(()) => {
                    IDS[i].store(new.id(), Ordering::SeqCst);
                    hotkeys[i] = Some(new);
                    Synced::Registered
                }
                Err(e) => Synced::Taken(e.to_string()),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_press_goes_to_the_slot_whose_id_it_carries() {
        let ids = [11, 22, 33, 44];
        assert_eq!(slot_for(11, ids), Some(Slot::Dictation));
        assert_eq!(slot_for(22, ids), Some(Slot::Selection));
        assert_eq!(slot_for(33, ids), Some(Slot::Snippets));
        assert_eq!(slot_for(44, ids), Some(Slot::Palette));
        assert_eq!(slot_for(55, ids), None);
    }

    #[test]
    fn an_unregistered_slot_never_takes_a_press() {
        assert_eq!(slot_for(0, [0, 22, 0, 0]), None);
        assert_eq!(slot_for(5, [0, 0, 0, 0]), None);
    }
}
