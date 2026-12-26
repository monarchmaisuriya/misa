use super::gate::{approval_input, Rect};
use cidre::{ax, cf, cg};
use cg::EventType as E;
use std::sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}, mpsc};
use std::time::Duration;

static APPROVAL: Mutex<Option<Rect>> = Mutex::new(None);

pub fn approval_rect(rect: Option<Rect>) {
    if let Ok(mut current) = APPROVAL.lock() {
        *current = rect;
    }
}

#[cfg(all(debug_assertions,feature="assist-fixture"))]
#[derive(Clone,Copy,Debug,PartialEq)]
#[repr(u8)]
pub(super) enum Reason { Event=1, Disabled=2, Explicit=3 }

#[derive(Default)]
pub(super) struct Monitor {
    #[cfg(not(all(debug_assertions,feature="assist-fixture")))]
    stopped: AtomicBool,
    #[cfg(all(debug_assertions,feature="assist-fixture"))]
    cause: std::sync::atomic::AtomicU8,
    pub pending: AtomicBool,
}

impl Monitor {
    pub fn stop(&self) -> bool {
        #[cfg(all(debug_assertions,feature="assist-fixture"))]
        return self.record(Reason::Explicit);
        #[cfg(not(all(debug_assertions,feature="assist-fixture")))]
        return !self.stopped.swap(true, Ordering::SeqCst);
    }

    pub fn active(&self) -> bool {
        #[cfg(all(debug_assertions,feature="assist-fixture"))]
        return self.cause.load(Ordering::SeqCst) == 0;
        #[cfg(not(all(debug_assertions,feature="assist-fixture")))]
        return !self.stopped.load(Ordering::SeqCst);
    }
}

#[cfg(all(debug_assertions,feature="assist-fixture"))]
impl Monitor {
    fn record(&self, reason:Reason) -> bool {
        self.cause.compare_exchange(0,reason as u8,Ordering::SeqCst,Ordering::SeqCst).is_ok()
    }

    pub(super) fn revoke(&self, event:Option<E>) -> bool {
        let disabled = event.is_none_or(|e| e == E::TAP_DISABLED_BY_TIMEOUT || e == E::TAP_DISABLED_BY_USER_INPUT);
        self.record(if disabled { Reason::Disabled } else { Reason::Event })
    }

    pub(super) fn reason(&self) -> Option<Reason> {
        let cause = self.cause.load(Ordering::SeqCst);
        [Reason::Event,Reason::Disabled,Reason::Explicit].into_iter().find(|r| *r as u8 == cause)
    }
}

pub(super) fn permissions() -> Result<(), String> {
    if !ax::is_process_trusted() { return Err("Allow Accessibility for Misa [ax-trust].".into()); }
    if !cg::event::access::listen_preflight() {
        return Err("Allow Input Monitoring for Misa, then restart it [listen].".into());
    }
    Ok(())
}

struct Listener {
    monitor: Arc<Monitor>,
    notify: Arc<dyn Fn() + Send + Sync>,
}

impl Listener {
    fn revoke(&self, _event:Option<E>) {
        #[cfg(all(debug_assertions,feature="assist-fixture"))]
        let first = self.monitor.revoke(_event);
        #[cfg(not(all(debug_assertions,feature="assist-fixture")))]
        let first = self.monitor.stop();
        if first {
            let notify = self.notify.clone();
            let _ = std::thread::Builder::new().spawn(move || notify());
        }
    }
}

extern "C" fn receive<'a>(_: *mut cg::EventTapProxy, kind: E, event: &'a mut cg::Event,
                         listener: *mut Listener) -> Option<&'a cg::Event> {
    // The listener lives on the source's thread until after invalidation.
    let listener = unsafe { &*listener };
    #[cfg(all(debug_assertions,feature="assist-fixture"))]
    if kind == E::TAP_DISABLED_BY_TIMEOUT || kind == E::TAP_DISABLED_BY_USER_INPUT {
        listener.revoke(Some(kind));
        return Some(event);
    }
    let pos = event.location();
    let rect = APPROVAL.try_lock().ok().and_then(|v| *v);
    if !approval_input(listener.monitor.pending.load(Ordering::Acquire), rect,
        kind == E::LEFT_MOUSE_DOWN || kind == E::LEFT_MOUSE_UP, kind == E::MOUSE_MOVED, pos.x, pos.y) {
        listener.revoke(Some(kind));
    }
    Some(event)
}

pub(super) fn install(monitor: Arc<Monitor>, notify: Arc<dyn Fn() + Send + Sync>) -> Result<(), String> {
    permissions()?;
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::Builder::new().name("assist-input".into()).spawn(move || {
        let mut listener = Listener { monitor, notify };
        let mask = E::MOUSE_EVENTS_MASK | E::KB_EVENTS_MASK | E::SCROLL_WHEEL.mask()
            | E::OHTER_MOUSE_DOWN.mask() | E::OHTER_MOUSE_UP.mask() | E::OTHER_MOUSE_DRAGGED.mask();
        let Some(mut tap) = cg::EventTap::new(cg::EventTapLocation::Session,
            cg::EventTapPlacement::HeadInsert, cg::EventTapOpts::LISTEN_ONLY,
            mask, receive, &mut listener) else { return };
        let Some(source) = cf::MachPort::run_loop_src(&tap, 0) else { return };
        let run_loop = cf::RunLoop::current();
        run_loop.add_src(&source, cf::RunLoopMode::default());
        if tap.is_enabled() && tx.send(()).is_ok() {
            while listener.monitor.active() {
                cf::RunLoop::run_in_mode(cf::RunLoopMode::default(), 0.01, true);
                if !tap.is_enabled() {
                    listener.revoke(None);
                }
            }
        }
        tap.set_enabled(false);
        run_loop.remove_src(&source, cf::RunLoopMode::default());
        source.invalidate();
        tap.invalidate();
    }).map_err(|_| "Cannot start input monitor.")?;
    rx.recv_timeout(Duration::from_secs(2)).map_err(|_| "Input monitor unavailable. Check permissions.".into())
}
