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
use serde_json::Value;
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

/// One child-process run: program, arguments, text for stdin, the owner-only
/// files written before the run and removed after it (the prompt when the CLI
/// reads it from a file, and the tool config when Misa's tools are offered),
/// and the file the reply is written to when the CLI writes it to a file.
#[derive(Debug, Clone, PartialEq)]
pub struct Invocation {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub stdin: Option<String>,
    pub private_files: Vec<(PathBuf, String)>,
    pub reply_file: Option<PathBuf>,
}

/// The command line for an agent CLI runner. `None` for `ollama` and `none`.
/// A model flag is added only when `model` is set, so with no model the
/// command line stays exactly as it was before models could be chosen.
pub fn invocation(
    runner: NotesRunner,
    model: Option<&str>,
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
        NotesRunner::Claude => {
            let mut list = args(&["-p", "--output-format", "text", "--no-session-persistence", "--strict-mcp-config"]);
            if let Some(model) = model {
                list.extend(["--model".to_string(), model.to_string()]);
            }
            list.extend(args(&["--tools", ""]));
            Some(Invocation {
                program: programs.claude.clone(),
                args: list,
                stdin: Some(prompt.to_string()),
                private_files: Vec::new(),
                reply_file: None,
            })
        }
        // `-` reads the prompt from stdin; `-o` writes only the last message.
        // Codex's shell can't be turned off, so its commands run under a
        // permission profile that reads only system files and has no
        // network: a recorded screen that says "run this" can't reach
        // `~/.misa`. `--ignore-user-config` keeps the user's own MCP servers
        // and settings out of Misa's runs; sign-in still comes from CODEX_HOME.
        NotesRunner::Codex => {
            let reply_file = work_dir.join("reply.md");
            let mut list = args(&[
                "exec",
                "--ignore-user-config",
                "--ephemeral",
                "--skip-git-repo-check",
                "--color",
                "never",
                "-c",
                "default_permissions=\"misa_runner\"",
                "-c",
                "permissions.misa_runner.filesystem={\":minimal\"=\"read\"}",
                "-c",
                "web_search=\"disabled\"",
                "-o",
            ]);
            list.push(reply_file.display().to_string());
            if let Some(model) = model {
                list.extend(["-m".to_string(), model.to_string()]);
            }
            list.push("-".into());
            Some(Invocation {
                program: programs.codex.clone(),
                args: list,
                stdin: Some(prompt.to_string()),
                private_files: Vec::new(),
                reply_file: Some(reply_file),
            })
        }
        // `run` takes a fixed message as its argument and the prompt as an
        // attached file (`--file`). It runs as Misa's own agent, defined in
        // an owner-only `opencode.json`, which denies every tool except
        // reading the prompt file (and Misa's tools, when given).
        NotesRunner::Opencode => {
            let prompt_file = work_dir.join(PROMPT_FILE_NAME);
            let config = opencode_config(&prompt_file, None);
            let mut list = args(&["run", "--agent", OPENCODE_AGENT_NAME, "--archived", "--file"]);
            list.push(prompt_file.display().to_string());
            if let Some(model) = model {
                list.extend(["-m".to_string(), model.to_string()]);
            }
            list.push(OPENCODE_MESSAGE.into());
            Some(Invocation {
                program: programs.opencode.clone(),
                args: list,
                stdin: None,
                private_files: vec![
                    (prompt_file, prompt.to_string()),
                    (work_dir.join(OPENCODE_CONFIG_FILE_NAME), config.to_string()),
                ],
                reply_file: None,
            })
        }
    }
}

/// Why a runner gave no reply. A `setup` fault lasts until a setting or an
/// install changes (no model chosen, a program that is not installed, a model
/// Ollama does not have), so another try cannot fix it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunnerFault {
    pub message: String,
    pub setup: bool,
}

impl RunnerFault {
    pub fn setup(message: impl Into<String>) -> Self {
        RunnerFault { message: message.into(), setup: true }
    }
}

/// A fault with no stated kind may pass by itself, so it may be tried again.
impl From<String> for RunnerFault {
    fn from(message: String) -> Self {
        RunnerFault { message, setup: false }
    }
}

impl From<&str> for RunnerFault {
    fn from(message: &str) -> Self {
        message.to_string().into()
    }
}

impl From<RunnerFault> for String {
    fn from(fault: RunnerFault) -> Self {
        fault.message
    }
}

impl std::fmt::Display for RunnerFault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// The one place that decides whether a job tries again after a runner
/// fault: a setup fault fails the job at once, any other fault is retried.
impl From<RunnerFault> for crate::worker::JobError {
    fn from(fault: RunnerFault) -> Self {
        if fault.setup {
            crate::worker::JobError::permanent(fault.message)
        } else {
            crate::worker::JobError::retry(fault.message)
        }
    }
}

/// What Ollama's refusal means. 404 is its answer for a model it does not
/// have (https://docs.ollama.com/api/errors), which only a new choice fixes.
fn ollama_refusal(status: reqwest::StatusCode, body: &Value, model: &str) -> RunnerFault {
    if status == reqwest::StatusCode::NOT_FOUND {
        return RunnerFault::setup(format!(
            "Ollama has no model named {model}: choose another in Settings, AI models, or pull it with `ollama pull {model}`"
        ));
    }
    format!("ollama answered {status}: {}", body["error"].as_str().unwrap_or("")).into()
}

/// Runs `runner` on `prompt` and returns its reply, or the reason it failed.
pub async fn run_runner(
    runner: NotesRunner,
    model: Option<&str>,
    prompt: &str,
    programs: &RunnerPrograms,
    work_dir: &Path,
    timeout: Duration,
) -> Result<String, RunnerFault> {
    let reply = match runner {
        NotesRunner::None => return Err(RunnerFault::setup("no runner is set: choose one in Settings, AI models")),
        NotesRunner::Ollama => {
            let model = model
                .ok_or_else(|| RunnerFault::setup("Ollama needs a model: choose one in Settings, AI models"))?;
            tokio::time::timeout(timeout, ollama_generate(programs.ollama_port, model, prompt))
                .await
                .map_err(|_| format!("ollama timed out after {}s", timeout.as_secs()))??
        }
        _ => {
            let call = invocation(runner, model, prompt, programs, work_dir).expect("an agent CLI runner");
            run_child(runner.name(), &call, &programs.search_path, work_dir, timeout).await?
        }
    };
    if reply.trim().is_empty() {
        return Err(format!("{} returned an empty reply", runner.name()).into());
    }
    Ok(reply)
}

/// The name agent CLIs know Misa's tool server by; Claude Code names each
/// tool `mcp__misa__<tool>`.
pub const MCP_SERVER_NAME: &str = "misa";

/// Misa's tools offered to an agent CLI: the command that serves them over
/// MCP (`misa mcp --only ...`) and the tool names it serves.
#[derive(Debug, Clone, PartialEq)]
pub struct McpTools {
    pub command: PathBuf,
    pub args: Vec<String>,
    pub names: Vec<String>,
}

/// The file in the work folder that tells Claude Code where Misa's tools are.
pub const CLAUDE_MCP_FILE_NAME: &str = "mcp.json";
/// OpenCode reads `opencode.json` from the folder it runs in.
pub const OPENCODE_CONFIG_FILE_NAME: &str = "opencode.json";
/// The agent Misa defines in that file and runs OpenCode as.
pub const OPENCODE_AGENT_NAME: &str = "misa";

/// OpenCode's config for a Misa run: one agent that denies every action,
/// then allows reading the prompt file and, when given, each of Misa's
/// tools (OpenCode names them `<server>_<tool>`). The last matching rule
/// wins, so the allows must follow the deny.
fn opencode_config(prompt_file: &Path, tools: Option<(Vec<String>, &[String])>) -> serde_json::Value {
    let rule = |action: &str, resource: &str, effect: &str| {
        serde_json::json!({ "action": action, "resource": resource, "effect": effect })
    };
    let mut permissions = vec![rule("*", "*", "deny"), rule("read", &prompt_file.display().to_string(), "allow")];
    let mut config = serde_json::json!({ "$schema": "https://opencode.ai/config.json" });
    if let Some((command, names)) = tools {
        permissions.extend(names.iter().map(|n| rule(&format!("{MCP_SERVER_NAME}_{n}"), "*", "allow")));
        config["mcp"] = serde_json::json!({ "servers": { MCP_SERVER_NAME: { "type": "local", "command": command } } });
    }
    config["agents"] = serde_json::json!({ OPENCODE_AGENT_NAME: {
        "description": "Misa: answers from the prompt and Misa's tools only",
        "mode": "primary",
        "permissions": permissions,
    } });
    config
}

/// The command line for an agent CLI that may call Misa's tools. Starts from
/// [`invocation`], so everything else stays as for notes and Ask:
/// - Claude Code: `--mcp-config` with an owner-only file, and only Misa's
///   tools in `--allowedTools`; `--tools ""` still turns off its own tools.
/// - Codex: the server set with `-c mcp_servers.misa.*`, limited to Misa's
///   tools and approved without a prompt.
/// - OpenCode: an owner-only `opencode.json` in the work folder.
pub fn invocation_with_tools(
    runner: NotesRunner,
    model: Option<&str>,
    prompt: &str,
    programs: &RunnerPrograms,
    work_dir: &Path,
    tools: &McpTools,
) -> Option<Invocation> {
    let mut call = invocation(runner, model, prompt, programs, work_dir)?;
    let command = tools.command.display().to_string();
    match runner {
        NotesRunner::Claude => {
            let file = work_dir.join(CLAUDE_MCP_FILE_NAME);
            let config = serde_json::json!({ "mcpServers": { MCP_SERVER_NAME: {
                "type": "stdio", "command": command, "args": tools.args } } });
            let at = call.args.iter().position(|a| a == "--strict-mcp-config")? + 1;
            call.args.splice(at..at, ["--mcp-config".to_string(), file.display().to_string()]);
            let at = call.args.iter().position(|a| a == "--tools")?;
            let mut allowed = vec!["--allowedTools".to_string()];
            allowed.extend(tools.names.iter().map(|n| format!("mcp__{MCP_SERVER_NAME}__{n}")));
            call.args.splice(at..at, allowed);
            call.private_files.push((file, config.to_string()));
        }
        NotesRunner::Codex => {
            // `-c` values are TOML; a JSON string or array of strings is valid TOML.
            let key = |k: &str| format!("mcp_servers.{MCP_SERVER_NAME}.{k}");
            let json = |v: serde_json::Value| v.to_string();
            let settings = [
                format!("{}={}", key("command"), json(command.into())),
                format!("{}={}", key("args"), json(tools.args.clone().into())),
                format!("{}={}", key("enabled_tools"), json(tools.names.clone().into())),
                format!("{}=\"auto\"", key("default_tools_approval_mode")),
            ];
            let at = call.args.len() - 1; // before the final `-` (prompt on stdin)
            call.args.splice(at..at, settings.into_iter().flat_map(|s| ["-c".to_string(), s]));
        }
        NotesRunner::Opencode => {
            let mut argv = vec![command];
            argv.extend(tools.args.iter().cloned());
            let config = opencode_config(&work_dir.join(PROMPT_FILE_NAME), Some((argv, &tools.names)));
            let file = work_dir.join(OPENCODE_CONFIG_FILE_NAME);
            let slot = call.private_files.iter_mut().find(|(path, _)| *path == file)?;
            slot.1 = config.to_string();
        }
        NotesRunner::None | NotesRunner::Ollama => return None,
    }
    Some(call)
}

/// Runs an agent CLI that may call Misa's tools, and returns its reply.
/// Ollama has no tool server; chat runs its own tool loop for it.
pub async fn run_runner_with_tools(
    runner: NotesRunner,
    model: Option<&str>,
    prompt: &str,
    programs: &RunnerPrograms,
    work_dir: &Path,
    timeout: Duration,
    tools: &McpTools,
) -> Result<String, RunnerFault> {
    let call = invocation_with_tools(runner, model, prompt, programs, work_dir, tools)
        .ok_or_else(|| format!("{} cannot be given Misa's tools as an agent CLI", runner.name()))?;
    let reply = run_child(runner.name(), &call, &programs.search_path, work_dir, timeout).await?;
    if reply.trim().is_empty() {
        return Err(format!("{} returned an empty reply", runner.name()).into());
    }
    Ok(reply)
}

async fn run_child(
    name: &str,
    call: &Invocation,
    search_path: &OsStr,
    work_dir: &Path,
    timeout: Duration,
) -> Result<String, RunnerFault> {
    let mut written = Vec::new();
    let mut result = Ok(String::new());
    for (file, text) in &call.private_files {
        if let Err(e) = write_private_file(file, text) {
            result = Err(format!("could not write {} for {name}: {e}", file_label(file)).into());
            break;
        }
        written.push(file);
    }
    if result.is_ok() {
        result = spawn_and_wait(name, call, search_path, work_dir, timeout).await;
    }
    // Removed on every outcome; a file that is already gone is fine.
    for file in written {
        match std::fs::remove_file(file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                result = result.and(Err(format!("could not remove {} for {name}: {e}", file_label(file)).into()));
            }
            _ => {}
        }
    }
    result
}

fn file_label(file: &Path) -> String {
    match file.file_name().and_then(|n| n.to_str()) {
        Some(PROMPT_FILE_NAME) => "the prompt file".into(),
        Some(other) => other.to_string(),
        None => file.display().to_string(),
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
) -> Result<String, RunnerFault> {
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
            std::io::ErrorKind::NotFound => RunnerFault::setup(format!(
                "{} not found: install it, or choose another runner in Settings, AI models",
                call.program.display()
            )),
            _ => format!("could not start {}: {e}", call.program.display()).into(),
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
            return Err(format!("{name} timed out after {}s and was stopped", timeout.as_secs()).into());
        }
    };
    let stdout = stdout.await.unwrap_or_default();
    let stderr = stderr.await.unwrap_or_default();
    if !status.success() {
        let last = stderr.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("");
        return Err(format!("{name} exited with {status}: {last}").into());
    }
    match &call.reply_file {
        Some(file) => std::fs::read_to_string(file)
            .map_err(|e| format!("{name} wrote no reply to {}: {e}", file.display()).into()),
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
async fn ollama_generate(port: u16, model: &str, prompt: &str) -> Result<String, RunnerFault> {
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
        return Err(ollama_refusal(status, &body, model));
    }
    if body["done_reason"] == "length" {
        return Err("ollama ran out of room before the note was finished".into());
    }
    body["response"]
        .as_str()
        .map(String::from)
        .ok_or_else(|| "ollama's answer has no response field".into())
}

/// Limits for one short completion. Each one is required: a completion
/// typed into another app must never run long.
pub struct CompletionLimits {
    /// Ollama's `num_predict`: the most tokens to generate, 1 to 2,048.
    pub max_tokens: u32,
    /// Ollama's `stop`: generation ends before any of these.
    pub stop: Vec<String>,
    /// Ollama's `temperature`. At 0 the same prompt gives the same reply.
    pub temperature: f32,
    /// The whole request is dropped after this long.
    pub timeout: Duration,
    /// Ollama's `keep_alive`: how long the model stays in memory after this
    /// request. `None` leaves Ollama's own time, 5 minutes unless changed.
    pub keep_loaded: Option<Duration>,
}

/// `POST /api/generate` for a short completion: the reply stops at
/// `limits.max_tokens` or a stop text, and a reply cut at the token limit is
/// a result, not an error, because the caller asked for a short text.
/// The reply is streamed: `on_text` gets the reply so far each time more of
/// it arrives, so the caller can show the first words before the last one
/// is generated. The context size is left to Ollama, so the loaded model is
/// reused. Options: https://docs.ollama.com/modelfile (num_predict, stop);
/// `keep_alive`: https://docs.ollama.com/faq.
pub async fn ollama_complete(
    port: u16,
    model: &str,
    prompt: &str,
    limits: &CompletionLimits,
    on_text: &mut (dyn FnMut(&str) + Send),
) -> Result<String, RunnerFault> {
    if !(1..=2_048).contains(&limits.max_tokens) {
        return Err(format!("max_tokens must be 1 to 2048, got {}", limits.max_tokens).into());
    }
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(limits.timeout)
        .build()
        .map_err(|e| format!("building the HTTP client: {e}"))?;
    let mut options = serde_json::json!({ "num_predict": limits.max_tokens, "temperature": limits.temperature });
    if !limits.stop.is_empty() {
        options["stop"] = serde_json::json!(limits.stop);
    }
    let mut request = serde_json::json!({
        "model": model,
        "prompt": prompt,
        "stream": true,
        "think": false,
        "options": options
    });
    if let Some(keep) = limits.keep_loaded {
        request["keep_alive"] = serde_json::json!(keep.as_secs());
    }
    let late = |e: reqwest::Error| -> RunnerFault {
        if e.is_timeout() {
            format!("ollama did not answer within {} ms", limits.timeout.as_millis()).into()
        } else {
            format!("ollama is not answering on 127.0.0.1:{port}: {e}").into()
        }
    };
    let mut response =
        client.post(format!("http://127.0.0.1:{port}/api/generate")).json(&request).send().await.map_err(late)?;
    let status = response.status();
    if !status.is_success() {
        let body: serde_json::Value = response
            .json()
            .await
            .map_err(|e| format!("ollama answered {status} with a body that is not JSON: {e}"))?;
        return Err(ollama_refusal(status, &body, model));
    }
    // One JSON object per line, each with the next piece of the reply.
    let mut reply: Option<String> = None;
    let mut unread: Vec<u8> = Vec::new();
    loop {
        let chunk = response.chunk().await.map_err(late)?;
        let ended = chunk.is_none();
        if let Some(bytes) = chunk {
            unread.extend_from_slice(&bytes);
        }
        if ended && !unread.is_empty() {
            unread.push(b'\n');
        }
        while let Some(at) = unread.iter().position(|byte| *byte == b'\n') {
            let line: Vec<u8> = unread.drain(..=at).collect();
            if line.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            let part: serde_json::Value = serde_json::from_slice(&line)
                .map_err(|e| format!("ollama answered {status} with a body that is not JSON: {e}"))?;
            if let Some(error) = part["error"].as_str() {
                return Err(format!("ollama: {error}").into());
            }
            if let Some(piece) = part["response"].as_str() {
                let so_far = reply.get_or_insert_with(String::new);
                if !piece.is_empty() {
                    so_far.push_str(piece);
                    on_text(so_far);
                }
            }
        }
        if ended {
            return reply.ok_or_else(|| "ollama's answer has no response field".into());
        }
    }
}

/// `POST /api/chat` with `stream: false`, the conversation and the tools the
/// model may call; returns the reply's `message`, which holds either text in
/// `content` or calls in `tool_calls`. Format:
/// https://docs.ollama.com/capabilities/tool-calling
/// The models Ollama has pulled, from `GET /api/tags`. Empty when Ollama
/// does not answer within 2 s or answers with something else, because the
/// list only offers choices and never decides one.
pub async fn ollama_model_names(port: u16) -> Vec<String> {
    let Ok(client) = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(2)).build() else {
        return Vec::new();
    };
    let Ok(response) = client.get(format!("http://127.0.0.1:{port}/api/tags")).send().await else {
        return Vec::new();
    };
    let Ok(body) = response.json::<Value>().await else {
        return Vec::new();
    };
    body["models"]
        .as_array()
        .map(|models| models.iter().filter_map(|m| m["name"].as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

pub async fn ollama_chat(port: u16, model: &str, messages: &[Value], tools: &[Value]) -> Result<Value, RunnerFault> {
    let client = reqwest::Client::builder()
        .no_proxy()
        .build()
        .map_err(|e| format!("building the HTTP client: {e}"))?;
    let sent = Value::Array(messages.to_vec()).to_string();
    let response = client
        .post(format!("http://127.0.0.1:{port}/api/chat"))
        .json(&serde_json::json!({
            "model": model,
            "messages": messages,
            "tools": tools,
            "stream": false,
            "think": false,
            "truncate": false,
            "shift": false,
            "options": { "num_ctx": ollama_context_tokens(&sent) }
        }))
        .send()
        .await
        .map_err(|e| format!("ollama is not answering on 127.0.0.1:{port}: {e}"))?;
    let status = response.status();
    let body: Value = response
        .json()
        .await
        .map_err(|e| format!("ollama answered {status} with a body that is not JSON: {e}"))?;
    if !status.is_success() {
        return Err(ollama_refusal(status, &body, model));
    }
    if body["done_reason"] == "length" {
        return Err("ollama ran out of room before the answer was finished".into());
    }
    match body.get("message") {
        Some(message) if message.is_object() => Ok(message.clone()),
        _ => Err("ollama's answer has no message field".into()),
    }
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

    /// A fake runner that also keeps a copy of each tool config file it finds
    /// in its work folder, with the file's mode, as `seen-<name>` and
    /// `mode-<name>`.
    fn fake_runner_reading_configs(dir: &Path, reply: &str) -> PathBuf {
        let script = format!(
            "#!/bin/sh\nfor a in \"$@\"; do printf '%s\\0' \"$a\"; done > '{dir}/argv'\n\
             cat > /dev/null\n\
             for f in {claude} {opencode}; do [ -f \"$f\" ] && cp \"$f\" \"seen-$f\" && stat -f %Lp \"$f\" > \"mode-$f\"; done\n\
             printf '%s' '{reply}'\n",
            dir = dir.display(),
            claude = CLAUDE_MCP_FILE_NAME,
            opencode = OPENCODE_CONFIG_FILE_NAME,
        );
        write_script(dir, "fake-runner", &script)
    }

    fn misa_tools() -> McpTools {
        McpTools {
            command: PathBuf::from("/Applications/Misa.app/Contents/MacOS/misa"),
            args: ["mcp", "--only", "search,timeline"].map(String::from).to_vec(),
            names: ["search", "timeline"].map(String::from).to_vec(),
        }
    }

    #[tokio::test]
    async fn claude_with_tools_gets_only_misa_tools_from_an_owner_only_config_that_is_removed() {
        let dir = tempfile::tempdir().unwrap();
        let fake = fake_runner_reading_configs(dir.path(), "answer");
        let reply = run_runner_with_tools(
            NotesRunner::Claude, None, "q", &all_fake(&fake), dir.path(), RUNNER_TIMEOUT, &misa_tools(),
        )
        .await
        .unwrap();
        assert_eq!(reply, "answer");
        let config = dir.path().join(CLAUDE_MCP_FILE_NAME).display().to_string();
        assert_eq!(
            recorded_argv(dir.path()),
            [
                "-p", "--output-format", "text", "--no-session-persistence", "--strict-mcp-config",
                "--mcp-config", config.as_str(),
                "--allowedTools", "mcp__misa__search", "mcp__misa__timeline",
                "--tools", "",
            ]
        );
        let seen: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.path().join("seen-mcp.json")).unwrap()).unwrap();
        assert_eq!(
            seen,
            serde_json::json!({ "mcpServers": { "misa": { "type": "stdio",
                "command": "/Applications/Misa.app/Contents/MacOS/misa",
                "args": ["mcp", "--only", "search,timeline"] } } })
        );
        assert_eq!(std::fs::read_to_string(dir.path().join("mode-mcp.json")).unwrap().trim(), "600");
        assert!(!dir.path().join(CLAUDE_MCP_FILE_NAME).exists(), "the config outlived the run");
    }

    #[tokio::test]
    async fn codex_with_tools_sets_the_misa_server_limited_and_approved_before_stdin() {
        let dir = tempfile::tempdir().unwrap();
        let fake = fake_runner(dir.path(), "answer");
        run_runner_with_tools(NotesRunner::Codex, None, "q", &all_fake(&fake), dir.path(), RUNNER_TIMEOUT, &misa_tools())
            .await
            .unwrap();
        let argv = recorded_argv(dir.path());
        let plain = invocation(NotesRunner::Codex, None, "q", &all_fake(&fake), dir.path()).unwrap().args;
        assert_eq!(argv[..plain.len() - 1], plain[..plain.len() - 1], "the notes flags changed");
        assert_eq!(
            argv[plain.len() - 1..],
            [
                "-c", "mcp_servers.misa.command=\"/Applications/Misa.app/Contents/MacOS/misa\"",
                "-c", "mcp_servers.misa.args=[\"mcp\",\"--only\",\"search,timeline\"]",
                "-c", "mcp_servers.misa.enabled_tools=[\"search\",\"timeline\"]",
                "-c", "mcp_servers.misa.default_tools_approval_mode=\"auto\"",
                "-",
            ]
        );
    }

    #[tokio::test]
    async fn opencode_with_tools_reads_an_owner_only_config_in_its_folder_that_is_removed() {
        let dir = tempfile::tempdir().unwrap();
        let fake = fake_runner_reading_configs(dir.path(), "answer");
        run_runner_with_tools(NotesRunner::Opencode, None, "q", &all_fake(&fake), dir.path(), RUNNER_TIMEOUT, &misa_tools())
            .await
            .unwrap();
        let plain = invocation(NotesRunner::Opencode, None, "q", &all_fake(&fake), dir.path()).unwrap().args;
        assert_eq!(recorded_argv(dir.path()), plain, "OpenCode's arguments changed");
        let seen: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.path().join("seen-opencode.json")).unwrap()).unwrap();
        assert_eq!(
            seen["mcp"]["servers"]["misa"],
            serde_json::json!({ "type": "local",
                "command": ["/Applications/Misa.app/Contents/MacOS/misa", "mcp", "--only", "search,timeline"] })
        );
        assert_eq!(std::fs::read_to_string(dir.path().join("mode-opencode.json")).unwrap().trim(), "600");
        assert!(!dir.path().join(OPENCODE_CONFIG_FILE_NAME).exists(), "the config outlived the run");
        assert!(!dir.path().join(PROMPT_FILE_NAME).exists(), "the prompt outlived the run");
    }

    /// The `opencode.json` an invocation would write, parsed.
    fn opencode_config_of(call: &Invocation) -> serde_json::Value {
        let (_, text) = call
            .private_files
            .iter()
            .find(|(path, _)| path.ends_with(OPENCODE_CONFIG_FILE_NAME))
            .expect("no opencode.json");
        serde_json::from_str(text).unwrap()
    }

    #[test]
    fn opencode_runs_as_misas_agent_that_may_only_read_its_prompt() {
        let dir = Path::new("/w");
        let call = invocation(NotesRunner::Opencode, None, "q", &RunnerPrograms::default(), dir).unwrap();
        let config = opencode_config_of(&call);
        assert_eq!(
            config["agents"][OPENCODE_AGENT_NAME]["permissions"],
            serde_json::json!([
                { "action": "*", "resource": "*", "effect": "deny" },
                { "action": "read", "resource": "/w/prompt.md", "effect": "allow" },
            ])
        );
        assert!(config.get("mcp").is_none(), "a notes run has no tool server");
    }

    #[test]
    fn opencode_with_tools_allows_only_misas_named_tools_after_the_deny() {
        let dir = Path::new("/w");
        let call = invocation_with_tools(NotesRunner::Opencode, None, "q", &RunnerPrograms::default(), dir, &misa_tools())
            .unwrap();
        let config = opencode_config_of(&call);
        assert_eq!(
            config["agents"][OPENCODE_AGENT_NAME]["permissions"],
            serde_json::json!([
                { "action": "*", "resource": "*", "effect": "deny" },
                { "action": "read", "resource": "/w/prompt.md", "effect": "allow" },
                { "action": "misa_search", "resource": "*", "effect": "allow" },
                { "action": "misa_timeline", "resource": "*", "effect": "allow" },
            ])
        );
        let files = call.private_files.iter().filter(|(p, _)| p.ends_with(OPENCODE_CONFIG_FILE_NAME)).count();
        assert_eq!(files, 1, "two opencode.json writes");
    }

    #[test]
    fn codex_never_gets_a_sandbox_flag_that_would_switch_off_the_permission_profile() {
        let call = invocation(NotesRunner::Codex, None, "q", &RunnerPrograms::default(), Path::new("/w")).unwrap();
        assert!(!call.args.iter().any(|a| a == "--sandbox" || a.starts_with("sandbox_mode")), "{:?}", call.args);
        assert!(call.args.iter().any(|a| a == "--ignore-user-config"));
    }

    #[tokio::test]
    async fn ollama_and_none_cannot_be_given_tools_as_a_cli() {
        let dir = tempfile::tempdir().unwrap();
        let programs = all_fake(Path::new("/bin/true"));
        for runner in [NotesRunner::Ollama, NotesRunner::None] {
            let err = run_runner_with_tools(runner, Some("m"), "q", &programs, dir.path(), RUNNER_TIMEOUT, &misa_tools())
                .await
                .unwrap_err().message;
            assert!(err.contains("cannot be given Misa's tools"), "{err}");
        }
    }

    const TRICKY_PROMPT: &str = "Date: 2026-12-21\nsay \"hi\"; $(touch pwned) `id` > out *";

    #[test]
    fn a_chosen_model_goes_before_the_last_argument_of_each_cli() {
        let programs = all_fake(Path::new("/bin/true"));
        let work = Path::new("/w");
        let claude = invocation(NotesRunner::Claude, Some("sonnet"), "p", &programs, work).unwrap().args;
        assert_eq!(
            claude,
            ["-p", "--output-format", "text", "--no-session-persistence", "--strict-mcp-config", "--model", "sonnet", "--tools", ""]
        );
        let codex = invocation(NotesRunner::Codex, Some("gpt-5"), "p", &programs, work).unwrap().args;
        assert_eq!(codex[codex.len() - 3..], ["-m", "gpt-5", "-"]);
        let opencode = invocation(NotesRunner::Opencode, Some("anthropic/sonnet"), "p", &programs, work).unwrap().args;
        assert_eq!(opencode[opencode.len() - 3..], ["-m", "anthropic/sonnet", OPENCODE_MESSAGE]);
        // No model: no flag, so the command line is the one the tests below pin.
        for runner in [NotesRunner::Claude, NotesRunner::Codex, NotesRunner::Opencode] {
            let args = invocation(runner, None, "p", &programs, work).unwrap().args;
            assert!(!args.iter().any(|a| a == "-m" || a == "--model"), "{args:?}");
        }
    }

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
                "exec", "--ignore-user-config", "--ephemeral", "--skip-git-repo-check", "--color",
                "never", "-c", "default_permissions=\"misa_runner\"",
                "-c", "permissions.misa_runner.filesystem={\":minimal\"=\"read\"}",
                "-c", "web_search=\"disabled\"", "-o", reply_file.as_str(), "-",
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
            ["run", "--agent", OPENCODE_AGENT_NAME, "--archived", "--file", prompt_file.as_str(), OPENCODE_MESSAGE]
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
            .unwrap_err().message;
        assert_eq!(std::fs::read_to_string(dir.path().join("seen")).unwrap(), TRICKY_PROMPT);
        assert!(!dir.path().join(PROMPT_FILE_NAME).exists(), "left behind after a failure");

        let hanging = fake_opencode(dir.path(), "exec sleep 30");
        run_runner(NotesRunner::Opencode, None, TRICKY_PROMPT, &all_fake(&hanging), dir.path(), Duration::from_millis(500))
            .await
            .unwrap_err().message;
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
            .unwrap_err().message;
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
            .unwrap_err().message;
        assert_eq!(err, "fake-claude-in-home not found: install it, or choose another runner in Settings, AI models");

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
            .unwrap_err().message;
        assert_eq!(err, "claude exited with exit status: 3: not logged in");

        let silent = write_script(dir.path(), "silent", "#!/bin/sh\ncat > /dev/null\n");
        let err = run_runner(NotesRunner::Claude, None, "Date: x", &all_fake(&silent), dir.path(), RUNNER_TIMEOUT)
            .await
            .unwrap_err().message;
        assert_eq!(err, "claude returned an empty reply");

        let missing = dir.path().join("no-such-program");
        let err = run_runner(NotesRunner::Codex, None, "Date: x", &all_fake(&missing), dir.path(), RUNNER_TIMEOUT)
            .await
            .unwrap_err().message;
        assert_eq!(
            err,
            format!("{} not found: install it, or choose another runner in Settings, AI models", missing.display())
        );

        let err = run_runner(NotesRunner::Ollama, None, "Date: x", &all_fake(&missing), dir.path(), RUNNER_TIMEOUT)
            .await
            .unwrap_err().message;
        assert_eq!(err, "Ollama needs a model: choose one in Settings, AI models");
    }

    /// A one-request HTTP server on 127.0.0.1 that answers like Ollama and
    /// hands back the request it received.
    pub(crate) async fn fake_ollama(reply: &'static str) -> (u16, tokio::task::JoinHandle<String>) {
        fake_ollama_answer(serde_json::json!({ "response": reply, "done": true, "done_reason": "stop" })).await
    }

    async fn fake_ollama_answer(body: serde_json::Value) -> (u16, tokio::task::JoinHandle<String>) {
        fake_ollama_status("200 OK", body).await
    }

    async fn fake_ollama_status(status: &'static str, body: serde_json::Value) -> (u16, tokio::task::JoinHandle<String>) {
        fake_ollama_text(status, body.to_string()).await
    }

    async fn fake_ollama_text(status: &'static str, body: String) -> (u16, tokio::task::JoinHandle<String>) {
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
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(answer.as_bytes()).await.unwrap();
            String::from_utf8_lossy(&request).into_owned()
        });
        (port, handle)
    }

    #[tokio::test]
    async fn ollama_model_names_come_from_its_tags_list() {
        let tags = serde_json::json!({ "models": [{ "name": "gemma4:12b" }, { "name": "llama3.2:latest" }] });
        let (port, server) = fake_ollama_answer(tags).await;
        assert_eq!(ollama_model_names(port).await, vec!["gemma4:12b".to_string(), "llama3.2:latest".to_string()]);
        let request = server.await.unwrap();
        assert!(request.starts_with("GET /api/tags HTTP/1.1\r\n"), "{request}");
    }

    #[tokio::test]
    async fn no_ollama_or_a_strange_answer_lists_no_models() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let closed = listener.local_addr().unwrap().port();
        drop(listener);
        assert!(ollama_model_names(closed).await.is_empty());
        let (port, _server) = fake_ollama_answer(serde_json::json!({ "models": "none" })).await;
        assert!(ollama_model_names(port).await.is_empty());
    }

    /// A fault only a setting or an install can fix fails a job at once;
    /// every other fault is tried again.
    #[tokio::test]
    async fn only_setup_faults_stop_a_job_from_trying_again() {
        let dir = tempfile::tempdir().unwrap();
        let run = |runner, model, programs: RunnerPrograms| {
            let dir = dir.path().to_path_buf();
            async move { run_runner(runner, model, "Date: x", &programs, &dir, RUNNER_TIMEOUT).await.unwrap_err() }
        };
        let missing = dir.path().join("no-such-program");
        let failing = write_script(dir.path(), "fail", "#!/bin/sh\nexit 3\n");
        let unknown = serde_json::json!({ "error": "model 'nope' not found" });
        let (no_model_port, _a) = fake_ollama_status("404 Not Found", unknown).await;
        let (busy_port, _b) = fake_ollama_status("500 Internal Server Error", serde_json::json!({ "error": "busy" })).await;
        let on_port = |port| RunnerPrograms { ollama_port: port, ..RunnerPrograms::default() };

        let setup = [
            run(NotesRunner::None, None, RunnerPrograms::default()).await,
            run(NotesRunner::Ollama, None, RunnerPrograms::default()).await,
            run(NotesRunner::Codex, None, all_fake(&missing)).await,
            run(NotesRunner::Ollama, Some("nope"), on_port(no_model_port)).await,
        ];
        for fault in setup {
            assert!(fault.setup, "{fault}");
            assert!(fault.message.contains("Settings, AI models"), "{fault}");
            assert!(crate::worker::JobError::from(fault).permanent);
        }
        let passing = [
            run(NotesRunner::Claude, None, all_fake(&failing)).await,
            run(NotesRunner::Ollama, Some("llama3.2"), on_port(busy_port)).await,
        ];
        for fault in passing {
            assert!(!fault.setup, "{fault}");
            assert!(!crate::worker::JobError::from(fault).permanent);
        }
    }

    #[tokio::test]
    async fn a_note_ollama_cut_short_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let answer = serde_json::json!({ "response": "## Summ", "done": true, "done_reason": "length" });
        let (port, _server) = fake_ollama_answer(answer).await;
        let programs = RunnerPrograms { ollama_port: port, ..RunnerPrograms::default() };
        let err = run_runner(NotesRunner::Ollama, Some("llama3.2"), "Date: x", &programs, dir.path(), RUNNER_TIMEOUT)
            .await
            .unwrap_err().message;
        assert_eq!(err, "ollama ran out of room before the note was finished");
    }

    #[tokio::test]
    async fn a_short_completion_sends_its_limits_and_keeps_a_reply_cut_at_the_limit() {
        let answer = serde_json::json!({ "response": " world and", "done": true, "done_reason": "length" });
        let (port, server) = fake_ollama_answer(answer).await;
        let limits = CompletionLimits {
            max_tokens: 24,
            stop: vec!["\n".to_string()],
            temperature: 0.0,
            timeout: Duration::from_secs(5),
            keep_loaded: None,
        };
        assert_eq!(ollama_complete(port, "llama3.2", "Hello", &limits, &mut |_| {}).await.unwrap(), " world and");
        let request = server.await.unwrap();
        assert!(request.starts_with("POST /api/generate HTTP/1.1\r\n"), "{request}");
        let body: serde_json::Value = serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(
            body,
            serde_json::json!({
                "model": "llama3.2",
                "prompt": "Hello",
                "stream": true,
                "think": false,
                "options": { "num_predict": 24, "temperature": 0.0, "stop": ["\n"] }
            })
        );
    }

    #[tokio::test]
    async fn a_short_completion_hands_over_the_reply_as_it_arrives_and_keeps_the_model_loaded() {
        // The last line has no line break, as a cut connection would leave it.
        let lines = [
            serde_json::json!({ "response": " world", "done": false }).to_string(),
            serde_json::json!({ "response": " and", "done": false }).to_string(),
            serde_json::json!({ "response": "", "done": true, "done_reason": "stop" }).to_string(),
        ];
        let (port, server) = fake_ollama_text("200 OK", lines.join("\n")).await;
        let limits = CompletionLimits {
            max_tokens: 8,
            stop: Vec::new(),
            temperature: 0.0,
            timeout: Duration::from_secs(5),
            keep_loaded: Some(Duration::from_secs(1_800)),
        };
        let mut seen: Vec<String> = Vec::new();
        let reply = ollama_complete(port, "llama3.2", "Hello", &limits, &mut |so_far| seen.push(so_far.to_string())).await;
        assert_eq!(reply.unwrap(), " world and");
        assert_eq!(seen, [" world", " world and"]);
        let request = server.await.unwrap();
        let body: serde_json::Value = serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap();
        assert_eq!(body["keep_alive"], 1_800);

        let failed = serde_json::json!({ "error": "the model stopped" }).to_string();
        let (port, _server) = fake_ollama_text("200 OK", format!("{}\n{failed}\n", lines[0])).await;
        let fault = ollama_complete(port, "llama3.2", "Hello", &limits, &mut |_| {}).await.unwrap_err();
        assert_eq!(fault.message, "ollama: the model stopped");
    }

    #[tokio::test]
    async fn a_short_completion_gives_up_at_its_timeout_and_names_a_missing_model() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let limits =
            CompletionLimits { max_tokens: 8, stop: Vec::new(), temperature: 0.0, timeout: Duration::from_millis(200), keep_loaded: None };
        let fault = ollama_complete(port, "llama3.2", "Hello", &limits, &mut |_| {}).await.unwrap_err();
        assert!(!fault.setup && fault.message.contains("did not answer within 200 ms"), "{}", fault.message);
        drop(listener);

        let (port, _server) = fake_ollama_status("404 Not Found", serde_json::json!({ "error": "model not found" })).await;
        let limits =
            CompletionLimits { max_tokens: 8, stop: Vec::new(), temperature: 0.0, timeout: Duration::from_secs(5), keep_loaded: None };
        let fault = ollama_complete(port, "nope", "Hello", &limits, &mut |_| {}).await.unwrap_err();
        assert!(fault.setup && fault.message.contains("no model named nope"), "{}", fault.message);

        let zero = CompletionLimits { max_tokens: 0, stop: Vec::new(), temperature: 0.0, timeout: Duration::from_secs(5), keep_loaded: None };
        assert!(ollama_complete(port, "m", "Hello", &zero, &mut |_| {}).await.unwrap_err().message.contains("max_tokens"));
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
