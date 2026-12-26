use super::*;
use std::io::{BufRead,BufReader,Write};
use std::process::{Command, Stdio};

fn synthetic() -> Target {
    Target {pid:0, started:0, app:String::new(), title:String::new(),window_id:0,
        x:-400,y:-100,width:400,height:300}
}

#[test]
fn invalid_mode_or_revoked_control_never_resolves_an_os_target() {
    for mode in [Mode::DryRun,Mode::Guide,Mode::Background,Mode::Drive] {
        let control = Control {target:synthetic(),display:0,bundle:None,mode,visible:Arc::new(|| true),monitor:Arc::default(),observation:Mutex::default()};
        let action = Action::Click{x:0.5,y:0.5};
        assert!(control.execute(mode,&action,false).is_err());
        control.stop();
        assert!(!control.active());
        assert!(control.observe().is_err());
        assert!(control.execute(mode,&action,true).is_err());
    }
}

#[test]
fn routines_require_matching_bundle_even_for_identical_app_names() {
    let make = |bundle:&str| {
        let mut target = synthetic();
        target.app = "Notes".into();
        Control {target,display:0,bundle:capture::routine_bundle(bundle),mode:Mode::Drive,visible:Arc::new(|| true),
            monitor:Arc::default(),observation:Mutex::default()}
    };
    let original = make("org.example.notes");
    let other = make("org.other.notes");
    assert_eq!(original.target.app, other.target.app);
    assert_eq!(original.bundle_id(),Some("org.example.notes"));
    assert_ne!(original.bundle_id(),other.bundle_id());
    for bundle in [""," ","Notes","no..identity","org.foo\nbar"] {
        assert_eq!(make(bundle).bundle_id(),None);
    }
}

#[test]
fn loss_of_stop_during_preparation_blocks_capture_and_send() {
    use std::sync::{Barrier,atomic::{AtomicBool,AtomicUsize}};
    for stage in ["capture", "send"] {
        for lose_stop in [true,false] {
            let visible = Arc::new(AtomicBool::new(true));
            let visible_now = visible.clone();
            let control = Control {
                target:synthetic(),display:0,bundle:None,mode:Mode::Drive,
                monitor:Arc::default(),observation:Mutex::default(),
                visible:Arc::new(move || visible_now.load(Ordering::Acquire)),
            };
            let barrier = Barrier::new(2);
            let effects = AtomicUsize::new(0);
            std::thread::scope(|scope| {
                let worker = scope.spawn(|| {
                    let initial = control.active();
                    barrier.wait();
                    barrier.wait();
                    assert!(initial);
                    control.commit(stage, || {
                        effects.fetch_add(1,Ordering::Relaxed);
                        Ok(())
                    })
                });
                barrier.wait();
                visible.store(!lose_stop,Ordering::Release);
                barrier.wait();
                assert_eq!(worker.join().unwrap().is_err(),lose_stop);
            });
            assert_eq!(effects.load(Ordering::Relaxed),usize::from(!lose_stop));
            if lose_stop {
                visible.store(true,Ordering::Release);
                assert!(!control.active(), "A stale control must never revive");
            }
        }
    }
}

#[path = "readiness.rs"]
mod readiness;

#[test]
#[ignore = "One authorized nonactivating metadata probe, no permissions requested"]
fn windowless_access_status() {
    use cidre::ax;
    use objc2_app_kit::NSWorkspace;
    assert!(std::env::var("MISA_WINDOWLESS_DIAGNOSTIC").as_deref() == Ok("1"));
    let source = r#"
import AppKit
func signalStatus(_ message:String) {
    print(message)
    fflush(stdout)
}
DispatchQueue.global().asyncAfter(deadline: .now() + 15) { exit(4) }
signalStatus(String(ProcessInfo.processInfo.processIdentifier))
guard readLine() == "inspect" else { exit(1) }
let app = NSApplication.shared
if app.activationPolicy() != .prohibited && !app.setActivationPolicy(.prohibited) {
    signalStatus("policy")
    exit(2)
}
DispatchQueue.main.async {
    guard app.activationPolicy() == .prohibited else { signalStatus("policy"); exit(2) }
    guard !app.isActive else { signalStatus("active"); exit(3) }
    guard !app.windows.contains(where: { $0.isVisible }) else { signalStatus("visible"); exit(5) }
    guard app.windows.isEmpty else { signalStatus("hidden"); exit(6) }
    signalStatus("ready")
    DispatchQueue.global().async { _ = readLine(); exit(0) }
}
RunLoop.main.run()
"#;
    let mut child = Command::new("/usr/bin/swift").args(["-e",source])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    let pid = child.id();
    let stdout = child.stdout.take().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let (tx,rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().take(2) {
            if tx.send(line).is_err() { break; }
        }
    });
    let line = || match rx.recv_timeout(Duration::from_secs(20)) {
        Ok(line) => Ok(Some(line)),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => Ok(None),
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Err("child handshake timed out"),
    };
    let diagnostic = (|| -> Result<(), &'static str> {
        readiness::identity(line()?, pid)?;
        writeln!(stdin,"inspect").map_err(|_| "cannot acknowledge child identity")?;
        readiness::ready(line()?)?;
        let pid = pid as i32;
        let trusted = ax::is_process_trusted();
        let front = objc2::rc::autoreleasepool(|_| NSWorkspace::sharedWorkspace().frontmostApplication()
            .filter(|app| !app.isTerminated()).map(|app| app.processIdentifier()).filter(|p| *p > 0));
        eprintln!("verified_child=true inactive=true windowless=true trusted={trusted} front_available={} child_front={}",
            front.is_some(),front == Some(pid));
        if !trusted || front.is_none() || front == Some(pid) { return Err("unsafe diagnostic state"); }
        let status = |error:Option<cidre::os::Error>| error.map_or(0,|e| e.0.get());
        let app = ax::UiElement::with_app_pid(pid);
        if app.pid().ok() != Some(pid) { return Err("AX child identity mismatch"); }
        let timeout = status(app.set_messaging_timeout_secs(0.25).err());
        let role = status(app.attr_value(ax::attr::role()).err());
        let window = status(app.attr_value(ax::attr::focused_window()).err());
        let focused = ax::UiElement::sys_wide().focused_app();
        let global_status = status(focused.as_ref().err().copied());
        let same = focused.ok().and_then(|a| a.pid().ok()) == front;
        eprintln!("system_ax={global_status} matches_front={same} child_timeout={timeout} child_role={role} child_window={window}");
        Ok(())
    })();
    drop(stdin);
    if diagnostic == Err("child handshake timed out") {
        child.kill().expect("cannot stop timed-out test child");
    }
    let exit = child.wait().unwrap();
    eprintln!("child_exit={:?} reason={}",exit.code(),readiness::exit_reason(exit.code()));
    diagnostic.unwrap();
    assert!(exit.success());
}

#[cfg(all(debug_assertions,feature="assist-fixture"))]
#[test]
fn guard_revocation_prevents_show_and_dispatch() {
    use cidre::cg::EventType as E;
    use monitor::Reason::*;
    for (event,expected) in [(Some(E::MOUSE_MOVED),Event),(Some(E::TAP_DISABLED_BY_TIMEOUT),Disabled),
        (Some(E::TAP_DISABLED_BY_USER_INPUT),Disabled),(None,Disabled),(None,Explicit)] {
        let guard = Arc::new(monitor::Monitor::default());
        let outer = guard.clone();
        let control = Control {target:synthetic(),display:0,bundle:None,mode:Mode::Drive,
            monitor:Arc::default(),observation:Mutex::default(),visible:Arc::new(move || outer.active())};
        assert!(control.active());
        if expected == Explicit { assert!(guard.stop()); } else { assert!(guard.revoke(event)); }
        let mut writes = Vec::new();
        assert!(fixture::show(&guard,&mut writes).is_err());
        assert!(control.commit("send", || {writes.push(1); Ok(())}).is_err());
        assert!(writes.is_empty());
        assert!(!guard.stop() && !guard.revoke(Some(E::MOUSE_MOVED)));
        assert_eq!(guard.reason(),Some(expected));
        assert!(!guard.active() && !control.active());
    }
}

#[cfg(all(debug_assertions,feature="assist-fixture"))]
#[test]
fn guard_revocation_race_retains_only_winner() {
    use monitor::Reason::*;
    let guard = monitor::Monitor::default();
    let barrier = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        let one = scope.spawn(|| {barrier.wait(); guard.revoke(None)});
        barrier.wait();
        let explicit = guard.stop();
        assert_ne!(one.join().unwrap(),explicit);
        assert_eq!(guard.reason(),Some(if explicit {Explicit} else {Disabled}));
    });
    assert!(!guard.active());
}

#[test]
fn stop_rejects_fresh_observation_before_target_lookup() {
    for mode in [Mode::Background,Mode::Drive] {
        let control = Control {target:synthetic(),display:0,bundle:None,mode,
            visible:Arc::new(|| true),monitor:Arc::default(),observation:Mutex::default()};
        control.observation.lock().unwrap().at = Some(Instant::now());
        assert!(control.active());
        control.stop();
        // Never attempt OS lookup if a broken Stop leaves the controller active.
        assert!(!control.active());
        let click = Action::Click{x:0.5,y:0.5};
        assert_eq!(control.execute(mode,&click,true).unwrap_err(),"Control stopped [monitor-before].");
    }
}

#[test]
fn stop_revokes_scroll_with_execution_lock_and_native_read_outstanding() {
    let control = Control {target:synthetic(),display:0,bundle:None,mode:Mode::Drive,
        monitor:Arc::default(),observation:Mutex::default(),visible:Arc::new(|| true)};
    let bar = scroll::Bar {bounds:None,value:0.,writable:false,increment:false,decrement:false};
    let plan = bar.plan(100,|down| Ok(vec![scroll::Page{id:7,down}])).unwrap();
    let (entered,read) = std::sync::mpsc::channel();
    let (resume,blocked) = std::sync::mpsc::channel();
    let ctl = &control;
    std::thread::scope(|scope| {
        let worker = scope.spawn(move || {
            let _execution = ctl.observation.lock().unwrap();
            plan.apply(|_| 0,|| {
                entered.send(()).unwrap();
                blocked.recv_timeout(Duration::from_secs(2)).unwrap();
                Some(0.2)
            },|| ctl.active(),|| panic!("verified after Stop"),|| Duration::ZERO,|_| panic!("polled after Stop"))
        });
        read.recv_timeout(Duration::from_secs(2)).unwrap();
        control.stop();
        assert!(!control.active());
        resume.send(()).unwrap();
        assert!(worker.join().unwrap().is_err());
    });
}
