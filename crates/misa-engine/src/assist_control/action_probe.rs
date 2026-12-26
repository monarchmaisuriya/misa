//! Explicit fixture entry. Never launches the recorder, menu or provider.
#[cfg(all(debug_assertions, target_os = "macos", feature = "assist-fixture"))]
fn main() {
    use dispatch2::DispatchQueue;
    use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy as Policy};
    use objc2_foundation::MainThreadMarker;
    use std::time::Duration;

    if std::env::var("MISA_ASSIST_ACTION_PROBE").as_deref() != Ok("1") { return; }
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let main = MainThreadMarker::new().expect("AppKit requires main thread");
    let app = NSApplication::sharedApplication(main);
    // Only the child may become active. The caller has no UI of its own.
    assert!(app.activationPolicy() == Policy::Prohibited || app.setActivationPolicy(Policy::Prohibited));
    let (tx,rx) = std::sync::mpsc::channel();
    DispatchQueue::main().exec_async(move || {
        let app = NSApplication::sharedApplication(MainThreadMarker::new().unwrap());
        let safe = !app.isActive() && app.activationPolicy() == Policy::Prohibited && app.windows().count() == 0;
        let _ = tx.send(safe);
    });
    let (finish,watch) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || {
        if watch.recv_timeout(Duration::from_secs(40)).is_err() {
            eprintln!("Caller deadline exceeded");
            std::process::exit(2);
        }
    });
    std::thread::spawn(move || {
        let code = if rx.recv_timeout(Duration::from_secs(4)) == Ok(true) {
            eprintln!("Caller AppKit main loop ready and inactive");
            let task = runtime.spawn(async { misa_engine::assist_control::isolated_window_actions() });
            if runtime.block_on(task).is_ok() { 0 } else { 1 }
        } else {
            eprintln!("Caller did not reach safe main-loop state");
            2
        };
        let _ = finish.send(());
        std::process::exit(code);
    });
    app.run();
    std::process::exit(2);
}

#[cfg(not(all(debug_assertions, target_os = "macos", feature = "assist-fixture")))]
fn main() {}
