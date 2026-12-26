use super::*;

#[test]
fn every_launch_operation_requires_the_original_nonce() {
    for op in ["start", "mic_start", "run_routine", "insert", "replay"] {
        let mut session = Session::default();
        let nonce = session.gate.nonce.clone();
        assert!(session.reserve(op, "").is_err());
        session.revoke("Stopped");
        assert!(session.reserve(op, &nonce).is_err());
        let current = session.gate.nonce.clone();
        session.reserve(op, &current).unwrap();
        assert!(session.reserve(op, &current).is_err());
    }
}

#[test]
fn live_cannot_transition_to_mutation_or_approve_from_http() {
    for mode in [Mode::Drive, Mode::Background, Mode::DryRun] {
        assert!(check_mode(mode, true).is_err());
    }
    assert!(check_mode(Mode::Guide, true).is_ok());
    assert!(serde_json::from_value::<Command>(serde_json::json!({"op":"approve","id":"id"})).is_err());
}

#[test]
fn validation_is_shared_by_all_action_sources() {
    for action in [
        Action::Click { x: 1.2, y: 0.0 },
        Action::Point { x: f64::NAN, y: 0.0 },
        Action::Type { text: "submit\n".into() },
        Action::Type { text: "abc\r".into() },
        Action::Scroll { dy: 0 },
    ] {
        assert!(validate_action(&action).is_err());
    }
    assert!(validate_action(&Action::Click { x: 1.0, y: 0.0 }).is_ok());
    assert!(validate_action(&Action::Scroll { dy: 400 }).is_ok());
    assert!(validate_action(&Action::Type { text: "Hello".into() }).is_ok());
}

#[test]
fn assistant_shortcuts_do_not_take_bare_keys() {
    assert!(key("Shift+D").is_err());
    assert!(key("A").is_err());
    assert!(key("off").unwrap().is_none());
    assert!(key("Shift+Command+Space").unwrap().is_some());
}

#[test]
fn takeover_revokes_pending_approval_and_late_work() {
    let mut session = Session::default();
    let g = session.reserve("start", &session.gate.nonce.clone()).unwrap();
    let (tx, mut rx) = tokio::sync::oneshot::channel();
    session.approval = Some(tx);
    session.state.pending = Some(Pending { id: "a".into(), label: "Continue".into(), preview: None });
    session.revoke("Stopped");
    assert!(!session.gate.current(g));
    assert!(session.state.pending.is_none());
    assert!(rx.try_recv().is_err());
    assert!(session.decide("a", true).is_err());
}

#[test]
fn encrypted_sessions_and_routines_survive_restart_without_grants() {
    const CHILD: &str = "MISA_ARCHIVE_TEST_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .env(CHILD, "1")
            .args(["--exact", "assist::tests::encrypted_sessions_and_routines_survive_restart_without_grants"])
            .status().unwrap();
        assert!(result.success());
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let id = Uuid::new_v4().to_string();
    assert!(misa_db::set_data_key([8; 32]));
    let mut data = Archive::default();
    data.history.push(Entry { id: id.clone(), title: "Synthetic session".into(), started: 0,
        status: "Completed".into(), events: vec![], replayable: true, savable: true, recorded: true });
    data.apps.insert(id.clone(), "Fixture".into());
    data.steps.insert(id.clone(), vec![Step { label: "More".into(), action: Action::Click { x: 0.1, y: 0.2 } }]);
    data.save_routine(&id, "Review fixture").unwrap();
    assert!(data.save_routine(&id, "review fixture").is_err());
    data.save(dir).unwrap();
    let bytes = std::fs::read(dir.join("data/assist/history.json")).unwrap();
    assert!(misa_db::sealed::is_sealed(&bytes));
    assert!(!String::from_utf8_lossy(&bytes).contains("Synthetic session"));
    let raw = String::from_utf8(misa_db::sealed::unseal_data(&bytes).unwrap()).unwrap();
    assert!(!raw.contains("start_nonce") && !raw.contains("consent_"));
    let mut restored = Archive::load(dir).unwrap();
    assert_eq!(restored.history[0].title, "Synthetic session");
    assert_eq!(restored.routines[0].app, "Fixture");
    restored.remove(&id);
    assert_eq!(restored.steps[&restored.routines[0].id][0].label, "More");
    archive::record(dir, &id, "jpg", b"synthetic", || true).unwrap();
    let folder = dir.join("data/assist/media").join(&id);
    let path = std::fs::read_dir(&folder).unwrap().next().unwrap().unwrap().path();
    let chunk = std::fs::read(&path).unwrap();
    let value = misa_db::sealed::unseal_data(&chunk).unwrap();
    assert_eq!(value, format!("MISA-ASSIST-1\n{id}\n{}\nsynthetic", path.file_name().unwrap().to_str().unwrap()).as_bytes());
    assert!(archive::prune(dir, 2_000_000_000, None).unwrap().is_empty());
    assert!(!path.exists());
    let mut gate = gate::Gate::default();
    let generation = gate.start(&gate.nonce.clone()).unwrap();
    let delayed = || archive::record(dir, &id, "jpg", b"late", || {
        assert!(archive::media_locked());
        gate.current(generation)
    });
    assert!(delayed().is_ok());
    gate.revoke();
    let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
    assert!(SERVICE.set(Service { dir: dir.to_owned(), handle: runtime.handle().clone() }).is_ok());
    let send = |body| serde_json::from_value::<Command>(body).ok().is_some_and(|cmd| command(service().unwrap(), cmd).is_ok());
    let file = std::fs::read_dir(&folder).unwrap().next().unwrap().unwrap().path();
    let before = std::fs::read(&file).unwrap();
    for invalid in [
        serde_json::json!({"op":"purge_media"}),
        serde_json::json!({"op":"purge_media","confirmed":false}),
        serde_json::json!({"op":"purge_media","confirmed":true,"extra":true}),
    ] {
        assert!(!send(invalid));
        assert_eq!(std::fs::read(&file).unwrap(), before);
    }
    assert!(send(serde_json::json!({"op":"purge_media","confirmed":true})));
    assert!(!file.exists());
    assert!(archive::record(dir, &id, "jpg", b"late", || {
        assert!(archive::media_locked());
        gate.current(generation)
    }).is_err());
    assert_eq!(std::fs::read_dir(folder).unwrap().count(), 0);
    // Exercise the actual provider callbacks in this process-isolated recorder.
    let (g, id, visibility) = {
        let mut s = session();
        let nonce = s.gate.nonce.clone();
        let generation = s.reserve("start", &nonce).unwrap();
        (generation, s.state.session_id.clone(), s.visibility.clone())
    };
    visible(&id);
    let io = run::io(g);
    assert!(!(io.stopped)());
    (io.status)("Connected".into());
    assert_eq!(session().state.status, "Connected");
    visibility.0.store(Visibility::now(), Ordering::Release);
    visible(&id);
    assert!((io.stopped)());
    (io.status)("Reconnected".into());
    assert_eq!(session().state.status, "Connected");
    assert!(runtime.block_on((io.capture)()).is_err());
    stop(Some(g), "Stopped");
}

#[test]
fn active_records_recover_as_interrupted_without_replaying() {
    let mut data = Archive::default();
    let e = Entry { id: "sample".into(), title: "Fixture".into(), started: 0, status: "Running".into(),
        events: vec![], replayable: true, savable: true, recorded: false };
    data.checkpoint(&e);
    assert_eq!(data.history[0].status, "Interrupted");
    assert!(!data.history[0].savable && !data.history[0].replayable);
    data.checkpoint(&e);
    assert_eq!(data.history.len(), 1);
    data.remove("sample");
    data.finish(e, Some("Fixture".into()), vec![Step { label: "More".into(), action: Action::Scroll { dy: 20 } }]);
    assert!(data.history.is_empty() && data.steps.is_empty() && data.apps.is_empty());
}

#[test]
fn approval_text_is_only_in_the_native_overlay() {
    let state = State {
        pending: Some(Pending { id: "one".into(), label: "Write in Fixture".into(), preview: Some("synthetic draft".into()) }),
        ..State::default()
    };
    let body = serde_json::to_string(&state).unwrap();
    assert!(body.contains("Write in Fixture"));
    assert!(!body.contains("synthetic draft"));
    assert!(!body.contains("preview"));
}

#[test]
fn stop_discards_old_drawing_deadline_before_immediate_restart() {
    let mut s = Session::default();
    s.reserve("start", &s.gate.nonce.clone()).unwrap();
    s.expires = Some(std::time::Instant::now() + Duration::from_secs(6));
    s.revoke("Stopped");
    s.reserve("start", &s.gate.nonce.clone()).unwrap();
    assert!(s.expires.is_none());
}

#[test]
fn a_late_history_error_belongs_only_to_the_ended_session() {
    let mut s = Session::default();
    s.reserve("start", &s.gate.nonce.clone()).unwrap();
    s.revoke("Stopped");
    let ended = s.gate.generation;
    s.history_failed(ended);
    assert!(s.state.status.contains("Could not save"));
    s.reserve("start", &s.gate.nonce.clone()).unwrap();
    s.history_failed(ended);
    assert_eq!(s.state.status, "Preparing session");
    s.revoke("Completed");
    s.history_failed(ended);
    assert_eq!(s.state.status, "Completed");
}

#[test]
fn overdue_stop_control_blocks_work_until_a_fresh_session() {
    let mut s = Session::default();
    s.reserve("start", &s.gate.nonce.clone()).unwrap();
    let blocked = s.visibility.clone();
    assert!(!blocked.active());
    assert!(s.visibility.refresh() && blocked.active());
    s.visibility.0.store(Visibility::now(), Ordering::Release);
    assert!(!s.visibility.refresh() && !blocked.active());
    assert!(s.stop_missing());
    s.revoke("Stopped");
    s.reserve("start", &s.gate.nonce.clone()).unwrap();
    assert!(!s.stop_missing());
    assert!(s.visibility.refresh() && s.visibility.active());
    assert!(!blocked.active());
    let fresh = s.visibility.clone();
    s.revoke("Stopped");
    assert!(!fresh.active());
}

#[test]
fn guide_rejections_preserve_the_current_observation() {
    const CHILD: &str = "MISA_GUIDE_TEST_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .env(CHILD, "1")
            .args(["--exact", "assist::tests::guide_rejections_preserve_the_current_observation"])
            .status().unwrap();
        assert!(result.success());
        return;
    }
    for live in [true, false] {
        let (g, id, revision) = {
            let mut s = session();
            let nonce = s.gate.nonce.clone();
            let g = s.reserve("start", &nonce).unwrap();
            s.state.mode = Mode::Guide;
            s.state.live = live;
            s.state.provider = if live { "openai-live" } else { "openai" }.into();
            s.state.pointer = Some(Point { x: 0.1, y: 0.2 });
            assert!(s.visibility.refresh());
            (g, s.gate.observe(g).unwrap(), s.state.revision)
        };
        let io = run::io(g);
        let submit = |action| futures::executor::block_on((io.emit)(id, action));
        for action in [
            Action::Click { x: 0.7, y: 0.8 },
            Action::Type { text: "Fixture".into() },
            Action::Scroll { dy: 100 },
        ] {
            assert_eq!(submit(action).unwrap_err(), "Guide does not perform desktop actions.");
            let s = session();
            assert_eq!(s.state.pointer, Some(Point { x: 0.1, y: 0.2 }));
            assert_eq!(s.state.revision, revision);
        }
        assert!(submit(Action::Draw { drawing: Drawing {
            kind: "label".into(), points: vec![Point { x: 0.3, y: 0.4 }], label: "Current".into(),
        }}).is_ok());
        assert!(submit(Action::Point { x: 0.5, y: 0.5 }).is_err());
        assert_eq!(session().state.drawings.len(), 1);
        stop(Some(g), "Stopped");
    }
}
