//! Loads the test plugin in `tests/guest` and checks that each way a plugin
//! can misbehave fails only that call, with a reason that names the limit.

use misa_wasm::{check_all, load_plugin, HostCall, Runtime};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

const MISA_TOOLS: &[&str] = &["search", "timeline", "get_note"];

/// Builds the test plugin once per test run.
fn guest_wasm() -> &'static Path {
    static WASM: OnceLock<PathBuf> = OnceLock::new();
    WASM.get_or_init(|| {
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/guest/Cargo.toml");
        let target_dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("misa-test-guest");
        let status = Command::new(env!("CARGO"))
            .args(["build", "--offline", "--locked", "--release", "--target", "wasm32-wasip2"])
            .arg("--manifest-path")
            .arg(&manifest)
            .arg("--target-dir")
            .arg(&target_dir)
            .status()
            .expect("running cargo for the test plugin");
        assert!(status.success(), "the test plugin did not build");
        target_dir.join("wasm32-wasip2/release/misa_test_guest.wasm")
    })
}

const TOOLS: &[&str] = &["echo", "not-allowed", "fail", "panic", "loop", "sleep", "alloc", "read-file", "env", "big"];

fn manifest_text(id: &str, uses: &[&str]) -> String {
    let mut text = format!("id = \"{id}\"\nname = \"Test plugin\"\nversion = \"0.1.0\"\nuses = {uses:?}\n");
    for tool in TOOLS {
        text.push_str(&format!(
            "\n[[tools]]\nname = \"{tool}\"\ndescription = \"test tool\"\ninput_schema = {{ type = \"object\" }}\n"
        ));
    }
    text
}

/// Writes `<root>/<id>/manifest.toml` and `plugin.wasm`.
fn install(root: &Path, id: &str, manifest: &str) -> PathBuf {
    let dir = root.join(id);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("manifest.toml"), manifest).unwrap();
    std::fs::copy(guest_wasm(), dir.join("plugin.wasm")).unwrap();
    dir
}

fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("outside-plugins").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A host that records every Misa tool call and answers with a fixed text.
fn recording_host() -> (HostCall, Arc<Mutex<Vec<(String, String)>>>) {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let seen = calls.clone();
    let host: HostCall = Arc::new(move |tool: String, input: String| {
        seen.lock().unwrap().push((tool, input));
        Box::pin(async { Ok("[]".to_string()) })
    });
    (host, calls)
}

fn test_plugin(name: &str) -> misa_wasm::LoadedPlugin {
    let root = scratch(name);
    let dir = install(&root, "tester", &manifest_text("tester", &["search"]));
    let runtime = Runtime::new().unwrap();
    load_plugin(&runtime, &dir, MISA_TOOLS).unwrap()
}

#[tokio::test]
async fn a_tool_runs_and_reaches_the_misa_tools_it_lists() {
    let plugin = test_plugin("works");
    let (host, calls) = recording_host();
    let answer = plugin.call_tool("echo", r#"{"query":"x"}"#, host).await.unwrap();
    assert_eq!(answer, "misa said: []");
    assert_eq!(*calls.lock().unwrap(), vec![("search".to_string(), r#"{"query":"x"}"#.to_string())]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_a_few_plugin_calls_run_at_once_so_misa_keeps_free_workers() {
    let plugin = Arc::new(test_plugin("at-once"));
    let running = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let most = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let host: HostCall = {
        let (running, most) = (running.clone(), most.clone());
        Arc::new(move |_tool: String, _input: String| {
            let (running, most) = (running.clone(), most.clone());
            Box::pin(async move {
                let now = running.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                most.fetch_max(now, std::sync::atomic::Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(150)).await;
                running.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
                Ok("[]".to_string())
            })
        })
    };
    let calls: Vec<_> = (0..6)
        .map(|_| {
            let (plugin, host) = (plugin.clone(), host.clone());
            tokio::spawn(async move { plugin.call_tool("echo", "{}", host).await })
        })
        .collect();
    for call in calls {
        assert_eq!(call.await.unwrap().unwrap(), "misa said: []");
    }
    let most = most.load(std::sync::atomic::Ordering::SeqCst);
    assert!(most <= misa_wasm::GUEST_CALLS_AT_ONCE, "{most} plugin calls ran at once");
}

#[tokio::test]
async fn a_misa_tool_the_manifest_does_not_list_is_refused() {
    let plugin = test_plugin("not-listed");
    let (host, calls) = recording_host();
    let error = plugin.call_tool("not-allowed", "{}", host).await.unwrap_err().to_string();
    assert!(error.contains("may not use \"timeline\""), "{error}");
    assert!(calls.lock().unwrap().is_empty(), "the host must not run a tool the plugin may not use");
}

#[tokio::test]
async fn each_way_a_plugin_misbehaves_fails_only_that_call() {
    let plugin = test_plugin("misbehave");
    let cases = [
        ("fail", "the tool failed on purpose"),
        ("panic", "crashed (it panicked)"),
        ("loop", "used up its compute budget"),
        ("sleep", "ran longer than 5 s"),
        ("alloc", "ran out of its memory limit"),
        ("big", "answered with more than"),
    ];
    for (tool, expected) in cases {
        let (host, _) = recording_host();
        let started = Instant::now();
        let error = plugin.call_tool(tool, "{}", host).await.unwrap_err().to_string();
        assert!(error.contains(expected), "{tool}: {error}");
        assert!(started.elapsed() < Duration::from_secs(15), "{tool} took {:?}", started.elapsed());
    }
    // The same loaded plugin still works after every failure.
    let (host, _) = recording_host();
    assert_eq!(plugin.call_tool("echo", "{}", host).await.unwrap(), "misa said: []");
}

#[tokio::test]
async fn a_plugin_sees_no_files_and_no_environment() {
    std::env::set_var("MISA_TEST_SECRET", "visible");
    let plugin = test_plugin("sandbox");
    let (host, _) = recording_host();
    assert!(plugin.call_tool("read-file", "{}", host.clone()).await.is_err(), "a plugin must not read host files");
    assert_eq!(plugin.call_tool("env", "{}", host).await.unwrap(), "0");
}

#[tokio::test]
async fn a_tool_the_manifest_does_not_list_cannot_be_called() {
    let plugin = test_plugin("unlisted");
    let (host, _) = recording_host();
    let error = plugin.call_tool("other", "{}", host).await.unwrap_err().to_string();
    assert!(error.contains("has no tool"), "{error}");
}

#[tokio::test]
async fn an_input_over_the_size_limit_is_refused_before_the_plugin_runs() {
    let plugin = test_plugin("big-input");
    let (host, calls) = recording_host();
    let input = format!("\"{}\"", "x".repeat(misa_wasm::MAX_MESSAGE_BYTES));
    let error = plugin.call_tool("echo", &input, host).await.unwrap_err().to_string();
    assert!(error.contains("the tool input is larger than"), "{error}");
    assert!(calls.lock().unwrap().is_empty());
}

#[test]
fn bad_folders_are_reported_and_good_ones_still_pass_the_check() {
    let root = scratch("load-all");
    install(&root, "good", &manifest_text("good", &["search"]));
    install(&root, "wrong-name", &manifest_text("other", &[]));
    install(&root, "dotted.id", &manifest_text("dotted.id", &[]));
    install(&root, "unknown-use", &manifest_text("unknown-use", &["delete_everything"]));
    install(&root, "extra-key", &format!("{}\nsurprise = true\n", manifest_text("extra-key", &[])));
    let not_wasm = install(&root, "not-wasm", &manifest_text("not-wasm", &[]));
    std::fs::write(not_wasm.join("plugin.wasm"), b"not a component").unwrap();
    let no_wasm = install(&root, "no-wasm", &manifest_text("no-wasm", &[]));
    std::fs::remove_file(no_wasm.join("plugin.wasm")).unwrap();
    std::fs::write(root.join("stray-file.txt"), b"ignored").unwrap();

    let runtime = Runtime::new().unwrap();
    let (checked, failed) = check_all(&runtime, &root, MISA_TOOLS);
    let ids: Vec<&str> = checked.iter().map(|plugin| plugin.manifest.id.as_str()).collect();
    // The check does not compile, so a broken plugin.wasm passes it and
    // fails only when compiled.
    assert_eq!(ids, vec!["good", "not-wasm"]);
    assert!(checked[0].compile().is_ok());
    let error = checked[1].compile().err().expect("a broken plugin.wasm must not compile");
    assert!(format!("{error:#}").contains("not a usable component"), "{error:#}");
    let mut reasons: Vec<(String, String)> = failed
        .iter()
        .map(|(dir, error)| (dir.file_name().unwrap().to_string_lossy().into_owned(), format!("{error:#}")))
        .collect();
    reasons.sort();
    let expect = [
        ("dotted.id", "not a valid plugin id"),
        ("extra-key", "manifest.toml is not valid"),
        ("no-wasm", "no plugin.wasm file"),
        ("unknown-use", "not a Misa tool"),
        ("wrong-name", "does not match the folder name"),
    ];
    assert_eq!(reasons.len(), expect.len(), "{reasons:?}");
    for ((folder, reason), (want_folder, want_reason)) in reasons.iter().zip(expect) {
        assert_eq!(folder, want_folder);
        assert!(reason.contains(want_reason), "{folder}: {reason}");
    }
}

#[test]
fn a_missing_plugins_folder_means_no_plugins() {
    let runtime = Runtime::new().unwrap();
    let (checked, failed) = check_all(&runtime, &scratch("missing").join("nothing-here"), MISA_TOOLS);
    assert!(checked.is_empty() && failed.is_empty());
}
