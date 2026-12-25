//! Which runner and model Ask and chat use, stored in `<data_dir>/models.toml`.
//!
//! These choices live in their own file, not in `config.toml`, because a
//! Misa build refuses any `config.toml` key it does not know and stops. An
//! older build never reads this file, so going back to it keeps working.
//!
//! An empty choice means "the same as daily notes", which is what Ask did
//! before this file existed.
//!
//! A model is always stored with the runner it was chosen for, and is used
//! only while that runner runs. A model name means nothing to another
//! runner, so `model_for` never hands it to one.

use std::path::Path;

use crate::user_config::{with_lock, write_private_atomically};
use crate::NotesRunner;

pub const MODELS_FILE_NAME: &str = "models.toml";
const MODELS_LOCK_FILE_NAME: &str = ".models.toml.lock";
/// Longer names are refused: no runner's model name comes close.
const MAX_MODEL_NAME: usize = 200;

/// The job a choice is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelJob {
    /// Daily notes. The runner itself is Settings' notes runner; this
    /// choice only names the model to use while `runner` is that runner.
    Notes,
    Ask,
    Chat,
    /// Actions on selected text and longer drafts.
    Writing,
}

impl ModelJob {
    /// Every job, in the order Settings lists them.
    pub const ALL: [ModelJob; 4] = [ModelJob::Notes, ModelJob::Ask, ModelJob::Chat, ModelJob::Writing];

    /// The table name in models.toml.
    pub fn name(self) -> &'static str {
        match self {
            ModelJob::Notes => "notes",
            ModelJob::Ask => "ask",
            ModelJob::Chat => "chat",
            ModelJob::Writing => "writing",
        }
    }
}

/// One job's choice. `None` means the same as daily notes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelChoice {
    pub runner: Option<NotesRunner>,
    pub model: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelsConfig {
    pub notes: ModelChoice,
    pub ask: ModelChoice,
    pub chat: ModelChoice,
    pub writing: ModelChoice,
}

impl ModelsConfig {
    pub fn choice(&self, job: ModelJob) -> &ModelChoice {
        match job {
            ModelJob::Notes => &self.notes,
            ModelJob::Ask => &self.ask,
            ModelJob::Chat => &self.chat,
            ModelJob::Writing => &self.writing,
        }
    }
}

/// What the daily note's `job.md` says about its runner and model. `runner`
/// is set only when the daily note itself asks: call summaries and memory
/// notes run on the Settings runner, and take only `model` from the file.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct JobFileModel<'a> {
    pub runner: Option<NotesRunner>,
    pub model: Option<&'a str>,
}

/// The runner and model `job` runs with. Every program that starts a runner
/// asks here, so two jobs can never disagree about the same choice.
///
/// Notes (the daily note, call summaries, memory notes): none while
/// `settings_runner` is none, so "off" in Settings stops every notes job;
/// otherwise job.md's runner, else `settings_runner`. Ask: its own runner, else `settings_runner`.
/// Chat and Writing: their own runner and model, else what Ask resolves to. The model is
/// the job's choice when it was made for that runner; otherwise Ollama gets
/// job.md's `model:` line and an agent CLI gets none (its own default).
pub fn runner_and_model(
    job: ModelJob,
    models: &ModelsConfig,
    settings_runner: NotesRunner,
    daily_note: JobFileModel,
) -> (NotesRunner, Option<String>) {
    if job == ModelJob::Notes && settings_runner == NotesRunner::None {
        return (NotesRunner::None, None);
    }
    let choice = models.choice(job);
    let runner = match job {
        ModelJob::Notes => daily_note.runner,
        ModelJob::Ask => choice.runner,
        ModelJob::Chat | ModelJob::Writing => {
            let (ask_runner, ask_model) = runner_and_model(ModelJob::Ask, models, settings_runner, daily_note);
            if choice.runner.is_none() && choice.model.is_none() {
                return (ask_runner, ask_model);
            }
            Some(choice.runner.unwrap_or(ask_runner))
        }
    }
    .unwrap_or(settings_runner);
    (runner, model_for(runner, choice, daily_note.model))
}

/// The model to pass to `runner`. Private: callers use `runner_and_model`,
/// which always supplies job.md's model.
fn model_for(runner: NotesRunner, choice: &ModelChoice, ollama_model: Option<&str>) -> Option<String> {
    match (&choice.model, choice.runner) {
        (Some(model), Some(chosen_for)) if chosen_for == runner => Some(model.clone()),
        _ if runner == NotesRunner::Ollama => ollama_model.map(str::to_string),
        _ => None,
    }
}

/// Reads models.toml. A missing file gives every job the notes defaults.
/// Keys this build does not know are ignored and kept on save, so a newer
/// build's choices survive a trip through this one.
pub fn load_models_config(data_dir: &Path) -> Result<ModelsConfig, String> {
    let path = data_dir.join(MODELS_FILE_NAME);
    match std::fs::read_to_string(&path) {
        Ok(text) => parse_models_config(&text).map_err(|e| format!("{}: {}", path.display(), e)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(ModelsConfig::default()),
        Err(e) => Err(format!("failed to read {}: {}", path.display(), e)),
    }
}

pub fn parse_models_config(text: &str) -> Result<ModelsConfig, String> {
    let table: toml::Table = text.parse().map_err(|e| format!("not valid TOML: {e}"))?;
    let mut config = ModelsConfig::default();
    for job in ModelJob::ALL {
        let Some(value) = table.get(job.name()) else { continue };
        let section = value.as_table().ok_or_else(|| format!("{} must be a table", job.name()))?;
        let choice = ModelChoice {
            runner: match section.get("runner") {
                None => None,
                Some(value) => Some(parse_runner(job, value.as_str())?),
            },
            model: match section.get("model") {
                None => None,
                Some(value) => Some(check_model_name(job, value.as_str())?),
            },
        };
        match job {
            ModelJob::Notes => config.notes = choice,
            ModelJob::Ask => config.ask = choice,
            ModelJob::Chat => config.chat = choice,
            ModelJob::Writing => config.writing = choice,
        }
    }
    Ok(config)
}

/// Saves one job's choice and returns the new file's contents. Other jobs,
/// unknown keys and comments are kept. The whole read, change and write runs
/// under a lock, and the file is replaced atomically with mode 0600.
pub fn save_model_choice(data_dir: &Path, job: ModelJob, choice: &ModelChoice) -> Result<ModelsConfig, String> {
    if let Some(model) = &choice.model {
        check_model_name(job, Some(model))?;
    }
    if choice.runner == Some(NotesRunner::None) {
        return Err(format!("{}.runner must be ollama, claude, codex or opencode", job.name()));
    }
    if choice.model.is_some() && choice.runner.is_none() {
        return Err(format!("{}.model needs the runner it is for", job.name()));
    }
    with_lock(data_dir, MODELS_LOCK_FILE_NAME, || {
        let path = data_dir.join(MODELS_FILE_NAME);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(format!("failed to read {}: {}", path.display(), e)),
        };
        let mut doc: toml_edit::DocumentMut =
            text.parse().map_err(|e| format!("{}: not valid TOML: {}", path.display(), e))?;
        let mut section = match doc.get(job.name()) {
            None => toml_edit::Table::new(),
            Some(toml_edit::Item::Table(table)) => table.clone(),
            Some(other) => return Err(format!("{} must be a table, not {}", job.name(), other.type_name())),
        };
        match choice.runner {
            Some(runner) => section["runner"] = toml_edit::value(runner.name()),
            None => {
                section.remove("runner");
            }
        }
        match &choice.model {
            Some(model) => section["model"] = toml_edit::value(model.trim()),
            None => {
                section.remove("model");
            }
        }
        doc[job.name()] = toml_edit::Item::Table(section);
        let new_text = doc.to_string();
        let config = parse_models_config(&new_text)?;
        write_private_atomically(data_dir, MODELS_FILE_NAME, &new_text)?;
        Ok(config)
    })
}

fn parse_runner(job: ModelJob, value: Option<&str>) -> Result<NotesRunner, String> {
    match value {
        Some("ollama") => Ok(NotesRunner::Ollama),
        Some("claude") => Ok(NotesRunner::Claude),
        Some("codex") => Ok(NotesRunner::Codex),
        Some("opencode") => Ok(NotesRunner::Opencode),
        _ => Err(format!("{}.runner must be ollama, claude, codex or opencode", job.name())),
    }
}

/// A model name goes on a runner's command line, so it must be one plain
/// word-like value: no spaces, no control characters, not starting with `-`.
fn check_model_name(job: ModelJob, value: Option<&str>) -> Result<String, String> {
    let message = || {
        format!(
            "{}.model must be a model name of 1 to {MAX_MODEL_NAME} characters, without spaces, not starting with -",
            job.name()
        )
    };
    let name = value.ok_or_else(message)?.trim();
    let fine = !name.is_empty()
        && name.chars().count() <= MAX_MODEL_NAME
        && !name.starts_with('-')
        && !name.chars().any(|c| c.is_whitespace() || c.is_control());
    if fine {
        Ok(name.to_string())
    } else {
        Err(message())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_file_means_every_job_follows_notes() {
        let folder = tempfile::tempdir().unwrap();
        assert_eq!(load_models_config(folder.path()).unwrap(), ModelsConfig::default());
    }

    #[test]
    fn a_saved_choice_is_read_back_and_keeps_the_other_job_and_unknown_keys() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(
            folder.path().join(MODELS_FILE_NAME),
            "# mine\n[chat]\nrunner = \"claude\"\n[speech]\nengine = \"later\"\n",
        )
        .unwrap();
        let choice = ModelChoice { runner: Some(NotesRunner::Ollama), model: Some("gemma4:12b".into()) };
        let saved = save_model_choice(folder.path(), ModelJob::Ask, &choice).unwrap();
        assert_eq!(saved.ask, choice);
        assert_eq!(saved.chat.runner, Some(NotesRunner::Claude));
        let text = std::fs::read_to_string(folder.path().join(MODELS_FILE_NAME)).unwrap();
        assert!(text.contains("# mine") && text.contains("engine = \"later\""), "{text}");
        assert_eq!(load_models_config(folder.path()).unwrap(), saved);
    }

    #[test]
    fn clearing_a_choice_removes_it_so_the_job_follows_notes_again() {
        let folder = tempfile::tempdir().unwrap();
        let choice = ModelChoice { runner: Some(NotesRunner::Codex), model: Some("gpt-5".into()) };
        save_model_choice(folder.path(), ModelJob::Chat, &choice).unwrap();
        let saved = save_model_choice(folder.path(), ModelJob::Chat, &ModelChoice::default()).unwrap();
        assert_eq!(saved.chat, ModelChoice::default());
    }

    #[test]
    fn a_model_name_that_could_change_the_command_line_is_refused() {
        let folder = tempfile::tempdir().unwrap();
        for bad in ["", "  ", "two words", "--tools", "a\nb", &"x".repeat(MAX_MODEL_NAME + 1)] {
            let choice = ModelChoice { runner: Some(NotesRunner::Claude), model: Some(bad.to_string()) };
            assert!(save_model_choice(folder.path(), ModelJob::Ask, &choice).is_err(), "{bad:?}");
        }
        assert!(parse_models_config("[ask]\nmodel = \"-x\"\n").is_err());
        assert!(!folder.path().join(MODELS_FILE_NAME).exists());
    }

    #[test]
    fn every_notes_job_on_ollama_gets_the_daily_note_s_model() {
        let file = JobFileModel { runner: None, model: Some("gemma4:12b") };
        let models = ModelsConfig::default();
        assert_eq!(
            runner_and_model(ModelJob::Notes, &models, NotesRunner::Ollama, file),
            (NotesRunner::Ollama, Some("gemma4:12b".to_string()))
        );
        // Ask and chat fall back to the same runner and so to the same model.
        assert_eq!(
            runner_and_model(ModelJob::Chat, &models, NotesRunner::Ollama, file),
            (NotesRunner::Ollama, Some("gemma4:12b".to_string()))
        );
        // job.md's runner wins over Settings; a model chosen for it wins over job.md's.
        let file = JobFileModel { runner: Some(NotesRunner::Ollama), model: Some("gemma4:12b") };
        let mut models = ModelsConfig::default();
        models.notes = ModelChoice { runner: Some(NotesRunner::Ollama), model: Some("llama3.2".into()) };
        assert_eq!(
            runner_and_model(ModelJob::Notes, &models, NotesRunner::Claude, file),
            (NotesRunner::Ollama, Some("llama3.2".to_string()))
        );
    }

    #[test]
    fn writing_follows_ask_until_it_has_its_own_choice() {
        let mut models = ModelsConfig::default();
        models.ask = ModelChoice { runner: Some(NotesRunner::Claude), model: Some("sonnet".into()) };
        let file = JobFileModel::default();
        assert_eq!(
            runner_and_model(ModelJob::Writing, &models, NotesRunner::Ollama, file),
            (NotesRunner::Claude, Some("sonnet".to_string()))
        );
        models.writing = ModelChoice { runner: Some(NotesRunner::Ollama), model: Some("gemma4:12b".into()) };
        assert_eq!(
            runner_and_model(ModelJob::Writing, &models, NotesRunner::Claude, file),
            (NotesRunner::Ollama, Some("gemma4:12b".to_string()))
        );
        let saved = parse_models_config("[writing]\nrunner = \"codex\"\n").unwrap();
        assert_eq!(saved.writing.runner, Some(NotesRunner::Codex));
        assert_eq!(ModelJob::ALL.map(ModelJob::name), ["notes", "ask", "chat", "writing"]);
    }

    #[test]
    fn notes_switched_off_in_settings_stay_off_whatever_job_md_says() {
        let file = JobFileModel { runner: Some(NotesRunner::Claude), model: Some("gemma4:12b") };
        let mut models = ModelsConfig::default();
        models.notes = ModelChoice { runner: Some(NotesRunner::Ollama), model: Some("llama3.2".into()) };
        assert_eq!(runner_and_model(ModelJob::Notes, &models, NotesRunner::None, file), (NotesRunner::None, None));
    }

    #[test]
    fn a_model_is_passed_only_to_the_runner_it_was_chosen_for() {
        let none = ModelChoice::default();
        // No choice: Ollama gets the daily note model, agent CLIs get none, as before.
        assert_eq!(model_for(NotesRunner::Ollama, &none, Some("gemma4:12b")), Some("gemma4:12b".into()));
        assert_eq!(model_for(NotesRunner::Claude, &none, Some("gemma4:12b")), None);
        let sonnet = ModelChoice { runner: Some(NotesRunner::Claude), model: Some("sonnet".into()) };
        assert_eq!(model_for(NotesRunner::Claude, &sonnet, Some("gemma4:12b")), Some("sonnet".into()));
        // The runner changed since the model was chosen: the model is not sent.
        assert_eq!(model_for(NotesRunner::Codex, &sonnet, Some("gemma4:12b")), None);
        assert_eq!(model_for(NotesRunner::Ollama, &sonnet, Some("gemma4:12b")), Some("gemma4:12b".into()));
    }

    #[test]
    fn a_model_without_its_runner_is_refused() {
        let folder = tempfile::tempdir().unwrap();
        let loose = ModelChoice { runner: None, model: Some("sonnet".into()) };
        assert!(save_model_choice(folder.path(), ModelJob::Notes, &loose).is_err());
        assert!(!folder.path().join(MODELS_FILE_NAME).exists());
    }

    #[test]
    fn an_unknown_runner_or_none_is_refused() {
        assert!(parse_models_config("[ask]\nrunner = \"gpt\"\n").is_err());
        assert!(parse_models_config("[ask]\nrunner = \"none\"\n").is_err());
        let folder = tempfile::tempdir().unwrap();
        let off = ModelChoice { runner: Some(NotesRunner::None), model: None };
        assert!(save_model_choice(folder.path(), ModelJob::Chat, &off).is_err());
    }

    #[test]
    fn the_file_is_owner_only_and_two_saves_at_once_both_land() {
        use std::os::unix::fs::PermissionsExt;
        let folder = tempfile::tempdir().unwrap();
        let dir = folder.path().to_path_buf();
        let threads: Vec<_> = (0..8)
            .map(|i| {
                let dir = dir.clone();
                std::thread::spawn(move || {
                    let job = if i % 2 == 0 { ModelJob::Ask } else { ModelJob::Chat };
                    let choice = ModelChoice { runner: Some(NotesRunner::Claude), model: Some(format!("m{i}")) };
                    save_model_choice(&dir, job, &choice).unwrap();
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
        let saved = load_models_config(&dir).unwrap();
        assert!(saved.ask.model.is_some() && saved.chat.model.is_some());
        let mode = std::fs::metadata(dir.join(MODELS_FILE_NAME)).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert!(!dir.join(".models.toml.tmp").exists());
    }
}
