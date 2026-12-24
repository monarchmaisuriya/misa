//! Runs Misa's command line program for the window's actions. The arguments
//! are a fixed list chosen by the window: never a shell line, never text the
//! person typed.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::process::Command;

/// Longest an action may run before its program is stopped.
pub const TIME_LIMIT: Duration = Duration::from_secs(10 * 60);
/// How much of a failed program's output is kept.
const LAST_LINES: usize = 40;
/// How long output is still read after the program ends or is stopped.
const PIPES_CLOSE: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// `output` is every line the program wrote. `printed` leaves out the
    /// lines it wrote to its error pipe, so a list can be read from it.
    Done { output: String, printed: String },
    /// `code` is `None` when the program could not start or a signal ended it.
    Failed { code: Option<i32>, last_lines: String },
    TimedOut { last_lines: String },
}

/// `misa` for this window's own program.
pub fn misa_program() -> std::io::Result<PathBuf> {
    Ok(misa_beside(&std::env::current_exe()?))
}

/// `Misa.app` when `misa` is the program inside it; `None` in a build folder.
pub fn app_holding(misa: &Path) -> Option<PathBuf> {
    let app = misa.ancestors().nth(3)?;
    let inside = misa.parent()?.file_name()? == "MacOS" && app.extension()? == "app";
    inside.then(|| app.to_path_buf())
}

/// `misa` for the window program at `window`. In Misa.app the window is
/// `Contents/Helpers/<name>.app/Contents/MacOS/misa-timeline` and `misa` is
/// `Contents/MacOS/misa`; in a build folder the two sit side by side.
fn misa_beside(window: &Path) -> PathBuf {
    let helpers = window.ancestors().nth(4);
    match helpers {
        Some(helpers) if helpers.file_name().is_some_and(|name| name == "Helpers") => helpers
            .with_file_name("MacOS")
            .join("misa"),
        _ => window.with_file_name("misa"),
    }
}

/// Runs `program` with `arguments` and stops it after `limit`.
pub async fn run(program: &Path, arguments: &[String], limit: Duration) -> Outcome {
    let started = Command::new(program)
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn();
    let mut child = match started {
        Ok(child) => child,
        Err(error) => {
            return Outcome::Failed { code: None, last_lines: format!("could not start {}: {error}", program.display()) }
        }
    };
    let lines = Mutex::new(Vec::new());
    let (output, errors) = (child.stdout.take(), child.stderr.take());
    let waiting = async {
        let finished = tokio::time::timeout(limit, child.wait()).await;
        if finished.is_err() {
            // `kill` also waits, so no finished child is left behind.
            let _ = child.kill().await;
        }
        finished
    };
    // Reading goes on after a kill, so the lines written before it are kept;
    // the extra time covers a program whose children still hold the pipes.
    let reading = tokio::time::timeout(limit + PIPES_CLOSE, async {
        tokio::join!(read_lines(output, true, &lines), read_lines(errors, false, &lines))
    });
    let (finished, _) = tokio::join!(waiting, reading);
    let lines = lines.into_inner().unwrap_or_else(|poisoned| poisoned.into_inner());
    let joined = |lines: Vec<&str>| lines.join("\n");
    let all = || lines.iter().map(|(_, line)| line.as_str()).collect::<Vec<_>>();
    let last_lines = || joined(all()[lines.len().saturating_sub(LAST_LINES)..].to_vec());
    match finished {
        Ok(Ok(status)) if status.success() => Outcome::Done {
            output: joined(all()),
            printed: joined(lines.iter().filter(|(printed, _)| *printed).map(|(_, line)| line.as_str()).collect()),
        },
        Ok(Ok(status)) => Outcome::Failed { code: status.code(), last_lines: last_lines() },
        Ok(Err(error)) => Outcome::Failed { code: None, last_lines: format!("{}\n{error}", last_lines()) },
        Err(_) => Outcome::TimedOut { last_lines: last_lines() },
    }
}

/// `printed` says the pipe is the program's output, not its error pipe.
async fn read_lines(pipe: Option<impl AsyncRead + Unpin>, printed: bool, into: &Mutex<Vec<(bool, String)>>) {
    let Some(pipe) = pipe else { return };
    let mut lines = BufReader::new(pipe).split(b'\n');
    while let Ok(Some(line)) = lines.next_segment().await {
        if let Ok(mut into) = into.lock() {
            into.push((printed, String::from_utf8_lossy(&line).into_owned()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::time::Instant;

    #[test]
    fn misa_is_found_from_the_window_in_the_app_and_in_a_build_folder() {
        let app = Path::new("/Applications/Misa.app/Contents");
        let window = misa_core::window_program_in(&misa_core::window_helper_in(app));
        assert_eq!(misa_beside(&window), app.join("MacOS/misa"));
        let built = Path::new("/work/target/release/misa-timeline");
        assert_eq!(misa_beside(built), Path::new("/work/target/release/misa"));
    }

    #[test]
    fn the_app_holding_misa_is_found_only_inside_an_app() {
        let app = Path::new("/Applications/Misa.app");
        assert_eq!(app_holding(&app.join("Contents/MacOS/misa")), Some(app.to_path_buf()));
        assert_eq!(app_holding(Path::new("/work/target/release/misa")), None);
    }

    /// A stand-in for `misa`: a shell script with `body`.
    fn fake(folder: &Path, body: &str) -> PathBuf {
        let program = folder.join("misa");
        std::fs::write(&program, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        program
    }

    fn arguments(list: &[&str]) -> Vec<String> {
        list.iter().map(|argument| argument.to_string()).collect()
    }

    #[tokio::test]
    async fn a_finished_command_gives_its_output() {
        let folder = tempfile::tempdir().unwrap();
        let program = fake(folder.path(), r#"for a in "$@"; do echo "[$a]"; done"#);
        let outcome = run(&program, &arguments(&["export", "--meeting-id", "7", "two words"]), TIME_LIMIT).await;
        let all = "[export]\n[--meeting-id]\n[7]\n[two words]";
        assert_eq!(outcome, Outcome::Done { output: all.into(), printed: all.into() });
    }

    #[tokio::test]
    async fn a_note_on_the_error_pipe_is_shown_but_not_read_as_output() {
        let folder = tempfile::tempdir().unwrap();
        let program = fake(folder.path(), "echo 'increased a limit: 1' >&2; sleep 0.1; echo 'claude installed: /a'");
        let Outcome::Done { output, printed } = run(&program, &[], TIME_LIMIT).await else { panic!("not done") };
        assert_eq!(output, "increased a limit: 1\nclaude installed: /a");
        assert_eq!(printed, "claude installed: /a");
    }

    #[tokio::test]
    async fn a_failed_command_keeps_its_exit_code_and_last_40_lines() {
        let folder = tempfile::tempdir().unwrap();
        let program = fake(folder.path(), "i=1; while [ $i -le 50 ]; do echo \"line $i\"; i=$((i+1)); done; sleep 0.2; echo 'ffmpeg not found' >&2; exit 3");
        let Outcome::Failed { code, last_lines } = run(&program, &[], TIME_LIMIT).await else { panic!("not a failure") };
        assert_eq!(code, Some(3));
        let lines: Vec<&str> = last_lines.lines().collect();
        assert_eq!(lines.len(), 40);
        assert_eq!(lines[0], "line 12");
        assert_eq!(lines[38], "line 50");
        assert_eq!(lines[39], "ffmpeg not found");
    }

    #[tokio::test]
    async fn a_missing_program_is_a_failure_that_names_it() {
        let folder = tempfile::tempdir().unwrap();
        let missing = folder.path().join("misa");
        let Outcome::Failed { code: None, last_lines } = run(&missing, &[], TIME_LIMIT).await else { panic!("not a failure") };
        assert!(last_lines.contains(&*missing.to_string_lossy()), "{last_lines}");
    }

    #[tokio::test]
    async fn a_command_past_its_time_limit_is_stopped() {
        let folder = tempfile::tempdir().unwrap();
        let pid = folder.path().join("pid");
        let program = fake(folder.path(), &format!("echo started; echo $$ > '{}'; exec sleep 30", pid.display()));
        let started = Instant::now();
        let outcome = run(&program, &[], Duration::from_secs(1)).await;
        assert!(started.elapsed() < Duration::from_secs(5), "waited {:?}", started.elapsed());
        assert_eq!(outcome, Outcome::TimedOut { last_lines: "started".into() });
        let pid = std::fs::read_to_string(pid).unwrap();
        let alive = std::process::Command::new("kill").args(["-0", pid.trim()]).status().unwrap();
        assert!(!alive.success(), "the program still runs");
    }
}
