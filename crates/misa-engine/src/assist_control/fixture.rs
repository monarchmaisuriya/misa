use super::*;
use std::io::{BufRead,BufReader,Write};
use std::process::{Command,Stdio};

pub(super) fn show(guard:&monitor::Monitor, input:&mut impl Write) -> Result<(),String> {
    if !guard.active() { return Err(format!("Guard revoked before show: {:?}",guard.reason())); }
    writeln!(input,"show").map_err(|_| "Child unavailable before show.".into())
}

fn verify_pending_stop<T:PartialEq>(expected:&(Action,T), staged:Result<(),String>,
    approval:&gate::Gate<(Action,T)>, pending:bool, observation:Option<Instant>,
    stop_and_check:impl FnOnce()->bool, confirm:impl FnOnce()->Result<(),String>) -> Result<(),String> {
    let stored = approval.0.as_ref().is_some_and(|(proposal,at)|
        proposal == expected && at.elapsed() < Duration::from_secs(10));
    let fresh = observation.is_some_and(|at| at.elapsed() <= Duration::from_secs(40));
    if staged.err().as_deref() != Some("confirmation_required") || !pending || !fresh || !stored {
        return Err("Click was not staged for this exact action.".into());
    }
    if !stop_and_check() { return Err("Stop did not revoke the controller safely.".into()); }
    if confirm().err().as_deref() != Some("Control stopped [monitor-before].") {
        return Err("Confirmation was not rejected by Stop.".into());
    }
    Ok(())
}

thread_local! {
    static EXPECTED: std::cell::RefCell<Option<access::Identity>> = const { std::cell::RefCell::new(None) };
    static PRESS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    static READBACK: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

fn claim<T:PartialEq>(expected:&mut Option<T>, actual:&T) -> bool {
    expected.take().as_ref() == Some(actual)
}

pub(super) fn check_scroll_recipient(actual:&access::Identity) {
    assert!(EXPECTED.with(|slot| claim(&mut *slot.borrow_mut(),actual)),
        "Missing, changed or consumed scroll recipient");
}

pub(super) fn mark_dispatch() {
    assert_eq!(PRESS.get(),0,"Duplicate scroll dispatch");
    PRESS.set(cidre::mach::abs_time());
}

pub(super) fn mark_readback() {
    if READBACK.get()==0 { READBACK.set(cidre::mach::abs_time()); }
}

#[derive(Clone,Copy,Debug)]
struct Timing {
    armed:u64,
    press:u64,
    readback:u64,
    immediate:u64,
    deadline:u64,
    first:u64,
}

impl Timing {
    fn consistent(self, immediate:f64, peak:f64) -> bool {
        self.armed > 0 && self.armed < self.press && self.press < self.readback
            && self.readback < self.immediate && self.immediate < self.deadline
            && if peak == 0. {
                self.first == 0
            } else {
                self.press < self.first && self.first < self.deadline
                    && if immediate > 0. { self.first <= self.immediate } else { self.first > self.immediate }
            }
    }
}

fn evidence(timing:Timing,valid:bool, beats:usize, immediate:f64, peak:f64, last:f64, ax:f64) -> &'static str {
    if !timing.consistent(immediate,peak) || !valid || beats < 10
        || ![immediate,peak,last,ax].iter().all(|v| v.is_finite() && *v >= 0.)
        || peak < immediate.max(last) || (last > 0.) != (ax > 0.) {
        "inconclusive"
    } else if last > 0. {
        if immediate > 0. { "immediate" } else { "delayed" }
    } else if peak > 0. {
        "transient"
    } else {
        "no observed movement"
    }
}

pub(super) fn bar_matches<T:PartialEq>(owner:(i32,u32), ids:(Option<&str>,Option<&str>,&str),
    links:(&T,&T), height:f64, rendered:[f64;4], local:[[f64;4];3], remote:[[f64;4];2]) -> bool {
    let (pid,window) = owner;
    if ids.0 != Some(ids.2) || ids.0 != Some(format!("assist-bar-{pid}-{window}").as_str())
        || ids.1 != Some(format!("assist-area-{pid}-{window}").as_str())
        || links.0 != links.1 || !height.is_finite() || height <= 0. {
        return false;
    }
    let [view,ax,helper] = local.map(|[x,y,w,h]| [x,height-(y+h),w,h]);
    let [x,y,w,h] = rendered;
    // Only this fixture's accessibility frame extends one point past each view edge.
    rendered.iter().chain(ax.iter()).all(|v| v.is_finite()) && w > 0. && h > w
        && view == rendered && helper == rendered
        && ax == [x-1.,y-1.,w+2.,h+2.]
        && remote[0] == ax && remote[1] == ax
}

pub fn isolated_window_actions() {
    assert_eq!(std::env::var("MISA_ASSIST_ACTION_PROBE").as_deref(),Ok("1"));
    let guard = Arc::new(monitor::Monitor::default());
    monitor::install(guard.clone(), Arc::new(|| {})).unwrap();
    struct Disarm(Arc<monitor::Monitor>);
    impl Drop for Disarm {
        fn drop(&mut self) {
            self.0.stop();
            eprintln!("Outer guard first stop: {:?}",self.0.reason());
        }
    }
    let _guard = Disarm(guard.clone());
    assert!(guard.active());
    let mut child = Command::new("/usr/bin/swift")
        .args(["-e",include_str!("Fixture.swift")])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let stdout = child.stdout.take().unwrap();
    let (tx,rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            if tx.send(line).is_err() { break; }
        }
    });
    let read = |limit:Duration| {
        let until = Instant::now()+limit;
        loop {
            assert!(guard.active() && Instant::now() < until, "Revocation or child deadline");
            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(line) => return line.unwrap(),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                Err(_) => panic!("Child disconnected"),
            }
        }
    };
    let pid = child.id() as i32;
    assert!(read(Duration::from_secs(8)) == pid.to_string(), "Child identity mismatch");
    let mut input = child.stdin.take().unwrap();
    show(&guard,&mut input).unwrap();
    let first = read(Duration::from_secs(8));
    let mut words = first.split_whitespace();
    let window_id = words.next().unwrap().parse().unwrap();
    let x = words.next().unwrap().parse().unwrap();
    let y = words.next().unwrap().parse().unwrap();
    let expected: (i32,i32,u32,u32) = (words.next().unwrap().parse().unwrap(),
        words.next().unwrap().parse().unwrap(), words.next().unwrap().parse().unwrap(),
        words.next().unwrap().parse().unwrap());
    let target = capture::fixture(pid,window_id).unwrap();
    assert!(guard.active(), "Input during fixture activation");
    assert!(expected == (target.x,target.y,target.width,target.height),
        "AppKit and selected window disagree on initial geometry");
    for (index,mode) in [Mode::Background,Mode::Drive,Mode::Background,Mode::Drive].into_iter().enumerate() {
        let mut snapshot = |op:&str| {
            writeln!(input,"{op}").unwrap();
            let line = read(Duration::from_secs(8));
            let fields = line.split_whitespace().collect::<Vec<_>>();
            assert_eq!(&fields[3..], &["true","true","true"], "cursor, key window, focused field");
            (fields[0].parse::<usize>().unwrap(),fields[1].parse::<bool>().unwrap(),fields[2].parse::<f64>().unwrap())
        };

        assert!(guard.active());
        let outer = guard.clone();
        let control = start(target.clone(),mode,Arc::new(|| {}),Arc::new(move || outer.active())).unwrap_or_else(|e| {
            panic!("Setup: {e} outer guard active={}",guard.active())
        });
        assert!(guard.active());
        let before = snapshot(if index == 0 { "check" } else { "next" });
        assert_eq!(before,(index.min(2),false,0.));
        let observe_child = || {
            assert!(capture::fixture(pid,window_id).unwrap() == target, "Fixture changed");
            assert!(guard.active());
            control.observe().unwrap_or_else(|stage| {
                panic!("Observation failed: {stage} guard={} controller={}",guard.active(),control.active())
            });
            {
                let state = control.observation.lock().unwrap();
                let focus = state.front.as_ref().expect("Missing fixture observation");
                assert!(focus.0 == pid, "Fixture lost foreground before action");
                let field = focus.2.as_ref().expect("Fixture Accessibility field unavailable");
                assert!(field.belongs_to_fixture(pid,window_id), "Wrong focused field");
                eprintln!("{mode:?} observed exact child, window and focused field");
            }
            assert!(guard.active() && control.active());
        };
        if index >= 2 {
            observe_child();
            let focus = control.observation.lock().unwrap().front.clone().unwrap();
            let verify = || {
                assert!(guard.active() && control.active());
                assert!(capture::fixture(pid,window_id).unwrap() == target);
                assert!(gate::same_focus(&focus,&access::focus(&target,mode).unwrap()));
                assert!(guard.active() && control.active());
            };
            writeln!(input,"arm").unwrap();
            let numbers = |line:String| line.split_whitespace().map(|v|v.parse::<f64>().unwrap()).collect::<Vec<_>>();
            let arm = read(Duration::from_secs(2));
            let (geometry,armed) = arm.rsplit_once(' ').unwrap();
            let geo = numbers(geometry.to_owned());
            eprintln!("rendered top-left xywh, document/clip/primary heights, AppKit view/localAX/helper xywh, travel, y={geo:?}");
            assert!(geo.len()==21 && geo.iter().all(|v|v.is_finite()) && geo[2]>0. && geo[3]>geo[2]
                && geo[4]>geo[5] && geo[5]>0. && geo[19]>0. && geo[20]==0.);
            verify();
            let action = Action::Scroll{dy:100};
            let bar = access::resolve(&target,mode,&action).unwrap();
            let initial = bar.fixture_bar(&target,&geo);
            assert_eq!(initial,0.,"Scrollbar was not reset");
            assert_eq!((PRESS.get(),READBACK.get()),(0,0));
            EXPECTED.with(|slot| assert!(slot.borrow_mut().replace(bar.identity.clone()).is_none()));
            let result = control.execute(mode,&action,false);
            let finished = cidre::mach::abs_time();
            eprintln!("{mode:?} single scroll result={result:?} finished={finished}");
            assert!(EXPECTED.with(|slot| slot.borrow().is_none()), "No dispatch");
            assert!(guard.active() && control.active());
            writeln!(input,"measure").unwrap();
            let sample = read(Duration::from_secs(1));
            let (y,tick) = sample.split_once(' ').unwrap();
            let immediate = y.parse::<f64>().unwrap();
            verify();
            let report = read(Duration::from_millis(1250));
            let parts = report.split_whitespace().collect::<Vec<_>>();
            assert_eq!(parts.len(),8);
            let timing = Timing {
                armed:armed.parse().unwrap(), press:PRESS.get(), readback:READBACK.get(),
                immediate:tick.parse().unwrap(), first:parts[6].parse().unwrap(), deadline:parts[7].parse().unwrap(),
            };
            verify();
            let last = bar.fixture_bar(&target,&geo);
            verify();
            let diagnosis = evidence(timing,parts[5]=="true",parts[2].parse().unwrap(),immediate,
                parts[1].parse().unwrap(),parts[0].parse().unwrap(),last-initial);
            eprintln!("{mode:?} Mach ticks {timing:?} initial AX={initial} post-execute y={immediate} final y/peak/beats/gap/elapsed/valid/first/end={report} final AX={last} {diagnosis}");
            result.unwrap();
            assert_eq!(diagnosis,"immediate","No sustained child movement after confirmation");
            assert!(timing.readback < finished && finished < timing.immediate && timing.first <= finished);
            assert_eq!(parts[0].parse::<f64>().unwrap(),parts[1].parse::<f64>().unwrap(),"Child movement reversed");
            control.stop();
            assert!(!control.active() && guard.active());
            PRESS.set(0);
            READBACK.set(0);
            continue;
        }
        for action in [Action::Click{x,y}, Action::Type{text:"Fixture".into()}] {
            observe_child();
            let result = control.execute(mode,&action,false);
            assert_eq!(result.unwrap_err(),"confirmation_required");
            assert!(capture::fixture(pid,window_id).unwrap() == target);
            assert!(guard.active() && control.active());
            control.execute(mode,&action,true).unwrap();
            let after = snapshot("check");
            assert!(control.execute(mode,&action,true).is_err());
            assert!(guard.active() && control.active());
            assert_eq!(after.0,index+1);
            assert_eq!(after.1,!matches!(action,Action::Click{..}));
            assert_eq!(after.2,before.2);
            eprintln!("{mode:?} before={before:?} after={after:?} cursor and focus unchanged");
        }
        assert!(guard.active() && control.active());
        observe_child();
        let pending = Action::Click{x,y};
        let stopped = snapshot("check");
        let expected = (pending.clone(),access::resolve(&target,mode,&pending).unwrap().identity);
        let staged = control.execute(mode,&pending,false);
        assert_eq!(snapshot("check"),stopped);
        assert!(capture::fixture(pid,window_id).unwrap() == target);
        assert!(guard.active() && control.active());
        let (proposal,at) = {
            let state = control.observation.lock().unwrap();
            (gate::Gate(state.approval.0.clone()),state.at)
        };
        verify_pending_stop(&expected,staged,&proposal,control.monitor.pending.load(Ordering::Acquire),at,|| {
            control.stop();
            !control.active() && guard.active()
        },|| control.execute(mode,&pending,true)).unwrap();
        assert_eq!(snapshot("check"),stopped);
        assert!(guard.active());
        eprintln!("{mode:?} replay and post-Stop effects rejected");
    }
    drop(input);
    assert!(child.wait().unwrap().success());
}

#[test]
fn stop_proof_rejects_missing_wrong_or_stale_approval_and_noop_stop() {
    use std::cell::Cell;
    let click = Action::Click{x:0.3,y:0.4};
    let other = Action::Click{x:0.6,y:0.4};
    let expected = (click.clone(),1);
    let now = Instant::now();
    let old = now - Duration::from_secs(41);
    for fault in ["missing","wrong-click","wrong-target","no-flag","stale","expired","no-stage",
        "noop","replay","valid"] {
        let valid = fault == "valid";
        let mut proposal = gate::Gate::default();
        let stored = match fault {
            "wrong-click" => (other.clone(),1),
            "wrong-target" => (click.clone(),2),
            _ => expected.clone(),
        };
        let stage = proposal.authorize(stored,true,false,if fault=="expired" {old} else {now});
        if fault == "missing" { proposal.0 = None; }
        let stage = if fault=="no-stage" { Ok(()) } else { stage };
        let at = Some(if fault=="stale" {old} else {now});
        let stopped = Cell::new(false);
        let mut confirmations = 0;
        let mut sends = 0;
        let result = verify_pending_stop(&expected,stage,&proposal,fault!="no-flag",at,|| {
            stopped.set(fault!="noop");
            stopped.get()
        },|| {
            confirmations += 1;
            if !stopped.get() { sends += 1; return Ok(()); }
            if fault=="replay" { return Err("No current observation [observation-missing].".into()); }
            gate::monitor_active(false,"before")
        });
        assert_eq!(result.is_ok(),valid);
        assert_eq!(confirmations,usize::from(valid || fault=="replay"));
        assert_eq!(sends,0);
    }
}

#[test]
fn measurement_distinguishes_late_transient_and_unusable_samples() {
    let trace = |geometry,beats,immediate,peak,last,ax| {
        let first = if peak == 0. {0} else if immediate > 0. {25} else {55};
        let timing = Timing{armed:10,press:20,readback:30,immediate:40,deadline:60,first};
        evidence(timing,geometry,beats,immediate,peak,last,ax)
    };
    assert_eq!(trace(true,15,0.,0.,0.,0.),"no observed movement");
    assert_eq!(trace(true,15,0.,5.,5.,0.1),"delayed");
    assert_eq!(trace(true,15,3.,5.,5.,0.1),"immediate");
    assert_eq!(trace(true,15,0.,5.,0.,0.),"transient");
    for bad in [trace(false,15,0.,0.,0.,0.),trace(true,0,0.,0.,0.,0.),
        trace(true,15,0.,2.,2.,0.),trace(true,15,0.,0.,0.,0.5),
        trace(true,15,0.,f64::NAN,0.,0.),trace(true,15,0.,0.,-1.,0.)] {
        assert_eq!(bad,"inconclusive");
    }
}

#[test]
fn timing_rejects_prepress_missing_and_contradictory_movement() {
    let timing = Timing{armed:10,press:20,readback:30,immediate:40,deadline:60,first:15};
    for t in [timing,Timing{first:0,..timing},Timing{first:20,..timing},Timing{first:61,..timing},
        Timing{press:0,first:25,..timing},Timing{readback:41,first:25,..timing},
        Timing{armed:21,first:25,..timing},Timing{deadline:35,first:25,..timing}] {
        assert_eq!(evidence(t,true,15,0.,3.,0.,0.),"inconclusive");
        assert_eq!(evidence(t,true,15,3.,3.,3.,0.2),"inconclusive");
    }
    assert_eq!(evidence(Timing{first:50,..timing},true,15,3.,3.,3.,0.2),"inconclusive");
    assert_eq!(evidence(Timing{first:25,..timing},true,15,0.,3.,3.,0.2),"inconclusive");
    assert_eq!(evidence(Timing{first:25,..timing},true,15,0.,0.,0.,0.),"inconclusive");
}

#[test]
fn scroll_recipient_is_mandatory_and_consumed_once() {
    let mut expected = Some(7);
    assert!(claim(&mut expected,&7));
    assert!(!claim(&mut expected,&7));
    let mut changed = Some(8);
    assert!(!claim(&mut changed,&7));
    assert!(!claim(&mut changed,&8));
}

#[test]
fn scroller_geometry_accepts_the_measured_accessibility_edges() {
    let view = [433.,60.,17.,220.];
    let local_ax = [432.,59.,19.,222.];
    let remote = [432.,619.,19.,222.];
    assert!(bar_matches((42,7),(Some("assist-bar-42-7"),Some("assist-area-42-7"),"assist-bar-42-7"),
        (&11,&11),900.,[433.,620.,17.,220.],[view,local_ax,view],[remote,remote]),
        "measured one-point expansion rejected");
}

#[test]
fn scroller_geometry_rejects_shifted_or_inconsistent_sources() {
    let view = [-30.25,-500.5,17.,220.];
    let ax = [-31.25,-501.5,19.,222.];
    let remote = [-31.25,1179.5,19.,222.];
    let valid = |h,local,helper,frame,parts| bar_matches((42,7),
        (Some("assist-bar-42-7"),Some("assist-area-42-7"),"assist-bar-42-7"),
        (&11,&11),h,[-30.25,1180.5,17.,220.],[view,local,helper],[frame,parts]);
    assert!(valid(900.,ax,view,remote,remote));
    assert!(!valid(901.25,ax,view,remote,remote));
    assert!(!valid(900.,ax,[-29.25,-500.5,17.,220.],remote,remote));
    let shifted = [-30.25,1179.5,19.,222.];
    let asymmetric = [-31.25,1179.5,18.,222.];
    assert!(!valid(900.,ax,view,shifted,remote));
    assert!(!valid(900.,ax,view,remote,shifted));
    assert!(!valid(900.,ax,view,asymmetric,remote));
    assert!(!valid(900.,ax,view,remote,asymmetric));
    assert!(!valid(900.,[-30.25,-501.5,19.,222.],view,shifted,shifted));
    assert!(!valid(900.,[-31.25,-501.5,18.,222.],view,asymmetric,asymmetric));
    assert!(!valid(900.,ax,view,remote,[-31.25,1179.5,19.,100.]));
    assert!(!valid(900.,ax,view,remote,[-31.25,1179.5,0.,222.]));
    assert!(!valid(900.,ax,view,remote,[f64::NAN,1179.5,19.,222.]));
    assert!(!valid(900.,ax,view,remote,[-31.25,1179.5,19.,f64::INFINITY]));
    assert!(!valid(900.,ax,view,remote,[-62.5,2359.,38.,444.]));
}

#[test]
fn scroller_geometry_requires_current_ids_and_same_linked_element() {
    let view = [433.,60.,17.,220.];
    let remote = [432.,619.,19.,222.];
    let valid = |bar,area,cached,linked| bar_matches((42,7),(bar,area,cached),(&11,&linked),
        900.,[433.,620.,17.,220.],[view,[432.,59.,19.,222.],view],[remote,remote]);
    let bar = "assist-bar-42-7";
    let area = Some("assist-area-42-7");
    assert!(valid(Some(bar),area,bar,11));
    assert!(!valid(None,area,bar,11));
    assert!(!valid(Some(bar),None,bar,11));
    assert!(!valid(area,Some(bar),bar,11));
    assert!(!valid(Some("assist-bar-42-8"),area,bar,11));
    assert!(!valid(Some(bar),Some("assist-area-41-7"),bar,11));
    assert!(!valid(Some(bar),area,"assist-bar-42-8",11));
    assert!(!valid(Some(bar),area,bar,12));
}
