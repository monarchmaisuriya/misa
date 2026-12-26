//! Explicit diagnostic only. Compare one worker before and after a caller main queue tick.
#[cfg(all(debug_assertions, target_os = "macos", feature = "assist-fixture"))]
mod readiness;

#[cfg(all(debug_assertions, target_os = "macos", feature = "assist-fixture"))]
fn main() {
    if std::env::var("MISA_ASSIST_AX_LOOP").as_deref() == Ok("1") {
        probe::run();
    }
}

#[cfg(not(all(debug_assertions, target_os = "macos", feature = "assist-fixture")))]
fn main() {}

#[cfg(all(debug_assertions, target_os = "macos", feature = "assist-fixture"))]
mod probe {
    use super::readiness;
    use cidre::{ax, cf};
    use dispatch2::DispatchQueue;
    use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy as Policy, NSWorkspace};
    use objc2_foundation::{MainThreadMarker, NSDate, NSRunLoop};
    use std::io::{self, BufRead, BufReader, Write};
    use std::process::{Command, Stdio};
    use std::sync::mpsc::{self, Receiver};
    use std::thread;
    use std::time::{Duration, Instant};

    type Check<T> = Result<T, &'static str>;
    type Lines = Receiver<io::Result<String>>;

    fn line(rx: &Lines) -> Check<Option<io::Result<String>>> {
        match rx.recv_timeout(Duration::from_secs(5)) {
            Ok(line) => Ok(Some(line)),
            Err(mpsc::RecvTimeoutError::Disconnected) => Ok(None),
            Err(mpsc::RecvTimeoutError::Timeout) => Err("child deadline"),
        }
    }

    // Both processes timestamp with the same system uptime clock. Only the
    // relative ordering of heartbeats leaves this function and sample().
    fn clock() -> u64 {
        #[allow(deprecated)]
        unsafe { libc::mach_absolute_time() }
    }

    fn heartbeat(rx: &Lines, since: u64, lower: u64) -> Check<(u64, usize)> {
        let mut preceding = 0;
        loop {
            let text = line(rx)?.ok_or("lost child")?.map_err(|_| "child pipe")?;
            let tick = text.parse::<u64>().map_err(|_| "child no longer safe")?;
            if tick > since { return Ok((tick,preceding)); }
            if tick >= lower { preceding += 1; }
        }
    }

    fn sample(pid: i32, rx: &Lines, running: bool) -> Check<bool> {
        let trusted = ax::is_process_trusted();
        let front = objc2::rc::autoreleasepool(|_| NSWorkspace::sharedWorkspace().frontmostApplication()
            .filter(|a| !a.isTerminated()).map(|a| a.processIdentifier()).filter(|p| *p > 0));
        let child = ax::UiElement::with_app_pid(pid);
        let identity = child.pid().ok() == Some(pid);
        eprintln!("caller_loop={running} trusted={trusted} front_available={} child_front={} identity={identity}",
            front.is_some(),front == Some(pid));
        if !trusted || !identity || front.is_none() || front == Some(pid) { return Err("unsafe state"); }
        child.set_messaging_timeout_secs(0.25).map_err(|_| "AX timeout setting failed")?;
        let (before,_) = heartbeat(rx,clock(),0)?;
        let start = clock();
        let answer = child.attr_value(ax::attr::role());
        let end = clock();
        let (after,during) = heartbeat(rx,end,start)?;
        let status = answer.as_ref().err().map_or(0,|e| e.0.get());
        let expected = answer.is_ok_and(|role| role.get_type_id() == cf::String::type_id()
            && role.equal(ax::role::app()));
        let bracketed = before <= start && end < after;
        eprintln!("caller_loop={running} bracketed={bracketed} in_call_tick={} ax_status={status} expected_role={expected}",during > 0);
        if !bracketed { return Err("invalid heartbeat order"); }
        Ok(expected)
    }

    fn worker(start_loop: mpsc::Sender<()>) -> Check<[bool;2]> {
        let mut child = Command::new("/usr/bin/swift").args(["-e",include_str!("LoopChild.swift")])
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()
            .map_err(|_| "child launch failed")?;
        let pid = child.id();
        let mut input = child.stdin.take().unwrap();
        let output = child.stdout.take().unwrap();
        let (tx,rx) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(output).lines() {
                if tx.send(line).is_err() { break; }
            }
        });
        let result = (|| {
            readiness::identity(line(&rx)?,pid)?;
            writeln!(input,"inspect").map_err(|_| "cannot acknowledge identity")?;
            readiness::ready(line(&rx)?)?;
            let waiting = sample(pid as i32,&rx,false)?;
            let (tick,confirmed) = mpsc::channel();
            DispatchQueue::main().exec_async(move || { let _ = tick.send(()); });
            start_loop.send(()).map_err(|_| "lost caller")?;
            confirmed.recv_timeout(Duration::from_secs(2)).map_err(|_| "no caller loop tick")?;
            let pumping = sample(pid as i32,&rx,true)?;
            Ok([waiting,pumping])
        })();
        drop(input);
        if result == Err("child deadline") { child.kill().map_err(|_| "child cleanup failed")?; }
        let status = child.wait().map_err(|_| "child wait failed")?;
        eprintln!("child_exit={:?} reason={}",status.code(),readiness::exit_reason(status.code()));
        let values = result?;
        if !status.success() { return Err("child failed"); }
        Ok(values)
    }

    pub fn run() {
        let main = MainThreadMarker::new().expect("AppKit main thread required");
        let app = NSApplication::sharedApplication(main);
        assert!(app.activationPolicy() == Policy::Prohibited || app.setActivationPolicy(Policy::Prohibited));
        let safe = || app.activationPolicy() == Policy::Prohibited && !app.isActive() && app.windows().count() == 0;
        assert!(safe());
        app.finishLaunching();
        assert!(safe());
        let (start,ready) = mpsc::channel();
        let deadline = Instant::now() + Duration::from_secs(20);
        let task = thread::spawn(move || worker(start));
        let phase = ready.recv_timeout(Duration::from_secs(12));
        assert!(!matches!(phase,Err(mpsc::RecvTimeoutError::Timeout)), "caller start timed out");
        if phase.is_ok() {
            while !task.is_finished() {
                assert!(safe() && Instant::now() < deadline);
                objc2::rc::autoreleasepool(|_| NSRunLoop::currentRunLoop()
                    .runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.002)));
            }
        }
        let result = task.join().unwrap().unwrap();
        assert!(safe());
        assert_eq!(result,[true,true],"Expected AXApplication for both caller states");
    }
}
