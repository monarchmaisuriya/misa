//! Add-ons: folders the person puts under `extensions` in the data folder,
//! each with an `extension.json` that lists actions on selected text.
//!
//! An add-on runs nothing until it is switched on. Switching it on stores a
//! digest of its files; a file that changes afterwards stops the add-on until
//! it is switched on again. A script runs from a private copy of the bytes
//! that were checked, with a small fixed environment, a time limit and an
//! output limit. The selected text reaches it on standard input and in the
//! file named by `MISA_TEXT_FILE`, never as a command-line argument, which
//! other programs could read.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use misa_writing::extension::{self, Manifest, Run};
use misa_writing::settings::WritingSettings;
use serde::Serialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::Hub;

pub const FOLDER: &str = "extensions";
pub const MANIFEST_FILE: &str = "extension.json";
const MAX_SCRIPT_BYTES: u64 = 1024 * 1024;
const MAX_OUTPUT_BYTES: u64 = 64 * 1024;
const MAX_FOLDERS: usize = 200;

/// The programs an add-on action starts. Tests point these at stand-ins.
#[derive(Clone, Debug)]
pub struct Programs {
    pub open: PathBuf,
    pub sh: PathBuf,
    pub osascript: PathBuf,
    pub shortcuts: PathBuf,
}

impl Default for Programs {
    fn default() -> Self {
        Self {
            open: "/usr/bin/open".into(),
            sh: "/bin/sh".into(),
            osascript: "/usr/bin/osascript".into(),
            shortcuts: "/usr/bin/shortcuts".into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ListedAction {
    pub id: String,
    pub title: String,
    #[serde(rename = "type")]
    pub kind: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Listed {
    pub identifier: String,
    pub name: String,
    pub description: String,
    pub version: String,
    /// `on`, `off`, `changed` (a file changed since it was switched on) or `invalid`.
    pub state: &'static str,
    pub error: String,
    pub actions: Vec<ListedAction>,
}

/// An add-on whose files were read and checked.
struct Checked {
    manifest: Manifest,
    digest: String,
    scripts: Vec<(String, Vec<u8>)>,
}

pub fn folder(data_dir: &Path) -> PathBuf {
    data_dir.join(FOLDER)
}

fn kind(run: &Run) -> &'static str {
    match run {
        Run::Url { .. } => "url",
        Run::Shell { .. } => "shell",
        Run::Applescript { .. } => "applescript",
        Run::Javascript { .. } => "javascript",
        Run::Shortcut { .. } => "shortcut",
    }
}

fn read_capped(path: &Path, most: u64) -> Result<Vec<u8>, String> {
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    // A link could point outside the add-on's folder.
    let facts = std::fs::symlink_metadata(path).map_err(|e| format!("{name}: {e}"))?;
    if !facts.is_file() {
        return Err(format!("{name}: is not a plain file"));
    }
    if facts.len() > most {
        return Err(format!("{name}: larger than {} KB", most / 1024));
    }
    std::fs::read(path).map_err(|e| format!("{name}: {e}"))
}

fn check(dir: &Path) -> Result<Checked, String> {
    let manifest_bytes = read_capped(&dir.join(MANIFEST_FILE), MAX_SCRIPT_BYTES)?;
    let manifest = extension::parse(std::str::from_utf8(&manifest_bytes).map_err(|_| "manifest: is not text".to_string())?)?;
    let mut scripts = Vec::new();
    for name in extension::script_files(&manifest) {
        scripts.push((name.to_string(), read_capped(&dir.join(name), MAX_SCRIPT_BYTES)?));
    }
    let parts: Vec<(&str, &[u8])> = scripts.iter().map(|(name, bytes)| (name.as_str(), bytes.as_slice())).collect();
    let digest = extension::digest(&manifest_bytes, &parts);
    Ok(Checked { manifest, digest, scripts })
}

fn folders(data_dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(folder(data_dir)) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| entry.path())
        .filter(|path| !path.file_name().is_some_and(|name| name.to_string_lossy().starts_with('.')))
        .collect();
    dirs.sort();
    dirs.truncate(MAX_FOLDERS);
    dirs
}

fn state_of(settings: &WritingSettings, checked: &Checked) -> &'static str {
    match settings.extensions.allowed.get(&checked.manifest.identifier) {
        Some(allowed) if *allowed == checked.digest => "on",
        Some(_) => "changed",
        None => "off",
    }
}

/// Every add-on folder, with whether it may run. Two folders that claim one
/// identifier are both refused, so neither can pass as the other.
pub fn list(data_dir: &Path, settings: &WritingSettings) -> Vec<Listed> {
    let checked: Vec<(PathBuf, Result<Checked, String>)> = folders(data_dir).into_iter().map(|dir| (dir.clone(), check(&dir))).collect();
    let claims = |identifier: &str| checked.iter().filter(|(_, c)| c.as_ref().is_ok_and(|c| c.manifest.identifier == identifier)).count();
    checked
        .iter()
        .map(|(dir, result)| {
            let folder_name = dir.file_name().unwrap_or_default().to_string_lossy().into_owned();
            match result {
                Ok(found) => {
                    let manifest = &found.manifest;
                    let twice = claims(&manifest.identifier) > 1;
                    Listed {
                        identifier: manifest.identifier.clone(),
                        name: manifest.name.clone(),
                        description: manifest.description.clone(),
                        version: manifest.version.clone(),
                        state: if twice { "invalid" } else { state_of(settings, found) },
                        error: if twice { format!("another folder also uses the identifier {}", manifest.identifier) } else { String::new() },
                        actions: manifest
                            .actions
                            .iter()
                            .enumerate()
                            .map(|(index, action)| ListedAction {
                                id: extension::action_id(&manifest.identifier, index),
                                title: action.title.clone(),
                                kind: kind(&action.run),
                            })
                            .collect(),
                    }
                }
                Err(error) => Listed {
                    identifier: folder_name.clone(),
                    name: folder_name,
                    description: String::new(),
                    version: String::new(),
                    state: "invalid",
                    error: error.clone(),
                    actions: Vec::new(),
                },
            }
        })
        .collect()
}

fn find(data_dir: &Path, identifier: &str) -> Result<(PathBuf, Checked), String> {
    let mut found: Vec<(PathBuf, Checked)> = folders(data_dir)
        .into_iter()
        .filter_map(|dir| check(&dir).ok().map(|checked| (dir, checked)))
        .filter(|(_, checked)| checked.manifest.identifier == identifier)
        .collect();
    match found.len() {
        0 => Err(format!("no usable add-on is called {identifier}")),
        1 => Ok(found.remove(0)),
        _ => Err(format!("more than one folder uses the identifier {identifier}")),
    }
}

/// Switches an add-on on (storing the digest of its files as they are now) or off.
pub fn switch(hub: &Hub, identifier: &str, on: bool) -> Result<(), String> {
    let digest = if on { Some(find(&hub.data_dir, identifier)?.1.digest) } else { None };
    hub.update(|settings| match digest {
        Some(digest) => {
            settings.extensions.allowed.insert(identifier.to_string(), digest);
        }
        None => {
            settings.extensions.allowed.remove(identifier);
        }
    })
    .map(|_| ())
}

fn first_line(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let line = text.lines().find(|line| !line.trim().is_empty()).unwrap_or("").trim();
    misa_writing::clean::clean_for_insert(line, false).chars().take(200).collect()
}

async fn read_most(reader: Option<impl tokio::io::AsyncRead + Unpin>, most: u64) -> Vec<u8> {
    let mut out = Vec::new();
    if let Some(reader) = reader {
        let _ = reader.take(most + 1).read_to_end(&mut out).await;
    }
    out
}

/// Starts a program with the text on standard input and waits for it, within
/// the time and output limits. Returns what it printed. It runs in `cwd`,
/// the scratch folder of this run: the add-on's own folder may hold files
/// the digest does not cover, so a script cannot reach them by a short name.
async fn run_program(mut command: tokio::process::Command, text: &str, cwd: &Path, text_file: &Path, limit: Duration) -> Result<Vec<u8>, String> {
    command
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("LANG", "en_US.UTF-8")
        .env("MISA_TEXT_FILE", text_file)
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = command.spawn().map_err(|e| format!("could not start: {e}"))?;
    let stdin = child.stdin.take();
    let input = text.to_string();
    // A program that never reads its input must not block the wait below.
    let feed = tokio::spawn(async move {
        if let Some(mut stdin) = stdin {
            let _ = stdin.write_all(input.as_bytes()).await;
        }
    });
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let work = async {
        let (out, err) = tokio::join!(read_most(stdout, MAX_OUTPUT_BYTES), read_most(stderr, MAX_OUTPUT_BYTES));
        if out.len() as u64 > MAX_OUTPUT_BYTES {
            return Err(format!("printed more than {} KB", MAX_OUTPUT_BYTES / 1024));
        }
        let status = child.wait().await.map_err(|e| e.to_string())?;
        if !status.success() {
            let said = first_line(&err);
            return Err(if said.is_empty() { format!("stopped with {status}") } else { said });
        }
        Ok(out)
    };
    let result = tokio::time::timeout(limit, work).await;
    feed.abort();
    // Leaving here drops the child, which stops a program that is still running.
    result.unwrap_or_else(|_| Err(format!("did not finish in {} seconds", limit.as_secs())))
}

fn private_file(dir: &Path, name: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let path = dir.join(name);
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path).map_err(|e| e.to_string())?;
    file.write_all(bytes).map_err(|e| e.to_string())?;
    Ok(path)
}

/// Runs one action of an add-on that is switched on and unchanged. Returns
/// what it printed, cleaned; empty when it printed nothing.
pub async fn run(hub: &Hub, programs: &Programs, identifier: &str, index: usize, text: &str) -> Result<String, String> {
    let settings = hub.settings();
    if !settings.extensions.enabled {
        return Err("add-ons are switched off in Settings, Selected text".into());
    }
    let (_, checked) = find(&hub.data_dir, identifier)?;
    match state_of(&settings, &checked) {
        "on" => {}
        "changed" => return Err(format!("{} changed since it was switched on; switch it on again to use it", checked.manifest.name)),
        _ => return Err(format!("{} is switched off", checked.manifest.name)),
    }
    let action = checked.manifest.actions.get(index).ok_or_else(|| format!("{} has no action {index}", checked.manifest.name))?;
    let limit = Duration::from_secs(settings.extensions.timeout_seconds as u64);
    let scratch = tempfile::Builder::new().prefix("misa-addon-").tempdir().map_err(|e| e.to_string())?;
    let text_file = private_file(scratch.path(), "text", text.as_bytes())?;
    // The copy that runs holds the bytes the digest was made from.
    let copy = |name: &str| -> Result<PathBuf, String> {
        let bytes = checked.scripts.iter().find(|(known, _)| known == name).map(|(_, bytes)| bytes.as_slice()).unwrap_or_default();
        private_file(scratch.path(), &format!("run-{name}"), bytes)
    };
    let label = format!("{}, {}", checked.manifest.name, action.title);
    let printed = match &action.run {
        Run::Url { url } => {
            let mut command = tokio::process::Command::new(&programs.open);
            command.arg(extension::fill_url(url, text));
            run_program(command, "", scratch.path(), &text_file, limit).await.map(|_| Vec::new())
        }
        Run::Shell { script } => {
            let mut command = tokio::process::Command::new(&programs.sh);
            command.arg(copy(script)?);
            run_program(command, text, scratch.path(), &text_file, limit).await
        }
        Run::Applescript { script } => {
            let mut command = tokio::process::Command::new(&programs.osascript);
            command.arg(copy(script)?);
            run_program(command, text, scratch.path(), &text_file, limit).await
        }
        Run::Javascript { script } => {
            let mut command = tokio::process::Command::new(&programs.osascript);
            command.arg("-l").arg("JavaScript").arg(copy(script)?);
            run_program(command, text, scratch.path(), &text_file, limit).await
        }
        Run::Shortcut { name } => {
            if name.starts_with('-') {
                return Err(format!("{label}: a shortcut name cannot start with '-'"));
            }
            let out_file = scratch.path().join("out");
            let mut command = tokio::process::Command::new(&programs.shortcuts);
            command.arg("run").arg(name).arg("--input-path").arg(&text_file).arg("--output-path").arg(&out_file);
            match run_program(command, "", scratch.path(), &text_file, limit).await {
                Ok(_) => Ok(read_capped(&out_file, MAX_OUTPUT_BYTES).unwrap_or_default()),
                Err(e) => Err(e),
            }
        }
    }
    .map_err(|e| format!("{label}: {e}"))?;
    let printed = String::from_utf8_lossy(&printed);
    Ok(misa_writing::clean::clean_for_insert(printed.trim_end_matches(['\n', '\r']), true))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hub_with(extension_json: &str, files: &[(&str, &str)]) -> (tempfile::TempDir, Hub) {
        let dir = tempfile::tempdir().unwrap();
        let addon = folder(dir.path()).join("tools");
        std::fs::create_dir_all(&addon).unwrap();
        std::fs::write(addon.join(MANIFEST_FILE), extension_json).unwrap();
        for (name, body) in files {
            std::fs::write(addon.join(name), body).unwrap();
        }
        let hub = Hub::open(dir.path());
        let mut settings = (*hub.settings()).clone();
        settings.extensions.enabled = true;
        hub.replace_settings(settings).unwrap();
        (dir, hub)
    }

    const SHELL: &str = r#"{"identifier":"com.example.tools","name":"Tools","actions":[
        {"title":"Upper","type":"shell","script":"upper.sh"},
        {"title":"Look up","type":"url","url":"https://example.com/?q={query}"}]}"#;
    const UPPER: &str = "tr a-z A-Z\n";

    fn listed(hub: &Hub) -> Listed {
        list(&hub.data_dir, &hub.settings()).remove(0)
    }

    #[tokio::test]
    async fn an_add_on_runs_only_after_it_is_switched_on() {
        let (_dir, hub) = hub_with(SHELL, &[("upper.sh", UPPER)]);
        assert_eq!(listed(&hub).state, "off");
        let refused = run(&hub, &Programs::default(), "com.example.tools", 0, "hello").await.unwrap_err();
        assert!(refused.contains("switched off"), "{refused}");
        switch(&hub, "com.example.tools", true).unwrap();
        assert_eq!(listed(&hub).state, "on");
        assert_eq!(run(&hub, &Programs::default(), "com.example.tools", 0, "hello").await.unwrap(), "HELLO");
        switch(&hub, "com.example.tools", false).unwrap();
        assert!(run(&hub, &Programs::default(), "com.example.tools", 0, "hello").await.is_err());
    }

    #[tokio::test]
    async fn a_changed_script_stops_the_add_on_until_it_is_switched_on_again() {
        let (dir, hub) = hub_with(SHELL, &[("upper.sh", UPPER)]);
        switch(&hub, "com.example.tools", true).unwrap();
        let marker = dir.path().join("ran");
        let script = folder(dir.path()).join("tools/upper.sh");
        std::fs::write(&script, format!("touch {}\n", marker.display())).unwrap();
        assert_eq!(listed(&hub).state, "changed");
        let refused = run(&hub, &Programs::default(), "com.example.tools", 0, "hello").await.unwrap_err();
        assert!(refused.contains("changed since"), "{refused}");
        assert!(!marker.exists(), "the changed script must not have run");
        switch(&hub, "com.example.tools", true).unwrap();
        assert_eq!(listed(&hub).state, "on");
    }

    #[tokio::test]
    async fn the_master_switch_for_add_ons_stops_every_run() {
        let (_dir, hub) = hub_with(SHELL, &[("upper.sh", UPPER)]);
        switch(&hub, "com.example.tools", true).unwrap();
        let mut settings = (*hub.settings()).clone();
        settings.extensions.enabled = false;
        hub.replace_settings(settings).unwrap();
        assert!(run(&hub, &Programs::default(), "com.example.tools", 0, "hello").await.unwrap_err().contains("switched off in Settings"));
    }

    #[tokio::test]
    async fn the_text_is_on_standard_input_and_in_a_private_file_never_an_argument() {
        let script = "printf '%s|' \"$#\"\ncat \"$MISA_TEXT_FILE\"\nprintf '|'\nstat -f '%Lp' \"$MISA_TEXT_FILE\"\n";
        let (_dir, hub) = hub_with(SHELL, &[("upper.sh", script)]);
        switch(&hub, "com.example.tools", true).unwrap();
        let out = run(&hub, &Programs::default(), "com.example.tools", 0, "secret words").await.unwrap();
        assert_eq!(out, "0|secret words|600");
    }

    #[tokio::test]
    async fn a_script_runs_in_its_own_empty_folder_not_the_add_on_folder() {
        let (dir, hub) = hub_with(SHELL, &[("upper.sh", "ls | tr '\\n' ' '\ncat helper.txt\n"), ("helper.txt", "unchecked")]);
        switch(&hub, "com.example.tools", true).unwrap();
        let fault = run(&hub, &Programs::default(), "com.example.tools", 0, "").await.unwrap_err();
        assert!(fault.contains("helper.txt"), "a file the digest does not cover must be out of reach: {fault}");
        assert!(folder(dir.path()).join("tools").join("helper.txt").exists());
    }

    #[tokio::test]
    async fn the_environment_is_small_and_fixed() {
        std::env::set_var("MISA_TEST_LEAK", "leak");
        let (_dir, hub) = hub_with(SHELL, &[("upper.sh", "env | sort | cut -d= -f1 | tr '\\n' ' '\n")]);
        switch(&hub, "com.example.tools", true).unwrap();
        let out = run(&hub, &Programs::default(), "com.example.tools", 0, "").await.unwrap();
        let names: Vec<&str> = out.split_whitespace().filter(|name| !matches!(*name, "PWD" | "SHLVL" | "_" | "OLDPWD")).collect();
        assert_eq!(names, ["LANG", "MISA_TEXT_FILE", "PATH"], "{out}");
    }

    #[tokio::test]
    async fn a_script_that_never_ends_is_stopped_at_the_time_limit() {
        let (_dir, hub) = hub_with(SHELL, &[("upper.sh", "sleep 30\n")]);
        switch(&hub, "com.example.tools", true).unwrap();
        let mut settings = (*hub.settings()).clone();
        settings.extensions.timeout_seconds = 1;
        hub.replace_settings(settings).unwrap();
        let started = std::time::Instant::now();
        let error = run(&hub, &Programs::default(), "com.example.tools", 0, "x").await.unwrap_err();
        assert!(error.contains("did not finish in 1 seconds"), "{error}");
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[tokio::test]
    async fn too_much_output_and_a_failed_script_are_errors_in_plain_words() {
        let (_dir, hub) = hub_with(SHELL, &[("upper.sh", "head -c 70000 /dev/zero | tr '\\0' a\n")]);
        switch(&hub, "com.example.tools", true).unwrap();
        let error = run(&hub, &Programs::default(), "com.example.tools", 0, "x").await.unwrap_err();
        assert!(error.contains("printed more than 64 KB"), "{error}");

        let (_dir, hub) = hub_with(SHELL, &[("upper.sh", "echo 'no such thing' >&2\nexit 3\n")]);
        switch(&hub, "com.example.tools", true).unwrap();
        let error = run(&hub, &Programs::default(), "com.example.tools", 0, "x").await.unwrap_err();
        assert_eq!(error, "Tools, Upper: no such thing");
    }

    #[tokio::test]
    async fn a_url_action_opens_the_filled_address() {
        let (dir, hub) = hub_with(SHELL, &[("upper.sh", UPPER)]);
        switch(&hub, "com.example.tools", true).unwrap();
        let seen = dir.path().join("opened");
        let stand_in = dir.path().join("open.sh");
        std::fs::write(&stand_in, format!("#!/bin/sh\nprintf '%s' \"$1\" > {}\n", seen.display())).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&stand_in, std::fs::Permissions::from_mode(0o700)).unwrap();
        let programs = Programs { open: stand_in, ..Default::default() };
        assert_eq!(run(&hub, &programs, "com.example.tools", 1, "a b&c").await.unwrap(), "");
        assert_eq!(std::fs::read_to_string(seen).unwrap(), "https://example.com/?q=a%20b%26c");
    }

    #[test]
    fn a_broken_manifest_a_linked_script_and_a_shared_identifier_are_invalid() {
        let (dir, hub) = hub_with("{not json", &[]);
        let broken = listed(&hub);
        assert_eq!((broken.state, broken.identifier.as_str()), ("invalid", "tools"));
        assert!(broken.error.starts_with("manifest:"), "{}", broken.error);
        assert!(switch(&hub, "tools", true).is_err());
        drop(dir);

        let (dir, hub) = hub_with(SHELL, &[]);
        std::os::unix::fs::symlink("/bin/echo", folder(dir.path()).join("tools/upper.sh")).unwrap();
        let linked = listed(&hub);
        assert_eq!(linked.state, "invalid");
        assert!(linked.error.contains("not a plain file"), "{}", linked.error);

        let (dir, hub) = hub_with(SHELL, &[("upper.sh", UPPER)]);
        let twin = folder(dir.path()).join("twin");
        std::fs::create_dir_all(&twin).unwrap();
        std::fs::write(twin.join(MANIFEST_FILE), SHELL).unwrap();
        std::fs::write(twin.join("upper.sh"), UPPER).unwrap();
        assert!(list(&hub.data_dir, &hub.settings()).iter().all(|found| found.state == "invalid"));
        assert!(switch(&hub, "com.example.tools", true).is_err());
    }
}
