use super::*;
use assist_provider::Io;
use assist_control::Frame;

const ENDED: &str = "The session has ended.";

pub(super) enum Task { Ask, Routine(String), Insert }

fn current(g: u64) -> Result<MutexGuard<'static, Session>, String> {
    let s = session();
    if !s.gate.current(g) || s.stop_missing() || s.control.as_ref().is_some_and(|c| !c.active()) {
        return Err(ENDED.into());
    }
    Ok(s)
}

fn reserve(op: &str, nonce: &str) -> Result<(u64, oneshot::Receiver<()>), String> {
    let mut s = session();
    let g = s.reserve(op, nonce)?;
    let (tx, rx) = oneshot::channel();
    s.visible = Some(tx);
    Ok((g, rx))
}

async fn shown(g: u64, ready: oneshot::Receiver<()>) -> Result<(), String> {
    tokio::time::timeout(Duration::from_secs(3), ready).await
        .map_err(|_| "Could not display Stop. Reopen Desktop Assist.")?.map_err(|_| ENDED)?;
    drop(current(g)?);
    Ok(())
}

pub(super) fn listen(runtime: &'static Service, nonce: &str) -> anyhow::Result<String> {
    let (g, ready) = reserve("mic_start", nonce).map_err(anyhow::Error::msg)?;
    let held = Arc::new(AtomicBool::new(true));
    let id = {
        let mut s = current(g).map_err(anyhow::Error::msg)?;
        s.held = Some(held.clone());
        s.state.mic = true;
        s.state.status = "Listening".into();
        s.state.phase = "listening".into();
        s.state.provider.clear();
        s.changed();
        s.state.session_id.clone()
    };
    runtime.handle.spawn(async move {
        let work = async {
            shown(g, ready).await?;
            if !held.load(Ordering::Acquire) { return Err("Hold to speak a little longer.".into()); }
            let recording = assist_provider::transcribe(&runtime.dir, held);
            tokio::select! {
                biased;
                _ = cancelled(g) => Err(ENDED.into()),
                result = tokio::time::timeout(Duration::from_secs(60), recording) =>
                    result.map_err(|_| "Voice draft reached the 60-second limit.")?,
            }
        };
        let result: Result<String, String> = work.await;
        let mut s = session();
        if s.gate.current(g) {
            if s.stop_missing() {
                s.revoke("Stop is no longer visible.");
                return;
            }
            match result {
                Ok(text) => {
                    s.state.draft_session_id = s.state.session_id.clone();
                    s.state.transcript = text;
                    s.revoke("Review the draft before submitting.");
                }
                Err(e) => s.revoke(&e),
            }
        }
    });
    Ok(id)
}

async fn cancelled(g: u64) {
    while current(g).is_ok() { tokio::time::sleep(Duration::from_millis(20)).await; }
}

pub(super) fn begin(runtime: &'static Service, req: Request, nonce: &str, task: Task) -> anyhow::Result<()> {
    let op = match task { Task::Ask => "start", Task::Routine(_) => "run_routine", Task::Insert => "insert" };
    let (g, ready) = reserve(op, nonce).map_err(anyhow::Error::msg)?;
    let result = prepare(g, &runtime.dir, &req, &task);
    if let Err(e) = result {
        stop(Some(g), &e);
        return Err(anyhow::Error::msg(e));
    }
    runtime.handle.spawn(async move {
        let work = async {
            shown(g, ready).await?;
            if let Some(target) = &req.target {
                let target = target.clone();
                let mode = req.mode;
                let control = tokio::task::spawn_blocking(move || {
                    let visibility = current(g)?.visibility.clone();
                    assist_control::start(target, mode, Arc::new(move || stop(Some(g), "Stopped by manual input")),
                        Arc::new(move || visibility.active()))
                }).await.map_err(|_| "Window check failed.")??;
                current(g)?.control = Some(Arc::new(control));
            }
            progress(g, "working", "Working");
            match task {
                Task::Ask => assist_provider::run(&runtime.dir, &req, io(g)).await,
                Task::Insert => {
                    let (id, _) = capture(g).await?;
                    emit(g, id, Action::Type { text: req.text }, None).await.map(|_| ())
                }
                Task::Routine(id) => {
                    let data = Archive::load(&runtime.dir).map_err(|_| "Cannot read routines.")?;
                    let ctl = current(g)?.control.clone().ok_or(ENDED)?;
                    if !data.routines.iter().any(|r| r.id == id && ctl.bundle_id() == Some(r.app.as_str())) {
                        return Err("Choose the application used to save the routine.".into());
                    }
                    let steps = data.steps.get(&id).ok_or("No steps in this routine.")?;
                    if !(1..=40).contains(&steps.len()) { return Err("Invalid routine length.".into()); }
                    for step in steps {
                        if !matches!(step.action, Action::Click {..} | Action::Scroll {..}) || step.label.is_empty() {
                            return Err("Unsafe routine step.".into());
                        }
                        let (id, _) = capture(g).await?;
                        emit(g, id, step.action.clone(), Some(&step.label)).await?;
                    }
                    Ok(())
                }
            }
        };
        let result = tokio::select! {
            biased;
            _ = cancelled(g) => Err(ENDED.to_owned()),
            result = tokio::time::timeout(Duration::from_secs(900), work) =>
                result.unwrap_or_else(|_| Err("Session reached the 15-minute limit.".into())),
        };
        // Keep final guidance visible after a one-turn model finishes.
        if result.is_ok() {
            let until = current(g).ok().and_then(|s| s.expires);
            if let Some(until) = until {
                tokio::select! {
                    _ = tokio::time::sleep_until(until.into()) => {},
                    _ = cancelled(g) => {},
                }
            }
        }
        stop(Some(g), result.err().as_deref().unwrap_or("Completed"));
    });
    Ok(())
}

fn prepare(g: u64, dir: &Path, req: &Request, task: &Task) -> Result<(), String> {
    check_mode(req.mode, req.live)?;
    if matches!(task, Task::Ask) {
        assist_provider::validate(dir, req)?;
    } else if !req.mode.acts() || !req.screen || req.target.is_none() || req.live || req.mic {
        return Err("Start a separate supervised turn for the selected window.".into());
    }
    if (req.provider != "demo" || !matches!(task, Task::Ask)) && !sealed_ready(dir) {
        return Err("Unlock Assist history before starting.".into());
    }
    let mut s = current(g)?;
    if matches!(task, Task::Insert) && (req.text.is_empty() || req.text != s.state.answer) {
        return Err("Review the current answer before inserting.".into());
    }
    s.state.provider = req.provider.clone();
    s.state.mode = req.mode;
    s.state.target = req.target.clone();
    s.state.live = req.live;
    s.state.mic = req.mic;
    s.state.record = req.record;
    s.state.screen = req.screen;
    if req.provider != "demo" || !matches!(task, Task::Ask) {
        let title = match task {
            Task::Ask if req.live => "Live guidance",
            Task::Ask => "Desktop task",
            Task::Insert => "Insert answer",
            Task::Routine(_) => "Run routine",
        };
        s.entry = Some(Entry {
            id: s.state.session_id.clone(), started: s.state.started, title: title.into(), status: "Running".into(),
            events: vec![], replayable: true, savable: req.mode.acts(), recorded: false,
        });
    }
    s.changed();
    let entry = s.entry.clone();
    drop(s);
    if let Some(entry) = entry {
        update(dir, |data| {
            drop(current(g).map_err(anyhow::Error::msg)?);
            data.checkpoint(&entry);
            Ok(())
        }).map_err(|_| "Could not save the session checkpoint. Check encryption and storage.")?;
    }
    Ok(())
}

fn sealed_ready(dir: &Path) -> bool {
    misa_db::sealed::seals_new_files() && Archive::load(dir).is_ok()
}

fn progress(g: u64, phase: &str, message: &str) {
    if let Ok(mut s) = current(g) {
        s.state.phase = phase.into();
        s.state.status = message.chars().take(256).collect();
        s.changed();
    }
}

pub(super) fn io(g: u64) -> Io {
    Io {
        capture: Arc::new(move || Box::pin(capture(g))),
        emit: Arc::new(move |id, action| Box::pin(async move { emit(g, id, action, None).await })),
        status: Arc::new(move |msg| progress(g, "working", &msg)),
        transcript: Arc::new(move |text| {
            if let Ok(mut s) = current(g) {
                s.state.transcript = text.chars().take(4096).collect();
                s.changed();
            }
        }),
        stopped: Arc::new(move || current(g).is_err()),
        audio: Arc::new(move |wav| {
            if let Err(reason) = save_media(g, "wav", wav) { stop(Some(g), &reason); }
        }),
    }
}

fn save_media(g: u64, ext: &str, bytes: &[u8]) -> Result<(), String> {
    let id = {
        let s = current(g)?;
        if !s.state.record { return Ok(()); }
        s.state.session_id.clone()
    };
    archive::record(&service()?.dir, &id, ext, bytes, || {
        current(g).is_ok_and(|s| s.state.record && s.state.session_id == id)
    }).map_err(|_| "Recording failed. Check free space and encryption.")?;
    if let Some(entry) = current(g)?.entry.as_mut() { entry.recorded = true; }
    Ok(())
}

async fn capture(g: u64) -> Result<(u64, Frame), String> {
    let (target, ctl) = {
        let s = current(g)?;
        if !s.state.screen || s.state.pending.is_some() { return Err("Capture is not currently permitted.".into()); }
        (s.state.target.clone().ok_or(ENDED)?, s.control.clone().ok_or(ENDED)?)
    };
    ctl.observe()?;
    let id = current(g)?.gate.observe(g)?;
    let frame = assist_control::capture(&target, ctl).await?;
    save_media(g, "jpg", &frame.jpeg)?;
    drop(current(g)?);
    Ok((id, frame))
}

async fn emit(g: u64, id: u64, action: Action, expected: Option<&str>) -> Result<String, String> {
    validate_action(&action)?;
    let (mode, ctl, verb) = {
        let mut s = current(g)?;
        let mode = s.state.mode;
        let practice = s.state.provider == "demo" && !mode.acts();
        let input = matches!(action, Action::Click {..} | Action::Type {..} | Action::Scroll {..});
        if input && (s.state.live || mode == Mode::Guide && !practice) {
            return Err("Guide does not perform desktop actions.".into());
        }
        if !matches!(action, Action::Stop {} | Action::Clear {} | Action::Answer {..}) && !practice {
            s.gate.claim(g, id)?;
        }
        let verb = match &action {
            Action::Answer { text } => {
                s.state.answer = text.clone();
                s.state.status = "Answer ready".into();
                "Answered"
            }
            Action::Point { x, y } => {
                s.state.pointer = Some(Point { x: *x, y: *y });
                s.expires = Some(std::time::Instant::now() + Duration::from_secs(6));
                "Pointed"
            }
            Action::Draw { drawing } => {
                if s.state.drawings.len() >= 24 { s.state.drawings.remove(0); }
                s.state.drawings.push(drawing.clone());
                s.expires = Some(std::time::Instant::now() + Duration::from_secs(6));
                "Drew"
            }
            Action::Stop {} => {
                drop(s);
                stop(Some(g), "Stopped");
                return Ok("Stopped".into());
            }
            Action::Clear {} => {
                s.clear_marks();
                "Cleared"
            }
            Action::Type {..} => "Type",
            Action::Click { x, y } => {
                s.state.pointer = Some(Point { x: *x, y: *y });
                "Click"
            }
            Action::Scroll { .. } => "Scroll",
        };
        s.changed();
        if !input {
            if let Some(entry) = &mut s.entry { entry.events.push(verb.into()); }
            return Ok(verb.into());
        }
        if !mode.acts() {
            let text = format!("Preview: {verb}. No input was sent.");
            s.state.status = text.clone();
            if let Some(entry) = &mut s.entry { entry.events.push(text.clone()); }
            return Ok(text);
        }
        (mode, s.control.clone().ok_or(ENDED)?, verb)
    };
    let label = if matches!(action, Action::Type {..}) { None } else { ctl.label(&action).ok() };
    if expected.is_some() && label.as_deref() != expected {
        return Err("This step no longer matches a unique control.".into());
    }
    drop(current(g)?);
    match ctl.execute(mode, &action, false) {
        Err(e) if e == "confirmation_required" => {
            let (tx, rx) = oneshot::channel();
            {
                let mut s = current(g)?;
                let app = s.state.target.as_ref().ok_or(ENDED)?.app.clone();
                let description = match &action {
                    Action::Type { text } => format!("Type {} characters in {app}", text.chars().count()),
                    _ => format!("{verb} {} in {app}", label.as_deref().unwrap_or("highlighted control")),
                };
                s.approval = Some(tx);
                let preview = match &action {
                    Action::Type { text } => Some(text.clone()),
                    _ => None,
                };
                s.state.pending = Some(Pending { id: Uuid::new_v4().to_string(), label: description, preview });
                s.state.phase = "confirming".into();
                s.state.status = "Waiting for confirmation".into();
                s.changed();
            }
            if !matches!(tokio::time::timeout(Duration::from_secs(10), rx).await, Ok(Ok(true))) {
                return Err("Action cancelled or confirmation expired.".into());
            }
            drop(current(g)?);
            ctl.execute(mode, &action, true)?;
        }
        other => other?,
    }
    let mut s = current(g)?;
    let message = format!("{verb} performed");
    s.state.status = message.clone();
    if let Some(entry) = &mut s.entry {
        entry.events.push(message.clone());
        if matches!(action, Action::Type {..}) {
            entry.replayable = false;
            entry.savable = false;
        }
        if let Some(label) = label { s.steps.push(Step { label, action }); }
        else { entry.savable = false; }
    }
    s.changed();
    Ok(message)
}
