//! The recorder is the single writer. Audio and the index share Misa's data key.
use crate::server::{json_error, AppState};
use anyhow::{ensure, Context, Result};
use axum::{body::Bytes, extract::State, http::StatusCode, response::{IntoResponse, Response}, Json};
use misa_config::voice_history::{audio_path, folder, Action, Entry, History, Rewrite, MAX_SAMPLES};
use misa_db::sealed;
use std::{fs, io::ErrorKind, path::Path, sync::{Arc, Mutex}};

static WRITER: Mutex<()> = Mutex::new(());
// The recorder alone writes history. Keep only its consent stamp in memory
// so key-down never waits for an audio write after the first lookup.
static CONSENT: Mutex<Option<(std::path::PathBuf, Option<u64>)>> = Mutex::new(None);
static TRANSCRIBING: Mutex<()> = Mutex::new(());
// Only the window that reserved this job can submit or cancel it.
struct Reservation {
    dir: std::path::PathBuf,
    job: u64,
    generation: u64,
}
static RESERVED: Mutex<Option<Reservation>> = Mutex::new(None);

fn reservation() -> Result<std::sync::MutexGuard<'static, Option<Reservation>>> {
    RESERVED.lock().map_err(|_| anyhow::anyhow!("Dictation job stopped."))
}

fn reserve(dir: &Path) -> Result<u64> {
    let _guard = WRITER.lock().map_err(|_| anyhow::anyhow!("Dictation storage stopped."))?;
    let _job = TRANSCRIBING.try_lock().map_err(|_| anyhow::anyhow!("Another file is being transcribed."))?;
    let history = load(dir)?;
    ensure!(history.enabled, "Enable dictation history first.");
    let id = rand::random();
    *reservation()? = Some(Reservation { dir: dir.to_owned(), job: id, generation: history.generation });
    Ok(id)
}

fn regular(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            ensure!(meta.is_file(), "Expected a regular dictation file.");
            Ok(true)
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

fn load(dir: &Path) -> Result<History> {
    for path in [dir.join("data"), folder(dir)] {
        match fs::symlink_metadata(path) {
            Ok(meta) => ensure!(meta.is_dir(), "Expected a local dictation folder."),
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(History::default()),
            Err(error) => return Err(error.into()),
        }
    }
    let path = folder(dir).join("history.json");
    if !regular(&path)? {
        ensure!(fs::read_dir(folder(dir))?.next().is_none(), "Missing history index. Restore it before changing dictations.");
        return Ok(History::default());
    }
    Ok(serde_json::from_slice(&sealed::read_data_file(&path)?).context("Could not read dictation history")?)
}

// Commit the index first, then remove unreferenced WAVs. A crash between
// writes leaves an orphan that the next visit can safely finish removing.
fn save(dir: &Path, history: &mut History) -> Result<()> {
    history.prune(misa_time::Utc::now().timestamp());
    let root = folder(dir);
    fs::create_dir_all(&root)?;
    sealed::write_data_file(&root.join("history.json"), &serde_json::to_vec(history)?)?;
    cache_consent(dir, history)?;
    cleanup(dir, history)
}

fn cache_consent(dir: &Path, history: &History) -> Result<()> {
    let mut cache = CONSENT.lock().map_err(|_| anyhow::anyhow!("Dictation consent stopped."))?;
    *cache = Some((dir.to_path_buf(), history.enabled.then_some(history.generation)));
    Ok(())
}

fn cleanup(dir: &Path, history: &History) -> Result<()> {
    let kept: std::collections::HashSet<_> = history.entries.iter().map(|e| e.id).collect();
    for file in fs::read_dir(folder(dir))? {
        let file = file?;
        let name = file.file_name();
        let Some(id) = name.to_str().and_then(|s| s.strip_suffix(".wav")).and_then(|s| s.parse::<u64>().ok()) else { continue };
        if !kept.contains(&id) && file.path() == audio_path(dir, id) && file.file_type()?.is_file() {
            sealed::remove_data_file(&file.path()).context("History saved but could not remove old audio")?;
        }
    }
    Ok(())
}

fn wav_header(len: usize) -> Vec<u8> {
    let len = len as u32;
    let mut bytes = Vec::with_capacity(44);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + len).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    bytes.extend_from_slice(&16000u32.to_le_bytes());
    bytes.extend_from_slice(&32000u32.to_le_bytes());
    bytes.extend_from_slice(b"\x02\0\x10\0data");
    bytes.extend_from_slice(&len.to_le_bytes());
    bytes
}

fn wav(pcm: &[u8]) -> Vec<u8> {
    let mut bytes = wav_header(pcm.len());
    bytes.extend_from_slice(pcm);
    bytes
}

fn add(dir: &Path, history: &mut History, text: String, pcm: &[u8], imported: bool, rewrite: Option<Rewrite>) -> Result<()> {
    ensure!(history.enabled, "Enable dictation history to import audio.");
    ensure!(!text.trim().is_empty(), "No speech found. Try another recording.");
    ensure!(!pcm.is_empty() && pcm.len() % 2 == 0 && pcm.len() <= MAX_SAMPLES * 2, "Choose up to 30 minutes of audio.");
    let id = rand::random();
    let path = audio_path(dir, id);
    ensure!(!regular(&path)? && !history.entries.iter().any(|e| e.id == id), "Duplicate recording identifier.");
    sealed::write_data_file(&path, &wav(pcm))?;
    history.entries.insert(0, Entry {
        id, text, imported, rewrite, favorite: false,
        timestamp: misa_time::Utc::now().timestamp(),
        seconds: pcm.len().div_ceil(32000),
    });
    save(dir, history)
}

pub fn recording_consent(data_dir: &Path) -> Result<Option<u64>> {
    if let Some((dir, stamp)) = CONSENT.lock().map_err(|_| anyhow::anyhow!("Dictation consent stopped."))?.as_ref() {
        if dir == data_dir { return Ok(*stamp); }
    }
    let _guard = WRITER.lock().map_err(|_| anyhow::anyhow!("Dictation storage stopped."))?;
    let history = load(data_dir)?;
    cache_consent(data_dir, &history)?;
    Ok(history.enabled.then_some(history.generation))
}

#[cfg(test)]
fn remember(data_dir: &Path, text: &str, samples: &[f32], generation: u64) -> Result<()> {
    remember_result(data_dir, text, samples, generation, None)
}

pub fn remember_result(data_dir: &Path, text: &str, samples: &[f32], generation: u64, rewrite: Option<Rewrite>) -> Result<()> {
    let _guard = WRITER.lock().map_err(|_| anyhow::anyhow!("Dictation storage stopped."))?;
    let mut history = load(data_dir)?;
    if history.enabled && history.generation == generation {
        let pcm: Vec<_> = samples.iter().flat_map(|s| ((s.clamp(-1., 1.) * 32767.) as i16).to_le_bytes()).collect();
        add(data_dir, &mut history, text.to_string(), &pcm, false, rewrite)?;
    }
    Ok(())
}

fn transcription(dir: &Path, job: u64, retry: Option<u64>, pcm: &[u8],
    transcribe: impl FnOnce(Vec<f32>, &dyn Fn() -> bool) -> Result<String>,
) -> Result<History> {
    let _job = TRANSCRIBING.try_lock().map_err(|_| anyhow::anyhow!("Another file is being transcribed."))?;
    let active = |generation: Option<u64>| -> Result<bool> {
        Ok(reservation()?.as_ref().is_some_and(|r| r.dir == dir && r.job == job
            && generation.is_none_or(|g| g == r.generation)))
    };
    let wav_bytes;
    let audio = {
        let _guard = WRITER.lock().map_err(|_| anyhow::anyhow!("Dictation storage stopped."))?;
        let history = load(dir)?;
        ensure!(history.enabled && active(Some(history.generation))?, "Transcription canceled.");
        if let Some(id) = retry {
            let path = audio_path(dir, id);
            ensure!(history.entries.iter().any(|e| e.id == id) && regular(&path)?, "Recording no longer available.");
            wav_bytes = sealed::read_data_file(&path)?;
            let samples = wav_bytes.get(44..).context("Incomplete recording.")?;
            ensure!(wav_bytes[..44] == wav_header(samples.len()), "Invalid recording format.");
            samples
        } else {
            pcm
        }
    };
    ensure!(!audio.is_empty() && audio.len() % 2 == 0 && audio.len() <= MAX_SAMPLES * 2, "Choose up to 30 minutes of audio.");
    let samples = audio.chunks_exact(2).map(|pair| i16::from_le_bytes([pair[0], pair[1]]) as f32 / 32768.).collect();
    let result = transcribe(samples, &|| matches!(active(None), Ok(true)));
    let _guard = WRITER.lock().map_err(|_| anyhow::anyhow!("Dictation storage stopped."))?;
    let mut history = load(dir)?;
    ensure!(history.enabled && active(Some(history.generation))?, "Transcription canceled.");
    *reservation()? = None;
    let text = result?;
    ensure!(!text.trim().is_empty(), "No speech found. Try another recording.");
    if let Some(id) = retry {
        let entry = history.entries.iter_mut().find(|e| e.id == id).context("Recording no longer available.")?;
        entry.text = text;
        entry.rewrite = None;
        save(dir, &mut history)?;
    } else {
        add(dir, &mut history, text, pcm, true, None)?;
    }
    Ok(history)
}

fn act(dir: &Path, action: Action) -> Result<History> {
    if let Action::Retry(id, job) = action {
        return transcription(dir, job, Some(id), &[], crate::voice::transcribe_file);
    }
    let _guard = WRITER.lock().map_err(|_| anyhow::anyhow!("Dictation storage stopped."))?;
    let mut history = load(dir)?;
    match action {
        Action::List => {
            let previous = history.entries.len();
            history.prune(misa_time::Utc::now().timestamp());
            if previous == history.entries.len() {
                if folder(dir).try_exists()? {
                    cleanup(dir, &history)?;
                }
                return Ok(history);
            }
        }
        Action::Enable(value) => {
            if history.enabled != value {
                history.generation = history.generation.checked_add(1).context("History generation exhausted.")?;
                history.enabled = value;
                reservation()?.take_if(|r| r.dir == dir);
            }
        }
        Action::Keep(keep) => history.keep = keep,
        Action::Favorite(id, favorite) => {
            let entry = history.entries.iter_mut().find(|e| e.id == id).context("Recording no longer available.")?;
            ensure!(favorite || entry.imported, "Confirm removing this favorite. It may expire immediately.");
            entry.favorite = favorite;
        }
        Action::UnfavoriteAndPrune(id) => {
            history.entries.iter_mut().find(|e| e.id == id).context("Recording no longer available.")?.favorite = false;
        }
        Action::Delete(id) => history.entries.retain(|e| e.id != id),
        Action::Cancel(job) => {
            reservation()?.take_if(|r| r.dir == dir && r.job == job);
            return Ok(history);
        }
        Action::Retry(_, _) => unreachable!(),
    }
    save(dir, &mut history)?;
    Ok(history)
}

async fn run<T: serde::Serialize + Send + 'static>(state: Arc<AppState>, job: impl FnOnce(&Path) -> Result<T> + Send + 'static) -> Response {
    let Some(control) = &state.recorder_control else {
        return json_error(StatusCode::SERVICE_UNAVAILABLE, "Start the Misa recorder first.");
    };
    let dir = control.data_dir.clone();
    match tokio::task::spawn_blocking(move || job(&dir)).await {
        Ok(Ok(history)) => Json(history).into_response(),
        Ok(Err(error)) => json_error(StatusCode::BAD_REQUEST, &format!("{error:#}")),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "Dictation history stopped. Restart Misa."),
    }
}

pub(crate) async fn history(State(state): State<Arc<AppState>>, Json(action): Json<Action>) -> Response {
    run(state, move |dir| act(dir, action)).await
}

pub(crate) async fn begin(State(state): State<Arc<AppState>>) -> Response {
    run(state, reserve).await
}

pub(crate) async fn import(State(state): State<Arc<AppState>>, axum::extract::Path(job): axum::extract::Path<u64>, pcm: Bytes) -> Response {
    run(state, move |dir| transcription(dir, job, None, &pcm, crate::voice::transcribe_file)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_are_retained_only_in_the_consented_history() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let edit = Rewrite { original: "raw words".into(), prompt: "correct spelling".into() };
        remember_result(dir, "Edited.", &[0.2], 0, Some(edit.clone())).unwrap();
        assert!(!folder(dir).exists());
        let generation = act(dir, Action::Enable(true)).unwrap().generation;
        remember_result(dir, "Edited.", &[0.2], generation, Some(edit.clone())).unwrap();
        let history = load(dir).unwrap();
        assert_eq!(history.entries[0].text, "Edited.");
        assert_eq!(history.entries[0].rewrite, Some(edit));
    }

    #[test]
    fn no_history_by_default() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(recording_consent(dir.path()).unwrap(), None);
        remember(dir.path(), "private", &[0.5], 1).unwrap();
        assert!(!act(dir.path(), Action::List).unwrap().enabled);
        assert!(!folder(dir.path()).exists(), "disabled history wrote files");
    }

    #[test]
    fn reopen_and_delete_both_files_without_touching_neighbors() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        act(dir, Action::Enable(true)).unwrap();
        remember(dir, "hello", &[0., 1., -1.], 1).unwrap();
        let saved = act(dir, Action::List).unwrap();
        let id = saved.entries[0].id;
        assert_eq!(saved.entries[0].text, "hello");
        let path = audio_path(dir, id);
        let audio = sealed::read_data_file(&path).unwrap();
        assert_eq!(&audio[..4], b"RIFF");
        assert_eq!(&audio[44..], &[0, 0, 255, 127, 1, 128]);
        act(dir, Action::Favorite(id, true)).unwrap();
        act(dir, Action::Enable(false)).unwrap();
        remember(dir, "private", &[0.2], 1).unwrap();
        let after = act(dir, Action::List).unwrap();
        assert_eq!(after.entries.len(), 1);
        assert!(after.entries[0].favorite);
        let other = folder(dir).join("unrelated.wav");
        fs::write(&other, b"keep").unwrap();
        act(dir, Action::Delete(id)).unwrap();
        assert!(!path.exists());
        assert!(act(dir, Action::List).unwrap().entries.is_empty());
        assert_eq!(fs::read(other).unwrap(), b"keep");
    }

    #[test]
    fn pruning_removes_the_matching_audio() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        act(dir, Action::Enable(true)).unwrap();
        remember(dir, "oldest", &[0.1], 1).unwrap();
        let id = load(dir).unwrap().entries[0].id;
        remember(dir, "one", &[0.1], 1).unwrap();
        remember(dir, "two", &[0.1], 1).unwrap();
        remember(dir, "three", &[0.1], 1).unwrap();
        remember(dir, "four", &[0.1], 1).unwrap();
        remember(dir, "five", &[0.1], 1).unwrap();
        assert!(!audio_path(dir, id).exists());
        assert_eq!(load(dir).unwrap().entries.len(), 5);
    }

    #[test]
    fn a_symlink_cannot_redirect_history_writes() {
        let temp = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(other.path(), temp.path().join("data")).unwrap();
        assert!(act(temp.path(), Action::Enable(true)).is_err());
        assert!(!other.path().join("dictation").exists());
    }

    #[test]
    fn an_unreadable_index_never_discards_audio() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        fs::create_dir_all(folder(dir)).unwrap();
        let path = audio_path(dir, 1);
        fs::write(&path, b"keep").unwrap();
        assert!(act(dir, Action::List).is_err());
        fs::write(folder(dir).join("history.json"), b"invalid").unwrap();
        assert!(remember(dir, "private", &[1.], 1).is_err());
        assert_eq!(fs::read(path).unwrap(), b"keep");
    }

    #[test]
    fn a_later_opt_in_does_not_authorize_a_delayed_save() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        act(dir, Action::Enable(true)).unwrap();
        let earlier = recording_consent(dir).unwrap().unwrap();
        act(dir, Action::Enable(false)).unwrap();
        act(dir, Action::Enable(true)).unwrap();
        remember(dir, "past", &[0.1], earlier).unwrap();
        assert!(load(dir).unwrap().entries.is_empty());
        remember(dir, "current", &[0.2], recording_consent(dir).unwrap().unwrap()).unwrap();
        assert_eq!(load(dir).unwrap().entries[0].text, "current");
    }

    #[test]
    fn cancellation_covers_upload_and_inference_but_cannot_cancel_a_later_job() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        act(dir, Action::Enable(true)).unwrap();
        let upload = reserve(dir).unwrap();
        act(dir, Action::Cancel(upload)).unwrap();
        assert!(transcription(dir, upload, None, &[1, 0], |_, _| panic!("canceled before upload")).is_err());
        let active = reserve(dir).unwrap();
        let result = transcription(dir, active, None, &[1, 0], |_, running| {
            assert!(running());
            act(dir, Action::Cancel(active))?;
            assert!(!running());
            Ok("discard".into())
        });
        assert!(result.is_err());
        assert!(load(dir).unwrap().entries.is_empty());
        let next = reserve(dir).unwrap();
        let unrelated = tempfile::tempdir().unwrap();
        act(unrelated.path(), Action::Enable(true)).unwrap();
        act(unrelated.path(), Action::Enable(false)).unwrap();
        act(dir, Action::Cancel(active)).unwrap();
        let imported = transcription(dir, next, None, &[1, 0], |_, _| Ok("keep".into())).unwrap();
        assert_eq!(imported.entries[0].text, "keep");
        assert!(imported.entries[0].imported);
        let mut edited = load(dir).unwrap();
        edited.entries[0].rewrite = Some(Rewrite { original: "raw".into(), prompt: "edit".into() });
        save(dir, &mut edited).unwrap();
        let retry = reserve(dir).unwrap();
        let id = imported.entries[0].id;
        let revised = transcription(dir, retry, Some(id), &[], |_, _| Ok("revised".into())).unwrap();
        assert_eq!(revised.entries[0].text, "revised");
        assert_eq!(revised.entries.len(), 1);
        assert!(revised.entries[0].rewrite.is_none());
        let disabled = reserve(dir).unwrap();
        assert!(transcription(dir, disabled, Some(id), &[], |_, running| {
            act(dir, Action::Enable(false))?;
            assert!(!running());
            act(dir, Action::Enable(true))?;
            Ok("old".into())
        }).is_err());
        assert_eq!(load(dir).unwrap().entries[0].text, "revised");
    }

    #[test]
    fn removing_an_expired_favorite_requires_explicit_cleanup() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        act(dir, Action::Enable(true)).unwrap();
        remember(dir, "saved", &[0.1], 1).unwrap();
        let mut history = load(dir).unwrap();
        history.keep = misa_config::voice_history::Retention::ThreeDays;
        history.entries[0].timestamp = 0;
        history.entries[0].favorite = true;
        let id = history.entries[0].id;
        save(dir, &mut history).unwrap();
        assert!(act(dir, Action::Favorite(id, false)).is_err());
        assert!(audio_path(dir, id).exists());
        assert!(act(dir, Action::UnfavoriteAndPrune(id)).unwrap().entries.is_empty());
        assert!(!audio_path(dir, id).exists());
    }
}
