//! Window-specific observation and single-use native input.
mod access;
mod capture;
mod gate;
mod monitor;
mod scroll;

use crate::assist::{Action,Mode};
use serde::{Deserialize,Serialize};
use std::sync::{Arc,Mutex,atomic::Ordering};
use std::time::{Duration,Instant};

pub use capture::{capture,targets};
pub use monitor::approval_rect;



#[derive(Clone,Debug,Serialize,Deserialize,PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub pid:i32,
    pub started:u64,
    pub app:String,
    pub title:String,
    pub window_id:u32,
    pub x:i32,
    pub y:i32,
    pub width:u32,
    pub height:u32,
}

#[derive(Clone)]
pub struct Frame {
    pub jpeg:Vec<u8>,
    pub width:u32,
    pub height:u32,
}

#[derive(Default)]
struct Observation {
    at:Option<Instant>,
    front:Option<access::Focus>,
    label:Option<(Action,access::Identity)>,
    approval:gate::Gate<(Action,access::Identity)>,
}

pub struct Control {
    target:Target,
    display:u32,
    bundle:Option<String>,
    mode:Mode,
    monitor:Arc<monitor::Monitor>,
    visible:Arc<dyn Fn()->bool+Send+Sync>,
    observation:Mutex<Observation>,
}

fn acts(mode:Mode) -> bool {
    matches!(mode,Mode::Background|Mode::Drive)
}

pub fn start(target:Target,mode:Mode,on_takeover:Arc<dyn Fn()+Send+Sync>,
             visible:Arc<dyn Fn()->bool+Send+Sync>) -> Result<Control,String> {
    let monitor = Arc::new(monitor::Monitor::default());
    if acts(mode) {
        monitor::install(monitor.clone(),on_takeover)?;
    }
    let (display,bundle) = capture::identity(&target).inspect_err(|_| { monitor.stop(); })?;
    let control = Control { target,display,bundle,mode,monitor,visible,observation:Mutex::default() };
    if !control.active() { return Err("Control stopped during setup. Check Stop visibility and input monitoring.".into()); }
    Ok(control)
}

impl Control {
    pub fn bundle_id(&self) -> Option<&str> {
        self.bundle.as_deref()
    }

    pub fn active(&self) -> bool {
        if !(self.visible)() {
            self.stop();
        }
        self.monitor.active()
    }

    // The visibility callback reads only this session's atomic deadline.
    // Never acquire the session mutex here: its owner also checks active().
    fn commit<T>(&self, stage:&'static str, effect:impl FnOnce()->Result<T,String>) -> Result<T,String> {
        gate::monitor_active(self.active(),stage)?;
        effect()
    }

    pub fn stop(&self) {
        self.monitor.stop();
    }

    fn check(&self) -> Result<(),String> {
        gate::monitor_active(self.active(),"before")?;
        let (display,bundle) = capture::identity(&self.target)?;
        gate::target_matches(display == self.display, bundle == self.bundle)?;
        if acts(self.mode) { monitor::permissions()?; }
        gate::monitor_active(self.active(),"after")?;
        Ok(())
    }

    pub fn observe(&self) -> Result<(),String> {
        let mut state = self.observation.lock().map_err(|_| "Controller unavailable [observation-lock].")?;
        if state.approval.0.is_some() { return Err("Wait for confirmation.".into()); }
        *state = Observation::default();
        self.check()?;
        if acts(self.mode) { state.front = Some(access::focus(&self.target,self.mode)?); }
        state.at = Some(Instant::now());
        Ok(())
    }

    pub fn label(&self,action:&Action) -> Result<String,String> {
        let mut state = self.observation.lock().map_err(|_| "Controller unavailable [label-lock].")?;
        if !acts(self.mode) || state.at.is_none() || state.approval.0.is_some() { return Err("No label available for this observation.".into()); }
        self.check()?;
        let recipient = access::resolve(&self.target,self.mode,action)?;
        recipient.require_unique(state.front.as_ref().ok_or("No current observation [label-focus].")?)?;
        let identity = recipient.identity;
        if identity.label.is_empty() { return Err("Control has no stable label.".into()); }
        let label = identity.label.clone();
        state.label = Some((action.clone(),identity));
        Ok(label)
    }

    pub fn execute(&self,mode:Mode,action:&Action,confirmed:bool) -> Result<(),String> {
        if mode != self.mode || !acts(mode) { return Err("Input is disabled in this mode.".into()); }
        let mut guard = self.observation.lock().map_err(|_| "Controller unavailable [execution-lock].")?;
        let mut state = std::mem::take(&mut *guard);
        self.monitor.pending.store(false,Ordering::Release);
        let at = state.at.ok_or("No current observation [observation-missing].")?;
        self.check()?;
        let recipient = access::resolve(&self.target,mode,action)?;
        let focus = state.front.as_ref().ok_or("No current observation [execute-focus].")?;
        if !gate::same_focus(focus, &access::focus(&self.target,mode)?) { return Err("Focus changed [proposal].".into()); }
        if matches!(action,Action::Type{..}) && !recipient.is_focused(focus) { return Err("Field changed [type].".into()); }
        if let Some((original,identity)) = &state.label {
            recipient.require_unique(focus)?;
            if original != action || identity != &recipient.identity { return Err("Routine control changed.".into()); }
        }
        // Tree traversal for routines can take time. Re-resolve after it, then
        // authorize the exact object that receives the Accessibility operation.
        self.check()?;
        let mut current = access::resolve(&self.target,mode,action)?;
        if current.identity != recipient.identity { return Err("Control changed [recipient].".into()); }
        if !gate::same_focus(focus,&access::focus(&self.target,mode)?) { return Err("Focus changed [commit].".into()); }
        if at.elapsed() > Duration::from_secs(40) { return Err("Observation expired.".into()); }
        gate::monitor_active(self.active(),"commit")?;
        let sensitive = !matches!(action,Action::Scroll{..});
        if let Err(err) = state.approval.authorize((action.clone(),recipient.identity),sensitive,confirmed,Instant::now()) {
            if state.approval.0.is_some() {
                *guard = state;
                self.monitor.pending.store(true,Ordering::Release);
            }
            return Err(err);
        }
        self.commit("send", || current.send(action,self,focus,at))
    }
}

impl Drop for Control {
    fn drop(&mut self) { self.stop(); }
}

#[cfg(test)]
mod tests;

#[cfg(all(debug_assertions, target_os = "macos", feature = "assist-fixture"))]
mod fixture;
#[cfg(all(debug_assertions, target_os = "macos", feature = "assist-fixture"))]
pub use fixture::isolated_window_actions;
