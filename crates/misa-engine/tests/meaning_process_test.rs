//! The search model in its own process: what happens when it ends, fails or
//! the recorder goes away.

use misa_engine::meaning_process::{ModelProgram, DOWNLOAD_ARG, RUN_ARG};
use misa_engine::shared_meaning_model::{SharedMeaningModel, TextToVector};
use std::io::Read;
use std::net::TcpListener;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn misa(model_dir: &Path) -> ModelProgram {
    ModelProgram::new(env!("CARGO_BIN_EXE_misa").into(), model_dir.into())
}

/// A stand-in program that does what `script` says.
fn script(dir: &Path, script: &str) -> ModelProgram {
    use std::os::unix::fs::PermissionsExt;
    let program = dir.join("model");
    std::fs::write(&program, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    ModelProgram {
        answer_within: Duration::from_secs(2),
        ..ModelProgram::new(program, dir.into())
    }
}

#[test]
fn a_model_that_does_not_load_says_why() {
    let dir = tempfile::tempdir().unwrap();
    let error = misa(dir.path()).start().err().unwrap();
    let error = format!("{error:#}");
    assert!(error.starts_with("could not read the search model's tokenizer: "), "{error}");
}

#[test]
fn a_model_process_that_ends_is_an_error_and_not_a_wait() {
    let dir = tempfile::tempdir().unwrap();
    let error = script(dir.path(), "exit 0").start().err().unwrap();
    assert!(error.to_string().contains("the search model stopped"), "{error:#}");

    // Loads, then ends without an answer.
    let program = script(dir.path(), r"printf '\001\000\000\000\000'");
    let error = program.start().unwrap().vector("abc").unwrap_err();
    assert!(error.to_string().contains("the search model stopped"), "{error:#}");
}

#[test]
fn dropping_the_model_ends_its_process() {
    let dir = tempfile::tempdir().unwrap();
    let program = script(dir.path(), r"printf '\001\000\000\000\000'; exec sleep 20");
    let start = Instant::now();
    drop(program.start().unwrap());
    assert!(start.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
async fn a_failed_download_says_why() {
    let dir = tempfile::tempdir().unwrap();
    let program = script(dir.path(), "echo 'no network' >&2; exit 1");
    let error = program.download().await.unwrap_err();
    assert_eq!(error.to_string(), "no network");
}

fn assert_ends(mut child: Child) {
    let start = Instant::now();
    while child.try_wait().unwrap().is_none() {
        assert!(start.elapsed() < Duration::from_secs(10), "still running");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The recorder can end without a chance to stop the download.
#[test]
fn a_download_ends_when_the_recorder_is_gone() {
    let dir = tempfile::tempdir().unwrap();
    // Takes the connection and never answers.
    let silent = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_misa"))
        .arg(DOWNLOAD_ARG)
        .arg(dir.path())
        .env("HTTPS_PROXY", format!("http://{}", silent.local_addr().unwrap()))
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let _connection = silent.accept().unwrap();
    assert!(child.try_wait().unwrap().is_none());
    drop(child.stdin.take());
    assert_ends(child);
}

extern "C" {
    fn proc_pid_rusage(pid: i32, flavor: i32, buffer: *mut u8) -> i32;
}

/// The memory macOS charges to this process, in MB.
fn footprint_mb() -> u64 {
    const RUSAGE_INFO_V4: i32 = 4;
    let mut info = [0u8; 512];
    let failed =
        unsafe { proc_pid_rusage(std::process::id() as i32, RUSAGE_INFO_V4, info.as_mut_ptr()) };
    assert_eq!(failed, 0);
    u64::from_le_bytes(info[72..80].try_into().unwrap()) >> 20
}

/// Runs on request: `MISA_MEANING_DIR=<a copy of ~/Library/Caches/misa/meaning>`.
#[tokio::test]
#[ignore = "needs the downloaded search model"]
async fn the_model_leaves_no_memory_and_no_process_behind() {
    let dir = std::env::var("MISA_MEANING_DIR").unwrap();
    let program = misa(dir.as_ref());
    let model = Arc::new(SharedMeaningModel::in_own_process(program.program, program.model_dir));
    let before = footprint_mb();
    let mut times = Vec::new();
    for _ in 0..5 {
        let start = Instant::now();
        assert_eq!(model.vector("the price of a year".into()).await.unwrap().len(), 384);
        times.push(start.elapsed().as_millis());
        model.unload_after(Duration::ZERO);
    }
    let left = footprint_mb() - before;
    println!("left behind: {left} MB; load and one text, in ms: {times:?}");
    assert!(left <= 10, "{left} MB");

    let mut child = Command::new(env!("CARGO_BIN_EXE_misa"))
        .arg(RUN_ARG)
        .arg(&dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdout.as_mut().unwrap().read_exact(&mut [0; 5]).unwrap();
    assert!(child.try_wait().unwrap().is_none());
    drop(child.stdin.take());
    assert_ends(child);
}

/// A model that hangs must not hold searches and the worker for ever.
#[test]
fn a_model_that_stops_answering_is_ended() {
    let dir = tempfile::tempdir().unwrap();
    // Loads, then reads the text and never answers.
    let program = script(dir.path(), r"printf '\001\000\000\000\000'; exec sleep 600");
    let mut model = program.start().unwrap();
    let (done, finished) = std::sync::mpsc::channel();
    std::thread::spawn(move || done.send(model.vector("abc").map_err(|e| e.to_string())));
    let answer = finished.recv_timeout(Duration::from_secs(20)).expect("still waiting");
    assert!(answer.unwrap_err().contains("did not answer"));
}
