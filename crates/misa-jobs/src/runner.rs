//! Runners: the program that turns a prompt into a note.
//!
//! `ollama` is called over its HTTP API on 127.0.0.1 only. `claude`, `codex`
//! and `opencode` are started as child processes from an argument list, never
//! through a shell, in an empty work folder, with the flags that keep them
//! non-interactive and without write tools where the CLI offers that. The
//! prompt never goes in the arguments, which any program can read with `ps`:
//! it goes on stdin, or for `opencode` in an owner-only file that is removed
//! when the run ends. A run that takes longer than its timeout is killed;
//! there is no retry.

use misa_config::NotesRunner;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// How long one runner may take before it is killed.
pub const RUNNER_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// The file in the work folder that carries the prompt to OpenCode, so the
/// prompt never appears in its arguments, which `ps` shows to any program.
pub const PROMPT_FILE_NAME: &str = "prompt.md";

/// The only message OpenCode gets as an argument; the prompt is attached.
/// Neutral, because notes and Ask both use it.
pub const OPENCODE_MESSAGE: &str = "Follow the instructions in the attached file.";

/// Where each runner is found. Tests point these at fake programs.
#[derive(Debug, Clone)]
pub struct RunnerPrograms {
    pub claude: PathBuf,
    pub codex: PathBuf,
    pub opencode: PathBuf,
    /// The PATH the programs are looked up on and run with.
    pub search_path: OsString,
    /// Ollama's port on 127.0.0.1.
    pub ollama_port: u16,
}

impl Default for RunnerPrograms {
    fn default() -> Self {
        Self {
            claude: "claude".into(),
            codex: "codex".into(),
            opencode: "opencode".into(),
            search_path: search_path(
                std::env::var_os("PATH").as_deref(),
                std::env::var_os("HOME").map(PathBuf::from).as_deref(),
            ),
            ollama_port: 11434,
        }
    }
}

/// `path` followed by the folders the runners are usually installed in. An
/// app opened from Finder gets a PATH with only the system folders.
fn search_path(path: Option<&OsStr>, home: Option<&Path>) -> OsString {
    let mut folders: Vec<PathBuf> = path.map(|p| std::env::split_paths(p).collect()).unwrap_or_default();
    if let Some(home) = home {
        folders.push(home.join(".local/bin"));
        folders.push(home.join(".opencode/bin"));
    }
    folders.push("/opt/homebrew/bin".into());
    folders.push("/usr/local/bin".into());
    std::env::join_paths(folders).unwrap_or_else(|_| path.unwrap_or_default().to_os_string())
}

/// One child-process run: program, arguments, text for stdin, the file the
/// prompt is written to when the CLI reads it from a file, and the file the
/// reply is written to when the CLI writes it to a file.
#[derive(Debug, Clone, PartialEq)]
pub struct Invocation {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub stdin: Option<String>,
    pub prompt_file: Option<(PathBuf, String)>,
    pub reply_file: Option<PathBuf>,
}

/// The command line for an agent CLI runner. `None` for `ollama` and `none`.
pub fn invocation(
    runner: NotesRunner,
    prompt: &str,
    programs: &RunnerPrograms,
    work_dir: &Path,
) -> Option<Invocation> {
    let args = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    match runner {
        NotesRunner::None | NotesRunner::Ollama => None,
        // The prompt goes on stdin. `--tools` takes a list, so it comes last
        // with "" (no built-in tools); `--strict-mcp-config` without
        // `--mcp-config` loads no MCP server.
        NotesRunner::Claude => Some(Invocation {
            program: programs.claude.clone(),
            args: args(&[
                "-p",
                "--output-format",
                "text",
                "--no-session-persistence",
                "--strict-mcp-config",
                "--tools",
                "",
            ]),
            stdin: Some(prompt.to_string()),
            prompt_file: None,
            reply_file: None,
        }),
        // `-` reads the prompt from stdin; `-o` writes only the last message.
        NotesRunner::Codex => {
            let reply_file = work_dir.join("reply.md");
            let mut list = args(&[
                "exec",
                "--sandbox",
                "read-only",
                "--ephemeral",
                "--skip-git-repo-check",
                "--color",
                "never",
                "-o",
            ]);
            list.push(reply_file.display().to_string());
            list.push("-".into());
            Some(Invocation {
                program: programs.codex.clone(),
                args: list,
                stdin: Some(prompt.to_string()),
                prompt_file: None,
                reply_file: Some(reply_file),
            })
        }
        // `run` takes a fixed message as its argument and the prompt as an
        // attached file (`--file`). The built-in `plan` agent does not edit
        // files.
        NotesRunner::Opencode => {
            let prompt_file = work_dir.join(PROMPT_FILE_NAME);
            let mut list = args(&["run", "--agent", "plan", "--archived", "--file"]);
            list.push(prompt_file.display().to_string());
            list.push(OPENCODE_MESSAGE.into());
            Some(Invocation {
                program: programs.opencode.clone(),
                args: list,
                stdin: None,
                prompt_file: Some((prompt_file, prompt.to_string())),
                reply_file: None,
            })
        }
    }
}

/// Runs `runner` on `prompt` and returns its reply, or the reason it failed.
pub async fn run_runner(
    runner: NotesRunner,
    model: Option<&str>,
    prompt: &str,
    programs: &RunnerPrograms,
    work_dir: &Path,
    timeout: Duration,
) -> Result<String, String> {
    let reply = match runner {
        NotesRunner::None => return Err("no runner is set".into()),
        NotesRunner::Ollama => {
            let model = model.ok_or("the ollama runner needs `model: <name>` in job.md")?;
            tokio::time::timeout(timeout, ollama_generate(programs.ollama_port, model, prompt))
                .await
                .map_err(|_| format!("ollama timed out after {}s", timeout.as_secs()))??
        }
        _ => {
            let call = invocation(runner, prompt, programs, work_dir).expect("an agent CLI runner");
            run_child(runner.name(), &call, &programs.search_path, work_dir, timeout).await?
        }
    };
    if reply.trim().is_empty() {
        return Err(format!("{} returned an empty reply", runner.name()));
    }
    Ok(reply)
}

async fn run_child(
    name: &str,
    call: &Invocation,
    search_path: &OsStr,
    work_dir: &Path,
    timeout: Duration,
) -> Result<String, String> {
    let Some((file, text)) = &call.prompt_file else {
        return spawn_and_wait(name, call, search_path, work_dir, timeout).await;
    };
    write_private_file(file, text).map_err(|e| format!("could not write the prompt for {name}: {e}"))?;
    let result = spawn_and_wait(name, call, search_path, work_dir, timeout).await;
    // Removed on every outcome; a file that is already gone is fine.
    match std::fs::remove_file(file) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            result.and(Err(format!("could not remove the prompt file for {name}: {e}")))
        }
        _ => result,
    }
}

/// Writes `text` to a new file only the owner can read (mode 0600 from the
/// start, so it is never readable by others, even briefly). A file left by a
/// run that never finished (Misa killed mid-run) is removed first, so its
/// mode and text are never reused.
fn write_private_file(file: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    match std::fs::remove_file(file) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let mut out = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(file)?;
    out.write_all(text.as_bytes())?;
    out.sync_all()
}

async fn spawn_and_wait(
    name: &str,
    call: &Invocation,
    search_path: &OsStr,
    work_dir: &Path,
    timeout: Duration,
) -> Result<String, String> {
    let mut child = tokio::process::Command::new(&call.program)
        .args(&call.args)
        .env("PATH", search_path)
        .current_dir(work_dir)
        .stdin(if call.stdin.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => {
                format!("{} not found; install it or put it on PATH", call.program.display())
            }
            _ => format!("could not start {}: {e}", call.program.display()),
        })?;

    if let (Some(text), Some(mut stdin)) = (call.stdin.clone(), child.stdin.take()) {
        tokio::spawn(async move {
            // A runner that exits without reading stdin closes the pipe; its
            // exit status reports the failure.
            let _ = stdin.write_all(text.as_bytes()).await;
        });
    }
    let stdout = read_all(child.stdout.take());
    let stderr = read_all(child.stderr.take());

    let status = match tokio::time::timeout(timeout, child.wait()).await {
        Ok(status) => status.map_err(|e| format!("waiting for {name}: {e}"))?,
        Err(_) => {
            let _ = child.kill().await;
            return Err(format!("{name} timed out after {}s and was stopped", timeout.as_secs()));
        }
    };
    let stdout = stdout.await.unwrap_or_default();
    let stderr = stderr.await.unwrap_or_default();
    if !status.success() {
        let last = stderr.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("");
        return Err(format!("{name} exited with {status}: {last}"));
    }
    match &call.reply_file {
        Some(file) => std::fs::read_to_string(file)
            .map_err(|e| format!("{name} wrote no reply to {}: {e}", file.display())),
        None => Ok(stdout),
    }
}

fn read_all<R>(pipe: Option<R>) -> tokio::task::JoinHandle<String>
where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let mut text = String::new();
        if let Some(mut pipe) = pipe {
            let mut bytes = Vec::new();
            let _ = pipe.read_to_end(&mut bytes).await;
            text = String::from_utf8_lossy(&bytes).into_owned();
        }
        text
    })
}

/// Tokens kept free for the reply, on top of the prompt.
const OLLAMA_REPLY_TOKENS: usize = 8_192;

/// The context size, in tokens, for a prompt: Ollama's own default can be
/// smaller than a day of records. Counts a token for every 2 characters, and
/// rounds up to 4,096 so similar prompts reuse the loaded model.
fn ollama_context_tokens(prompt: &str) -> usize {
    (prompt.chars().count() / 2 + OLLAMA_REPLY_TOKENS).next_multiple_of(4_096)
}

/// `POST /api/generate` with `stream: false`; the reply is the `response`
/// field. `truncate` and `shift` are off, so a prompt that does not fit is an
/// error, not a note about part of the day.
async fn ollama_generate(port: u16, model: &str, prompt: &str) -> Result<String, String> {
    let client = reqwest::Client::builder()
        .no_proxy()
        .build()
        .map_err(|e| format!("building the HTTP client: {e}"))?;
    let response = client
        .post(format!("http://127.0.0.1:{port}/api/generate"))
        .json(&serde_json::json!({
            "model": model,
            "prompt": prompt,
            "stream": false,
            "think": false,
            "truncate": false,
            "shift": false,
            "options": { "num_ctx": ollama_context_tokens(prompt) }
        }))
        .send()
        .await
        .map_err(|e| format!("ollama is not answering on 127.0.0.1:{port}: {e}"))?;
    let status = response.status();
    let body: serde_json::Value = response
        .json()
        .await
        .map_err(|e| format!("ollama answered {status} with a body that is not JSON: {e}"))?;
    if !status.is_success() {
        return Err(format!("ollama answered {status}: {}", body["error"].as_str().unwrap_or("")));
    }
    if body["done_reason"] == "length" {
        return Err("ollama ran out of room before the note was finished".to_string());
    }
    body["response"]
        .as_str()
        .map(String::from)
        .ok_or_else(|| "ollama's answer has no response field".to_string())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// A fake runner: records each argument on its own line in `argv`, stdin
    /// in `stdin`, writes `reply` to the file after `-o` when there is one,
    /// and prints `reply`.
    pub(crate) fn fake_runner(dir: &Path, reply: &str) -> PathBuf {
        let script = format!(
            "#!/bin/sh\nfor a in \"$@\"; do printf '%s\\0' \"$a\"; done > '{dir}/argv'\n\
             cat > '{dir}/stdin'\nout=''\nprev=''\n\
             for a in \"$@\"; do [ \"$prev\" = '-o' ] && out=\"$a\"; prev=\"$a\"; done\n\
             [ -n \"$out\" ] && printf '%s' '{reply}' > \"$out\"\nprintf '%s' '{reply}'\n",
            dir = dir.display()
        );
        write_script(dir, "fake-runner", &script)
    }

    pub(crate) fn write_script(dir: &Path, name: &str, text: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, text).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    pub(crate) fn recorded_argv(dir: &Path) -> Vec<String> {
        let raw = std::fs::read_to_string(dir.join("argv")).unwrap();
        raw.strip_suffix('\0').unwrap_or(&raw).split('\0').map(String::from).collect()
    }

    pub(crate) fn all_fake(program: &Path) -> RunnerPrograms {
        RunnerPrograms {
            claude: program.to_path_buf(),
            codex: program.to_path_buf(),
            opencode: program.to_path_buf(),
            search_path: std::env::var_os("PATH").unwrap_or_default(),
            ollama_port: 1,
        }
    }

    const TRICKY_PROMPT: &str = "Date: 2026-12-21\nsay \"hi\"; $(touch pwned) `id` > out *";

    #[tokio::test]
    async fn claude_gets_no_tools_and_the_prompt_on_stdin() {
        let dir = tempfile::tempdir().unwrap();
        let fake = fake_runner(dir.path(), "note text");
        let reply = run_runner(NotesRunner::Claude, None, TRICKY_PROMPT, &all_fake(&fake), dir.path(), RUNNER_TIMEOUT)
            .await
            .unwrap();
        assert_eq!(reply, "note text");
        assert_eq!(
            recorded_argv(dir.path()),
            ["-p", "--output-format", "text", "--no-session-persistence", "--strict-mcp-config", "--tools", ""]
        );
        assert_eq!(std::fs::read_to_string(dir.path().join("stdin")).unwrap(), TRICKY_PROMPT);
        assert!(!dir.path().join("pwned").exists(), "a shell ran the prompt");
    }

    #[tokio::test]
    async fn codex_runs_read_only_and_its_reply_comes_from_the_output_file() {
        let dir = tempfile::tempdir().unwrap();
        let fake = fake_runner(dir.path(), "codex note");
        let reply = run_runner(NotesRunner::Codex, None, TRICKY_PROMPT, &all_fake(&fake), dir.path(), RUNNER_TIMEOUT)
            .await
            .unwrap();
        assert_eq!(reply, "codex note");
        let reply_file = dir.path().join("reply.md").display().to_string();
        assert_eq!(
            recorded_argv(dir.path()),
            [
                "exec", "--sandbox", "read-only", "--ephemeral", "--skip-git-repo-check", "--color",
                "never", "-o", reply_file.as_str(), "-",
            ]
        );
        assert_eq!(std::fs::read_to_string(dir.path().join("stdin")).unwrap(), TRICKY_PROMPT);
    }

    /// A fake OpenCode: records its arguments, copies the file after `--file`
    /// to `seen` with its mode in `seen-mode`, then runs `tail` (a reply, a
    /// failure, or a hang).
    fn fake_opencode(dir: &Path, tail: &str) -> PathBuf {
        let script = format!(
            "#!/bin/sh\nfor a in \"$@\"; do printf '%s\\0' \"$a\"; done > '{dir}/argv'\n\
             prev=''\nfor a in \"$@\"; do [ \"$prev\" = '--file' ] && \
             {{ cp \"$a\" '{dir}/seen'; stat -f %Lp \"$a\" > '{dir}/seen-mode'; }}; prev=\"$a\"; done\n{tail}\n",
            dir = dir.display()
        );
        write_script(dir, "fake-opencode", &script)
    }

    #[tokio::test]
    async fn opencode_gets_the_prompt_in_a_private_file_never_as_an_argument() {
        let dir = tempfile::tempdir().unwrap();
        let fake = fake_opencode(dir.path(), "printf 'oc note'");
        let reply = run_runner(NotesRunner::Opencode, None, TRICKY_PROMPT, &all_fake(&fake), dir.path(), RUNNER_TIMEOUT)
            .await
            .unwrap();
        assert_eq!(reply, "oc note");
        let argv = recorded_argv(dir.path());
        assert!(argv.iter().all(|arg| !arg.contains("Date: 2026-12-21")), "the prompt is in the arguments: {argv:?}");
        let prompt_file = dir.path().join(PROMPT_FILE_NAME).display().to_string();
        assert_eq!(
            argv,
            ["run", "--agent", "plan", "--archived", "--file", prompt_file.as_str(), OPENCODE_MESSAGE]
        );
        assert_eq!(std::fs::read_to_string(dir.path().join("seen")).unwrap(), TRICKY_PROMPT);
        assert_eq!(std::fs::read_to_string(dir.path().join("seen-mode")).unwrap().trim(), "600");
        assert!(!dir.path().join(PROMPT_FILE_NAME).exists(), "the prompt file was left behind");
        assert!(!dir.path().join("pwned").exists(), "a shell ran the prompt");
    }

    #[tokio::test]
    async fn the_opencode_prompt_file_is_removed_when_the_run_fails_or_times_out() {
        let dir = tempfile::tempdir().unwrap();
        let failing = fake_opencode(dir.path(), "exit 3");
        run_runner(NotesRunner::Opencode, None, TRICKY_PROMPT, &all_fake(&failing), dir.path(), RUNNER_TIMEOUT)
            .await
            .unwrap_err();
        assert_eq!(std::fs::read_to_string(dir.path().join("seen")).unwrap(), TRICKY_PROMPT);
        assert!(!dir.path().join(PROMPT_FILE_NAME).exists(), "left behind after a failure");

        let hanging = fake_opencode(dir.path(), "exec sleep 30");
        run_runner(NotesRunner::Opencode, None, TRICKY_PROMPT, &all_fake(&hanging), dir.path(), Duration::from_millis(500))
            .await
            .unwrap_err();
        assert!(!dir.path().join(PROMPT_FILE_NAME).exists(), "left behind after a timeout");
    }

    #[tokio::test]
    async fn a_prompt_file_left_by_a_killed_run_is_replaced_never_reused() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let stale = dir.path().join(PROMPT_FILE_NAME);
        std::fs::write(&stale, "old recorded text from an earlier run").unwrap();
        std::fs::set_permissions(&stale, std::fs::Permissions::from_mode(0o644)).unwrap();
        let fake = fake_opencode(dir.path(), "printf 'oc note'");
        run_runner(NotesRunner::Opencode, None, TRICKY_PROMPT, &all_fake(&fake), dir.path(), RUNNER_TIMEOUT)
            .await
            .unwrap();
        assert_eq!(std::fs::read_to_string(dir.path().join("seen")).unwrap(), TRICKY_PROMPT);
        assert_eq!(std::fs::read_to_string(dir.path().join("seen-mode")).unwrap().trim(), "600");
        assert!(!stale.exists());
    }

    #[tokio::test]
    async fn a_hanging_runner_is_killed_at_the_timeout() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("pid");
        let hang = write_script(
            dir.path(),
            "hang",
            &format!("#!/bin/sh\necho $$ > '{}'\nexec sleep 30\n", pid_file.display()),
        );
        let started = std::time::Instant::now();
        let err = run_runner(NotesRunner::Opencode, None, "Date: x", &all_fake(&hang), dir.path(), Duration::from_millis(500))
            .await
            .unwrap_err();
        assert!(err.starts_with("opencode timed out after"), "{err}");
        assert!(started.elapsed() < Duration::from_secs(5));
        let pid = std::fs::read_to_string(&pid_file).unwrap();
        let alive = std::process::Command::new("kill")
            .args(["-0", pid.trim()])
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .success();
        assert!(!alive, "the hanging runner {pid} is still running");
    }

    #[tokio::test]
    async fn a_runner_in_the_home_folder_is_found_with_the_path_finder_gives() {
        let home = tempfile::tempdir().unwrap();
        let bin = home.path().join(".local/bin");
        std::fs::create_dir_all(&bin).unwrap();
        write_script(&bin, "fake-claude-in-home", "#!/bin/sh\ncat > /dev/null\nprintf 'a note'\n");
        let finder_path = OsStr::new("/usr/bin:/bin:/usr/sbin:/sbin");
        let mut programs = all_fake(Path::new("fake-claude-in-home"));

        programs.search_path = finder_path.to_os_string();
        let err = run_runner(NotesRunner::Claude, None, "Date: x", &programs, home.path(), RUNNER_TIMEOUT)
            .await
            .unwrap_err();
        assert_eq!(err, "fake-claude-in-home not found; install it or put it on PATH");

        programs.search_path = search_path(Some(finder_path), Some(home.path()));
        let reply = run_runner(NotesRunner::Claude, None, "Date: x", &programs, home.path(), RUNNER_TIMEOUT).await;
        assert_eq!(reply, Ok("a note".to_string()));
    }

    #[tokio::test]
    async fn failures_name_the_cause() {
        let dir = tempfile::tempdir().unwrap();
        let failing = write_script(dir.path(), "fail", "#!/bin/sh\necho 'not logged in' >&2\nexit 3\n");
        let err = run_runner(NotesRunner::Claude, None, "Date: x", &all_fake(&failing), dir.path(), RUNNER_TIMEOUT)
            .await
            .unwrap_err();
        assert_eq!(err, "claude exited with exit status: 3: not logged in");

        let silent = write_script(dir.path(), "silent", "#!/bin/sh\ncat > /dev/null\n");
        let err = run_runner(NotesRunner::Claude, None, "Date: x", &all_fake(&silent), dir.path(), RUNNER_TIMEOUT)
            .await
            .unwrap_err();
        assert_eq!(err, "claude returned an empty reply");

        let missing = dir.path().join("no-such-program");
        let err = run_runner(NotesRunner::Codex, None, "Date: x", &all_fake(&missing), dir.path(), RUNNER_TIMEOUT)
            .await
            .unwrap_err();
        assert_eq!(err, format!("{} not found; install it or put it on PATH", missing.display()));

        let err = run_runner(NotesRunner::Ollama, None, "Date: x", &all_fake(&missing), dir.path(), RUNNER_TIMEOUT)
            .await
            .unwrap_err();
        assert_eq!(err, "the ollama runner needs `model: <name>` in job.md");
    }

    /// A one-request HTTP server on 127.0.0.1 that answers like Ollama and
    /// hands back the request it received.
    pub(crate) async fn fake_ollama(reply: &'static str) -> (u16, tokio::task::JoinHandle<String>) {
        fake_ollama_answer(serde_json::json!({ "response": reply, "done": true, "done_reason": "stop" })).await
    }

    async fn fake_ollama_answer(body: serde_json::Value) -> (u16, tokio::task::JoinHandle<String>) {
        let body = body.to_string();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                let n = socket.read(&mut buf).await.unwrap();
                request.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&request).into_owned();
                if let Some((head, body)) = text.split_once("\r\n\r\n") {
                    let length = head
                        .lines()
                        .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap()))
                        .unwrap_or(0);
                    if body.len() >= length {
                        break;
                    }
                }
                if n == 0 {
                    break;
                }
            }
            let answer = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(answer.as_bytes()).await.unwrap();
            String::from_utf8_lossy(&request).into_owned()
        });
        (port, handle)
    }

    #[tokio::test]
    async fn a_note_ollama_cut_short_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let answer = serde_json::json!({ "response": "## Summ", "done": true, "done_reason": "length" });
        let (port, _server) = fake_ollama_answer(answer).await;
        let programs = RunnerPrograms { ollama_port: port, ..RunnerPrograms::default() };
        let err = run_runner(NotesRunner::Ollama, Some("llama3.2"), "Date: x", &programs, dir.path(), RUNNER_TIMEOUT)
            .await
            .unwrap_err();
        assert_eq!(err, "ollama ran out of room before the note was finished");
    }

    #[tokio::test]
    async fn ollama_is_called_on_127_0_0_1_with_the_model_and_prompt() {
        let dir = tempfile::tempdir().unwrap();
        let (port, server) = fake_ollama("local note").await;
        let programs = RunnerPrograms { ollama_port: port, ..RunnerPrograms::default() };
        let reply = run_runner(NotesRunner::Ollama, Some("llama3.2"), "Date: x\nhello", &programs, dir.path(), RUNNER_TIMEOUT)
            .await
            .unwrap();
        assert_eq!(reply, "local note");
        let request = server.await.unwrap();
        assert!(request.starts_with("POST /api/generate HTTP/1.1\r\n"), "{request}");
        assert!(request.contains(&format!("host: 127.0.0.1:{port}")), "{request}");
        let body: serde_json::Value = serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(
            body,
            serde_json::json!({
                "model": "llama3.2",
                "prompt": "Date: x\nhello",
                "stream": false,
                "think": false,
                "truncate": false,
                "shift": false,
                "options": { "num_ctx": 12_288 }
            })
        );
    }
}
