//! Opt-in main-thread AppKit fixture. Never connects to a running recorder.
#[cfg(all(feature="assist-fixture", debug_assertions, target_os="macos"))]
fn main() {
    use misa_engine::{assist,assist_overlay};
    use std::sync::atomic::{AtomicUsize,Ordering};
    static TICKS:AtomicUsize=AtomicUsize::new(0);
    use objc2::{MainThreadOnly,define_class,msg_send,sel,runtime::AnyObject};
    use objc2_app_kit::{NSApplication,NSApplicationActivationPolicy,NSWindowOcclusionState,NSEventMask};
    use objc2_foundation::{MainThreadMarker,NSObject,NSTimer,NSDate,NSDefaultRunLoopMode};
    use std::time::{Duration,Instant};

    if std::env::var("MISA_ASSIST_FIXTURE").as_deref()!=Ok("1") { return; }
    let mtm=MainThreadMarker::new().expect("run with harness=false");
    let app=NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    app.finishLaunching();
    let frames=assist_overlay::test_motion(mtm);
    for (name,bytes) in ["idle.pdf","flight.pdf"].into_iter().zip(frames) {
        assert!(bytes.starts_with(b"%PDF"));
        if let Some(dir)=std::env::var_os("MISA_ASSIST_PREVIEW") {
            use std::io::Write;
            let path=std::path::PathBuf::from(dir).join(name);
            std::fs::File::create_new(path).unwrap().write_all(&bytes).unwrap();
        }
    }
    println!("Offscreen hint, flight, click-through, lower level and reduced motion passed");
    define_class!(
        // SAFETY: the timer invokes its retained target on this thread.
        #[unsafe(super = NSObject)]
        #[thread_kind = MainThreadOnly]
        struct AssistTrial;

        impl AssistTrial {
            #[unsafe(method(tick:))]
            fn tick(&self, _timer:&AnyObject) { TICKS.fetch_add(1,Ordering::Relaxed); assist::test_tick(); }
        }
    );
    // SAFETY: standard NSObject initializer and the selector above.
    let target:objc2::rc::Retained<AssistTrial>=unsafe { msg_send![AssistTrial::alloc(mtm),init] };
    let timer=unsafe {
        NSTimer::scheduledTimerWithTimeInterval_target_selector_userInfo_repeats(
            assist::TICK_SECONDS,&target,sel!(tick:),None,true)
    };
    let pump=|| {
        let until=NSDate::dateWithTimeIntervalSinceNow(0.002);
        // SAFETY: Foundation provides the process-lifetime default run-loop mode.
        let mode=unsafe {NSDefaultRunLoopMode};
        if let Some(event)=app.nextEventMatchingMask_untilDate_inMode_dequeue(NSEventMask::Any,Some(&until),mode,true) {
            app.sendEvent(&event);
        }
        app.updateWindows();
    };
    let mut max_revoke=Duration::ZERO;
    let mut max_clear=Duration::ZERO;
    for _ in 0..10 {
        objc2::rc::autoreleasepool(|_| {
            assert!(assist::test_start().active);
            let prepare=Instant::now();
            let bar=loop {
                if let Some((bar,true))=assist_overlay::test_bar() { break bar; }
                if prepare.elapsed()>=Duration::from_secs(3) {
                    let windows:Vec<_>=app.windows().iter().map(|w|(w.frame().size,w.isVisible())).collect();
                    let panel=assist_overlay::test_bar().map(|(w,ok)|(w.frame(),w.isVisible(),w.isOnActiveSpace(),ok));
                    panic!("Stop unavailable after {} ticks, windows {windows:?}, panel {panel:?}",TICKS.load(Ordering::Relaxed));
                }
                pump();
            };
            app.updateWindows();
            println!("Visible Stop at tick {}, panel {:?}",TICKS.load(Ordering::Relaxed),bar.frame().size);
            bar.displayIfNeeded();
            while !bar.occlusionState().contains(NSWindowOcclusionState::Visible) {
                assert!(prepare.elapsed()<Duration::from_secs(3),"Stop panel did not become unoccluded before admission");
                assert!(!app.isActive() && !bar.isKeyWindow(),"fixture activated while awaiting visibility");
                pump();
            }
            assert!(bar.isOnActiveSpace() && !bar.isKeyWindow());
            assert_eq!(bar.frame().size,objc2_foundation::NSSize::new(329.,55.));
            let start=Instant::now();
            assist::dispatch(serde_json::json!({"op":"stop"}));
            let stopped=assist::test_state();
            assert!(!stopped.active);
            max_revoke=max_revoke.max(start.elapsed());
            assist::test_release();
            while bar.isVisible() && start.elapsed()<Duration::from_millis(250) { pump(); }
            app.updateWindows();
            assert!(!bar.isVisible());
            max_clear=max_clear.max(start.elapsed());
        });
    }
    timer.invalidate();
    println!("10 synthetic Stop trials. Max dispatch to revocation {max_revoke:?}, to rendered clearance {max_clear:?}");
    assert!(max_revoke<=Duration::from_millis(100));
    assert!(max_clear<=Duration::from_millis(250));
}

#[cfg(not(all(feature="assist-fixture", debug_assertions, target_os="macos")))]
fn main() {}
