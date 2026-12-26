//! Private dictations. The recorder owns the index. Only the window sees
//! the paths a person chooses in the Mac's import and export dialogs.
use crate::local_api;
use crate::app::{Section, Shell};
use crate::parts::{Confirm, Group};
use crate::sound::{Sound, Speakers};
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::input::Input;
use anyhow::{Context, Result, ensure};
use dioxus::prelude::*;
use misa_config::voice_history::{Action, Entry, History, Retention, MAX_SAMPLES, audio_path};
use rfd::AsyncFileDialog;
use std::path::{Path, PathBuf};
use std::time::Duration;

const OPTIONS: [(Retention, &str); 7] = [
    (Retention::Five, "Last 5"),
    (Retention::Twenty, "Last 20"),
    (Retention::Fifty, "Last 50"),
    (Retention::ThreeDays, "3 days"),
    (Retention::TwoWeeks, "2 weeks"),
    (Retention::NinetyDays, "90 days"),
    (Retention::Forever, "Until I delete"),
];

#[derive(Clone, Copy)]
enum Work {
    Change(Action),
    Import,
    Export(u64, bool),
    Copy(u64),
}

#[derive(Clone, Copy, Default)]
struct Review {
    serial: u64,
    pending: Option<Action>,
}

impl Review {
    fn ask(&mut self, action: Action) {
        self.serial += 1;
        self.pending = Some(action);
    }

    fn clear(&mut self) {
        self.serial += 1;
        self.pending = None;
    }

    fn filter_changed(&mut self) { self.clear(); }

    fn take(&mut self, serial: u64, action: Action, busy: bool) -> Option<Action> {
        if busy || self.serial != serial || self.pending != Some(action) { return None; }
        self.clear();
        Some(action)
    }
}

enum Request {
    Change(Action),
    Begin,
    Audio(u64, Vec<u8>),
}

async fn request<T: serde::de::DeserializeOwned>(dir: &Path, action: Request) -> Result<T> {
    let port = local_api::port(dir)?;
    let token = local_api::token(dir, "control-token")?.context("Start the Misa recorder first.")?;
    let client = local_api::client(Duration::from_secs(1800))?;
    let url = format!("http://127.0.0.1:{port}/control/voice");
    let response = match action {
        Request::Change(action) => client.post(format!("{url}/history")).json(&action),
        Request::Begin => client.post(format!("{url}/begin")),
        Request::Audio(job, bytes) => client.post(format!("{url}/import/{job}")).body(bytes),
    }.bearer_auth(token).send().await.context("Could not reach the recorder. Start Misa and refresh.")?;
    if !response.status().is_success() {
        let body = response.json::<serde_json::Value>().await.context("The recorder could not open history. Refresh and try again.")?;
        anyhow::bail!("{}", body["error"].as_str().unwrap_or("Could not update history. Refresh and try again."));
    }
    Ok(response.json().await?)
}

async fn decode(path: &Path) -> Result<Vec<u8>> {
    ensure!(path.is_absolute() && path.is_file(), "Choose a local audio or video file.");
    let ffmpeg = misa_core::find_ffmpeg_path().context("Misa needs ffmpeg to import audio.")?;
    // Read one extra second to detect overflow instead of truncating a file.
    let output = misa_core::ffmpeg_cmd_async(ffmpeg)
        .kill_on_drop(true)
        .args(["-nostdin", "-v", "error", "-xerror", "-protocol_whitelist", "file",
            "-format_whitelist", "wav,mp3,mov,mp4,m4a,3gp,3g2,mj2,flac,ogg,matroska,webm,aac,aiff", "-i"])
        .arg(path)
        .args(["-map", "0:a:0", "-vn", "-ac", "1", "-ar", "16000", "-t", "1801", "-f", "s16le", "pipe:1"])
        .stderr(std::process::Stdio::null()).output().await?;
    ensure!(output.status.success() && !output.stdout.is_empty(), "Could not read the audio track. Choose a different file.");
    ensure!(output.stdout.len() <= MAX_SAMPLES * 2, "Choose a recording of 30 minutes or less.");
    Ok(output.stdout)
}

async fn export(dir: &Path, entry: &Entry, audio: bool) -> Result<bool> {
    let ext = if audio { "wav" } else { "txt" };
    let Some(file) = AsyncFileDialog::new().set_title("Export an unencrypted copy")
        .set_file_name(format!("dictation-{}.{}", entry.id, ext)).save_file().await else { return Ok(false) };
    let target = file.path().to_path_buf();
    let entry = entry.clone();
    let root = dir.to_path_buf();
    tokio::task::spawn_blocking(move || write_export(&root, &entry, audio, &target)).await??;
    Ok(true)
}

fn recording(dir: &Path, id: u64) -> Result<PathBuf> {
    let path = audio_path(dir, id);
    ensure!(path.canonicalize()? == audio_path(&dir.canonicalize()?, id) && path.is_file(),
        "Recording moved. Refresh history.");
    Ok(path)
}

fn write_export(dir: &Path, entry: &Entry, audio: bool, target: &Path) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    use std::io::Write;
    let parent = target.parent().context("Choose a folder.")?.canonicalize()?;
    ensure!(!parent.starts_with(dir.canonicalize()?), "Choose a folder outside Misa's private data.");
    let bytes = if audio { misa_db::sealed::read_data_file(&recording(dir, entry.id)?)? } else { entry.text.as_bytes().to_vec() };
    let mut out = std::fs::OpenOptions::new().create_new(true).write(true).mode(0o600).open(target)
        .context("Choose a new file name in a writable folder.")?;
    out.write_all(&bytes)?;
    out.sync_all()?;
    Ok(())
}

fn matches(entry: &Entry, query: &str, favorites: bool) -> bool {
    let term = query.trim().to_lowercase();
    (!favorites || entry.favorite) && (entry.text.to_lowercase().contains(&term)
        || entry.rewrite.as_ref().is_some_and(|edit| edit.original.to_lowercase().contains(&term)))
}

#[component]
pub fn VoiceHistory(data_dir: PathBuf) -> Element {
    let dir = use_signal(|| data_dir);
    let mut history = use_signal(History::default);
    let mut loaded = use_signal(|| false);
    let mut status = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut transcribing = use_signal(|| None::<u64>);
    let mut query = use_signal(String::new);
    let mut favorites = use_signal(|| false);
    let mut confirm = use_signal(Review::default);
    let shell = use_context::<Shell>();
    let visit = use_memo(move || ((shell.nav)().generation, (shell.get_started)()));
    use_effect(move || {
        let _ = visit();
        confirm.write().clear();
    });
    let generation = visit().0;
    let active = move || {
        let nav = shell.nav.peek();
        nav.open == Section::CallsVoice && nav.generation == generation && !*shell.get_started.peek()
    };
    let mut player = use_signal(Speakers::default);
    let run = use_callback(move |work: Work| {
        if *busy.peek() { return; }
        busy.set(true);
        confirm.write().clear();
        let dir = dir.peek().clone();
        let target = match work {
            Work::Copy(id) | Work::Export(id, _) => history.peek().entries.iter().find(|e| e.id == id).cloned(),
            _ => None,
        };
        status.set(String::new());
        spawn(async move {
            let result: Result<&str> = async {
                let action = match work {
                    Work::Change(action) => {
                        let action = if let Action::Retry(id, _) = action {
                            let job = request(&dir, Request::Begin).await?;
                            transcribing.set(Some(job));
                            Action::Retry(id, job)
                        } else { action };
                        if matches!(action, Action::Delete(_) | Action::Keep(_) | Action::Enable(false)) { player.write().stop(); }
                        Request::Change(action)
                    }
                    Work::Copy(_) => {
                        super::agents::copy_text(&target.context("Refresh history.")?.text).await?;
                        return Ok("Transcript copied.");
                    }
                    Work::Export(_, audio) => {
                        return Ok(if export(&dir, &target.context("Refresh history.")?, audio).await? { "Copy exported." } else { "" });
                    }
                    Work::Import => {
                        let Some(file) = AsyncFileDialog::new().set_title("Import audio or video")
                            .add_filter("Audio or video", &["wav", "mp3", "m4a", "mp4", "mov", "flac", "ogg", "mkv", "webm", "aac", "aiff"])
                            .pick_file().await else { return Ok("") };
                        status.set("Reading audio…".into());
                        let pcm = decode(file.path()).await?;
                        let job = request(&dir, Request::Begin).await?;
                        transcribing.set(Some(job));
                        Request::Audio(job, pcm)
                    }
                };
                status.set(if transcribing.peek().is_some() { "Transcribing…" } else { "Updating history…" }.into());
                history.set(request(&dir, action).await?);
                loaded.set(true);
                Ok(match work {
                    Work::Change(Action::Delete(_)) => "Recording and transcript deleted.",
                    Work::Change(Action::Retry(_, _)) => "Transcript updated.",
                    Work::Import => "Recording imported.",
                    _ => "",
                })
            }.await;
            status.set(match result { Ok(message) => message.into(), Err(error) => {
                let message = format!("{error:#}");
                if message != "Transcription canceled." { crate::app::action_failed(message.clone()); }
                message
            } });
            transcribing.set(None);
            busy.set(false);
        });
    });
    use_effect(move || run.call(Work::Change(Action::List)));
    let current = history.read();
    let enabled = current.enabled;
    let disabled = busy();
    let review = confirm();
    let serial = review.serial;
    let mut ask = move |action| {
        if active() && !*busy.peek() && confirm.peek().serial == serial {
            confirm.write().ask(action);
        }
    };
    let cancel = move |_| {
        if confirm.peek().serial == serial { confirm.write().clear(); }
    };
    let mut apply = move |action| {
        if !active() { return; }
        let approved = confirm.write().take(serial, action, *busy.peek());
        if let Some(action) = approved { run.call(Work::Change(action)); }
    };
    let pending = match review.pending { Some(Action::Keep(keep)) => keep, _ => current.keep };
    let mut count = use_signal(|| 10usize);
    let found = current.entries.iter().filter(|e| matches(e, &query.read(), favorites())).collect::<Vec<_>>();
    rsx! {
        Group { title: "Dictation history", about: "Save audio, original text, edits and rewriting instructions on this Mac. Turning this off keeps existing items.",
            div { class: "flex flex-col gap-3 p-3 text-sm",
                div { class: "flex flex-wrap items-center gap-2",
                    if loaded() {
                        Button { variant: ButtonVariant::Outline, size: ButtonSize::Sm, disabled,
                            onclick: move |_| run.call(Work::Change(Action::Enable(!enabled))),
                            if enabled { "Stop saving" } else { "Save dictations" }
                        }
                    }
                    Button { variant: ButtonVariant::Outline, size: ButtonSize::Sm, disabled,
                        onclick: move |_| run.call(Work::Change(Action::List)), "Refresh"
                    }
                    if enabled {
                        Button { variant: ButtonVariant::Outline, size: ButtonSize::Sm, disabled,
                            onclick: move |_| run.call(Work::Import), "Import audio or video"
                        }
                    }
                    if let Some(job) = transcribing() {
                        Button { variant: ButtonVariant::Outline, size: ButtonSize::Sm, onclick: move |_| {
                            let dir = dir.peek().clone();
                            spawn(async move {
                                match request::<History>(&dir, Request::Change(Action::Cancel(job))).await {
                                    Ok(_) => if *transcribing.peek() == Some(job) { status.set("Cancel requested. Waiting for the model to finish…".into()); },
                                    Err(error) => status.set(error.to_string()),
                                }
                            });
                        }, "Cancel transcription" }
                    }
                }
                if enabled {
                    label { class: "flex flex-wrap items-center gap-2",
                        "Keep dictations"
                        select { id: "voice-keep", class: "h-8 rounded-md border border-input bg-transparent px-2", disabled,
                            value: "{pending:?}",
                            onchange: move |event| {
                                if let Some(&(keep, _)) = OPTIONS.iter().find(|(keep, _)| format!("{keep:?}") == event.value()) {
                                    ask(Action::Keep(keep));
                                }
                            },
                            for (keep, label) in OPTIONS {
                                option { value: "{keep:?}", selected: pending == keep, "{label}" }
                            }
                        }
                    }
                    p { class: "text-muted-foreground", "Cleanup runs when history opens or changes. Favorites and imports stay until deleted. Import up to 30 minutes per file." }
                }
                if let Some(Action::Keep(keep)) = review.pending {
                    for (option, label) in OPTIONS {
                        if option == keep {
                            Confirm { key: "{serial}", return_focus: "voice-keep",
                                question: "Apply “{label}”? Items outside this limit will be permanently deleted.",
                                yes: "Apply cleanup", destructive: true,
                                on_cancel: cancel, on_yes: move |_| apply(Action::Keep(keep))
                            }
                        }
                    }
                }
                if !status.read().is_empty() {
                    p { class: "wrap-break-word", role: "status", "{status}" }
                }
                if loaded() && current.entries.is_empty() {
                    p { class: "text-muted-foreground",
                        if enabled { "Dictate with the shortcut or import a recording, then refresh." }
                        else { "History is off. Enable saving to keep new dictations." }
                    }
                } else if !current.entries.is_empty() {
                    label { class: "flex flex-col gap-1", "Search transcripts"
                        Input { value: query(), oninput: move |event: FormEvent| {
                            confirm.write().filter_changed();
                            query.set(event.value());
                        } }
                    }
                    label { class: "flex items-center gap-2",
                        input { r#type: "checkbox", checked: favorites(), onchange: move |event| {
                            confirm.write().filter_changed();
                            favorites.set(event.checked());
                        } }
                        "Favorites only"
                    }
                    if found.is_empty() { p { "No matches. Change the search or filter." } }
                }
            }
            for entry in found.iter().take(count()) {
                {
                    let id = entry.id;
                    let favorite = entry.favorite;
                    let entry_imported = entry.imported;
                    let date = misa_time::DateTime::from_timestamp_secs(entry.timestamp)
                        .map(|date| date.with_timezone(&misa_time::Local).format("%b %d, %Y %H:%M").to_string()).unwrap_or_default();
                    rsx! {
                        div { key: "{id}", class: "flex min-w-0 flex-col gap-2 p-3 text-sm",
                            p { class: "text-muted-foreground", "{date} · {entry.seconds} s" if entry.imported { " · Imported" } }
                            p { class: "wrap-break-word", "{entry.text}" }
                            if let Some(edit) = &entry.rewrite {
                                details { class: "min-w-0",
                                    summary { class: "cursor-pointer font-medium", "Original and instructions" }
                                    p { class: "mt-2 whitespace-pre-wrap wrap-break-word", "{edit.original}" }
                                    p { class: "mt-2 text-muted-foreground whitespace-pre-wrap wrap-break-word", "Instructions · {edit.prompt}" }
                                }
                            }
                            div { class: "flex flex-wrap items-center gap-2",
                                Button { variant: ButtonVariant::Outline, size: ButtonSize::Sm, disabled, onclick: move |_| {
                                    if !recording(&dir.read(), id).is_ok_and(|path| player.write().play(&[path], 1.)) {
                                        crate::app::action_failed("Could not play this recording.".into());
                                        status.set("Could not play this recording.".into());
                                    }
                                }, "Play" }
                                Button { variant: ButtonVariant::Outline, size: ButtonSize::Sm, onclick: move |_| player.write().stop(), "Stop" }
                                Button { variant: ButtonVariant::Outline, size: ButtonSize::Sm, disabled, onclick: move |_| run.call(Work::Copy(id)), "Copy" }
                                Button { id: "voice-favorite-{id}", variant: ButtonVariant::Outline, size: ButtonSize::Sm, disabled,
                                    onclick: move |_| {
                                        if favorite && !entry_imported {
                                            ask(Action::UnfavoriteAndPrune(id));
                                        } else {
                                            run.call(Work::Change(Action::Favorite(id, !favorite)));
                                        }
                                    },
                                    if favorite { "Remove favorite" } else { "Favorite" }
                                }
                                if enabled {
                                    Button { id: "voice-retry-{id}", variant: ButtonVariant::Outline, size: ButtonSize::Sm, disabled,
                                        onclick: move |_| ask(Action::Retry(id, 0)), "Transcribe again" }
                                }
                                Button { variant: ButtonVariant::Outline, size: ButtonSize::Sm, disabled, onclick: move |_| run.call(Work::Export(id, false)), "Export text" }
                                Button { variant: ButtonVariant::Outline, size: ButtonSize::Sm, disabled, onclick: move |_| run.call(Work::Export(id, true)), "Export WAV" }
                                Button { id: "voice-delete-{id}", variant: ButtonVariant::Ghost, size: ButtonSize::Sm, disabled, onclick: move |_| ask(Action::Delete(id)), "Delete" }
                            }
                            if let Some(action @ (Action::Delete(target) | Action::Retry(target, _) | Action::UnfavoriteAndPrune(target))) = review.pending && target == id {
                                {
                                    let (trigger, question, yes) = if action == Action::Delete(id) {
                                        ("delete", "Permanently delete this recording and transcript?", "Delete recording")
                                    } else if action == Action::UnfavoriteAndPrune(id) {
                                        ("favorite", "Remove favorite? Cleanup will delete this recording if it is outside the limit.", "Remove favorite")
                                    } else {
                                        ("retry", "Replace this transcript and any saved edit details?", "Replace transcript")
                                    };
                                    rsx! {
                                        Confirm { key: "{serial}", return_focus: "voice-{trigger}-{id}",
                                            question: "{date} · {entry.seconds} s. {question}", yes: "{yes}",
                                            destructive: true, on_cancel: cancel, on_yes: move |_| apply(action)
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if found.len() > count() {
                Button { variant: ButtonVariant::Outline, size: ButtonSize::Sm, onclick: move |_| count += 10, "Show more" }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_changes_expire_voice_reviews() {
        for action in [Action::Delete(1), Action::Retry(1, 0), Action::UnfavoriteAndPrune(1), Action::Keep(Retention::Five)] {
            let mut review = Review::default();
            review.ask(action);
            let id = review.serial;
            review.filter_changed();
            review.filter_changed();
            assert!(review.pending.is_none(), "filter roundtrip restored {action:?}");
            assert_eq!(review.take(id, action, false), None);
        }
    }

    #[test]
    fn voice_confirmation_consumes_only_the_current_action_once() {
        for action in [Action::Delete(1), Action::Retry(1, 0), Action::UnfavoriteAndPrune(1), Action::Keep(Retention::Five)] {
            let mut review = Review::default();
            review.ask(action);
            let old = review.serial;
            review.clear();
            assert_eq!(review.take(old, action, false), None, "cancelled action dispatched");
            review.ask(action);
            assert_eq!(review.take(old, action, false), None);
            let id = review.serial;
            assert_eq!(review.take(id, Action::Delete(2), false), None);
            assert_eq!(review.take(id, action, true), None);
            assert_eq!(review.take(id, action, false), Some(action));
            assert_eq!(review.take(id, action, false), None);
        }
    }

    #[test]
    fn search_combines_favorites_and_case_insensitive_text() {
        let entry = Entry { rewrite: None, id: 1, timestamp: 0, text: "Über time".into(), favorite: false, imported: true, seconds: 1 };
        assert!(matches(&entry, " ÜBER ", false));
        assert!(!matches(&entry, "über", true));
        assert!(!matches(&entry, "nothing", false));
    }

    #[test]
    fn export_only_creates_private_new_files_outside_the_archive() {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("private");
        std::fs::create_dir_all(misa_config::voice_history::folder(&root)).unwrap();
        let entry = Entry { rewrite: None, id: 2, timestamp: 0, text: "word".into(), favorite: false, imported: false, seconds: 1 };
        misa_db::sealed::write_data_file(&audio_path(&root, 2), b"sound").unwrap();
        let target = temp.path().join("sound.wav");
        write_export(&root, &entry, true, &target).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"sound");
        assert_eq!(target.metadata().unwrap().permissions().mode() & 0o077, 0);
        assert!(write_export(&root, &entry, false, &target).is_err());
        assert!(write_export(&root, &entry, false, &root.join("plain.txt")).is_err());
        let text = temp.path().join("copy.txt");
        write_export(&root, &entry, false, &text).unwrap();
        assert_eq!(std::fs::read_to_string(text).unwrap(), "word");
    }

    #[tokio::test]
    async fn import_reads_the_audio_track_of_a_local_video() {
        let Some(program) = misa_core::find_ffmpeg_path() else { return };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("audio and video.mov");
        let status = misa_core::ffmpeg_cmd(program)
            .args(["-v", "error", "-f", "lavfi", "-i", "color=black:s=32x32:r=1:d=1", "-f", "lavfi", "-i",
                "sine=duration=1:sample_rate=44100", "-c:v", "mpeg4", "-c:a", "pcm_s16le"])
            .arg(&path).status().unwrap();
        assert!(status.success(), "building synthetic media");
        let bytes = decode(&path).await.unwrap();
        assert_eq!(bytes.len(), 32000, "one second at 16 kHz mono, two bytes per sample");
        assert!(bytes.iter().any(|&b| b != 0), "audio went silent");
    }
}
