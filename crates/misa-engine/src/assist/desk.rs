use super::*;
use crate::shortcuts::{self, Slot, Status};
use global_hotkey::HotKeyState;

pub fn visible(id: &str) {
    let mut s = session();
    if s.state.session_id == id && s.gate.active {
        if !s.visibility.refresh() { return; }
        if let Some(ready) = s.visible.take() { let _ = ready.send(()); }
    }
}

pub fn dispatch(op: serde_json::Value) {
    if op.get("op").and_then(|v| v.as_str()) == Some("approve") {
        if let Some(id) = op.get("id").and_then(|v| v.as_str()) {
            let _ = session().decide(id, true);
        }
        return;
    }
    match serde_json::from_value::<Command>(op) {
        Ok(Command::Stop) => stop(None, "Stopped"),
        Ok(cmd @ (Command::Clear | Command::Dismiss {..} | Command::Deny {..})) => {
            if let Ok(runtime) = service() { let _ = command(runtime, cmd); }
        }
        _ => {}
    }
}

pub(crate) fn register(dir: PathBuf) {
    let path = dir.clone();
    shortcuts::on(Slot::Assist, "misa-assist", move |state| {
        if state == HotKeyState::Pressed { crate::popups::open_popup(&path, "assist"); }
    });
    let recording = Mutex::new(None::<String>);
    shortcuts::on(Slot::Talk, "misa-talk", move |state| {
        let Ok(runtime) = service() else { return };
        let mut recording = recording.lock().unwrap_or_else(|e| e.into_inner());
        if state == HotKeyState::Pressed && recording.is_none() {
            let nonce = session().gate.nonce.clone();
            match run::listen(runtime, &nonce) {
                Ok(id) => {
                    *recording = Some(id);
                    crate::popups::open_popup(&dir, "assist");
                }
                Err(e) => crate::writing::overlay::failure(e.to_string()),
            }
        } else if state == HotKeyState::Released {
            if let Some(session_id) = recording.take() {
                let _ = command(runtime, Command::MicStop { session_id });
            }
        }
    });
}

fn bind(slot: Slot, value: &str) -> Result<String, String> {
    let parsed = key(value)?;
    shortcuts::sync(slot, parsed);
    match shortcuts::status(slot, parsed) {
        Status::Registered | Status::Off => Ok(value.into()),
        Status::OwnedBySystem(_) if slot == Slot::Talk && value == "Control+Space" => bind(slot, "Control+Shift+Space"),
        Status::TakenByMisa(other) => Err(format!("{value} is used by {other}. Choose another shortcut.")),
        _ => Err(format!("{value} is unavailable. Choose another shortcut.")),
    }
}

pub(crate) fn tick() {
    static BINDINGS: Mutex<Option<(String, String)>> = Mutex::new(None);
    let mut s = session();
    if s.state.ask_key.is_empty() && !s.gate.active && s.state.session_id.is_empty() { return; }
    let keys = (s.state.ask_key.clone(), s.state.talk_key.clone());
    let mut bindings = BINDINGS.lock().unwrap_or_else(|e| e.into_inner());
    if !keys.0.is_empty() && bindings.as_ref() != Some(&keys) && crate::live_settings::current_config().is_some() {
        drop(s);
        let ask = bind(Slot::Assist, &keys.0);
        let talk = bind(Slot::Talk, &keys.1);
        s = session();
        match (ask, talk) {
            (Ok(_), Ok(actual)) => s.state.talk_key = actual,
            (Err(e), _) | (_, Err(e)) => s.state.status = e,
        }
        *bindings = Some((keys.0, s.state.talk_key.clone()));
        s.changed();
    }
    drop(bindings);
    if s.expires.is_some_and(|until| until <= std::time::Instant::now()) {
        s.clear_marks();
        s.changed();
    }
    let view = overlay_state(&s.state);
    drop(s);
    crate::assist_overlay::render(&view);
}

// Keep the 50 ms overlay refresh independent of archive and window-list sizes.
fn overlay_state(state: &State) -> State {
    if state.active {
        State {
            active: true, session_id: state.session_id.clone(), status: state.status.clone(),
            phase: state.phase.clone(),
            provider: state.provider.clone(), mic: state.mic, record: state.record,
            live: state.live, screen: state.screen, transcript: state.transcript.clone(),
            answer: state.answer.clone(), pending: state.pending.clone(), target: state.target.clone(),
            drawings: state.drawings.clone(), pointer: state.pointer.clone(), ..State::default()
        }
    } else { State::default() }
}

#[test]
fn local_mic_phase_reaches_the_overlay_only_while_active() {
    let mut state = State {
        active: true, mic: true, phase: "listening".into(), ..State::default()
    };
    let view = overlay_state(&state);
    assert!(view.mic);
    assert_eq!(view.phase, "listening");
    state.active = false;
    let idle = overlay_state(&state);
    assert!(!idle.mic);
    assert!(idle.phase.is_empty());
}
