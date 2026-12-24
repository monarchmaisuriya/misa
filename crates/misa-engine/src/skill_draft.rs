//! A draft agent skill written from what was recorded in a time range: the
//! owner picks the last 30 minutes, an hour or two, and the chat runner
//! turns those records into a `SKILL.md`. The draft is only saved under
//! `skill-drafts/`; nothing is installed into any agent.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use misa_config::{load_models_config, model_for, ModelJob};
use misa_jobs::queue::{Enqueued, NewJob};
use misa_jobs::worker::{JobContext, JobError, KindSpec};
use misa_plugin::{Manifest, Plugin, PluginContext};
use misa_time::{DateTime, Duration, Local, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::local_api_client::LocalApiClient;
use crate::plugins::EngineShared;
use crate::server::{json_error, AppState};

pub const SKILL_DRAFT_KIND: &str = "skill-draft";
pub const DRAFTS_DIR: &str = "skill-drafts";
/// The longest time range one draft reads.
pub const MAX_RANGE_MINUTES: i64 = 8 * 60;
/// The longest record text sent to the runner, in characters.
const MAX_RECORDS_CHARS: usize = misa_jobs::scheduler::MAX_RECORD_CHARS;

const INSTRUCTIONS: &str = "Below is what was on screen and said while the owner did a task. Write an agent \
skill that repeats the task, as one SKILL.md file. Start with YAML front matter holding `name` and a one-line \
`description` of when to use the skill, then numbered steps. Use only what the records show, and say which \
details the records leave out.";

/// A draft's name: lowercase letters, digits and single hyphens, 1 to 64
/// characters, not starting or ending with a hyphen. It is also the
/// draft's folder name, so it can never leave `skill-drafts/`.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.starts_with('-')
        && !name.ends_with('-')
        && !name.contains("--")
        && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// `skill-drafts/<name>/SKILL.md`.
pub fn draft_path(data_dir: &Path, name: &str) -> PathBuf {
    data_dir.join(DRAFTS_DIR).join(name).join("SKILL.md")
}

/// Why a range can't be drafted, or `None` when it can.
pub fn range_problem(from_ms: i64, to_ms: i64) -> Option<String> {
    if to_ms <= from_ms {
        return Some("the range must end after it starts".to_string());
    }
    if to_ms - from_ms > MAX_RANGE_MINUTES * 60_000 {
        return Some(format!("a draft reads at most {} hours", MAX_RANGE_MINUTES / 60));
    }
    None
}

/// The runner's prompt, or `None` when nothing was recorded. Starts with
/// `Task:`, so an agent CLI never reads it as a flag.
pub fn build_skill_prompt(name: &str, records: &str) -> Option<String> {
    let records = records.trim();
    if records.is_empty() {
        return None;
    }
    let mut text: String = records.chars().take(MAX_RECORDS_CHARS).collect();
    if records.chars().count() > MAX_RECORDS_CHARS {
        text.push_str(&format!("\n[records cut at {MAX_RECORDS_CHARS} characters]"));
    }
    Some(format!("Task: {name}\n\n{INSTRUCTIONS}\n\n<records>\n{text}\n</records>\n"))
}

#[derive(Debug, Serialize, PartialEq)]
pub struct Draft {
    pub name: String,
    pub text: String,
}

/// Every saved draft, by name. A draft that can't be read is left out
/// and logged.
pub fn list_drafts(data_dir: &Path) -> Vec<Draft> {
    let Ok(entries) = std::fs::read_dir(data_dir.join(DRAFTS_DIR)) else {
        return Vec::new();
    };
    let mut drafts: Vec<Draft> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok().filter(|n| valid_name(n))?;
            let path = draft_path(data_dir, &name);
            match misa_db::sealed::read_data_text(&path) {
                Ok(text) => Some(Draft { name, text }),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => {
                    tracing::warn!("skill draft: could not read {}: {e}", path.display());
                    None
                }
            }
        })
        .collect();
    drafts.sort_by(|a, b| a.name.cmp(&b.name));
    drafts
}

fn skill_draft_routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/control/skill-draft", post(start_draft))
        .route("/control/skill-drafts", get(read_drafts))
}

#[derive(Deserialize)]
struct DraftRequest {
    name: String,
    from_ms: i64,
    to_ms: i64,
    /// The runner the window showed and the owner confirmed.
    runner: String,
}

/// `POST /control/skill-draft`: queues one draft job.
async fn start_draft(State(state): State<Arc<AppState>>, Json(request): Json<DraftRequest>) -> Response {
    let (Some(control), Some(queue)) = (&state.recorder_control, state.job_queue.clone()) else {
        return json_error(StatusCode::SERVICE_UNAVAILABLE, "this server has no recorder or job queue");
    };
    let data_dir = control.data_dir.clone();
    if !valid_name(&request.name) {
        return json_error(
            StatusCode::BAD_REQUEST,
            "a name uses lowercase letters, digits and single hyphens, up to 64 characters",
        );
    }
    if let Some(problem) = range_problem(request.from_ms, request.to_ms) {
        return json_error(StatusCode::BAD_REQUEST, &problem);
    }
    if draft_path(&data_dir, &request.name).exists() {
        return json_error(StatusCode::CONFLICT, "a draft with that name exists; pick another name");
    }
    if let Err(response) = crate::chat::checked_runner(&data_dir, &request.runner) {
        return response;
    }
    let job = NewJob {
        kind: SKILL_DRAFT_KIND.to_string(),
        payload: json!({
            "name": request.name,
            "from_ms": request.from_ms,
            "to_ms": request.to_ms,
            "runner": request.runner,
        }),
        max_attempts: 3,
        dedupe_key: Some(format!("{SKILL_DRAFT_KIND}:{}", request.name)),
        run_after_ms: 0,
    };
    match queue.enqueue(&job, Local::now().timestamp_millis()).await {
        Ok(Enqueued::Added(id)) => (StatusCode::ACCEPTED, Json(json!({ "job_id": id }))).into_response(),
        Ok(Enqueued::AlreadyQueued(_)) => {
            json_error(StatusCode::CONFLICT, "a draft with that name is being written; pick another name")
        }
        Err(e) => json_error(StatusCode::INTERNAL_SERVER_ERROR, &format!("could not queue the draft: {e:#}")),
    }
}

/// `GET /control/skill-drafts`: every saved draft.
async fn read_drafts(State(state): State<Arc<AppState>>) -> Response {
    let Some(control) = &state.recorder_control else {
        return json_error(StatusCode::SERVICE_UNAVAILABLE, "this server has no recorder to control");
    };
    let dir = control.data_dir.clone();
    match tokio::task::spawn_blocking(move || list_drafts(&dir)).await {
        Ok(drafts) => Json(json!({ "drafts": drafts })).into_response(),
        Err(e) => json_error(StatusCode::INTERNAL_SERVER_ERROR, &format!("reading the drafts stopped: {e}")),
    }
}

/// Serves the draft routes and writes each queued draft.
pub struct SkillDraftPlugin {
    pub state: Arc<AppState>,
}

impl Plugin<EngineShared> for SkillDraftPlugin {
    fn manifest(&self) -> Manifest {
        Manifest::built_in("skill-draft", "Skill drafts")
    }

    fn register(&self, cx: &mut PluginContext) -> anyhow::Result<()> {
        cx.route(skill_draft_routes().with_state(self.state.clone()));
        if let Some(control) = &self.state.recorder_control {
            let (data_dir, port, state) = (control.data_dir.clone(), self.state.api_port, self.state.clone());
            cx.job_handler(KindSpec::new(SKILL_DRAFT_KIND), move |_ctx: JobContext, payload: Value| {
                let (data_dir, state) = (data_dir.clone(), state.clone());
                async move { write_draft(&state, &data_dir, port, payload).await }
            });
        }
        Ok(())
    }
}

fn at(ms: i64) -> Result<DateTime<Utc>, JobError> {
    Utc.timestamp_millis_opt(ms).single().ok_or_else(|| JobError::permanent(format!("{ms} is not a time")))
}

async fn write_draft(state: &AppState, data_dir: &Path, port: u16, payload: Value) -> Result<Option<Value>, JobError> {
    let field = |key: &str| payload.get(key).cloned().unwrap_or(Value::Null);
    let name = field("name").as_str().map(str::to_string).filter(|n| valid_name(n));
    let (Some(name), Some(from_ms), Some(to_ms), Some(shown)) =
        (name, field("from_ms").as_i64(), field("to_ms").as_i64(), field("runner").as_str().map(str::to_string))
    else {
        return Err(JobError::permanent("a skill draft needs a valid name, from_ms, to_ms and runner"));
    };
    if let Some(problem) = range_problem(from_ms, to_ms) {
        return Err(JobError::permanent(problem));
    }
    // The owner agreed to send the records to this runner; a runner changed
    // since then must not get them.
    let (runner, _, blocked) = crate::routes::control::job_readiness(data_dir, ModelJob::Chat);
    if let Some(reason) = blocked {
        return Err(JobError::permanent(reason));
    }
    if runner.name() != shown {
        return Err(JobError::permanent(format!("Chat's runner changed to {}; ask for the draft again", runner.name())));
    }
    let note = draft_path(data_dir, &name);
    if note.exists() {
        return Ok(Some(json!({ "written": false, "reason": "a draft with that name exists" })));
    }
    let api = LocalApiClient::over_http(data_dir.to_path_buf(), port)
        .map_err(|e| JobError::retry(format!("reaching the local API: {e:#}")))?
        .named(crate::agent_reads::MISA_SKILL_DRAFT);
    let records = crate::daily_records::DailyRecords(api)
        .text_between(at(from_ms)?, at(to_ms)?)
        .await
        .map_err(|e| JobError::retry(format!("reading the records: {e:#}")))?;
    let Some(prompt) = build_skill_prompt(&name, &records) else {
        return Err(JobError::permanent("nothing was recorded in that range"));
    };
    let models = load_models_config(data_dir).map_err(JobError::retry)?;
    let model = model_for(runner, models.choice(ModelJob::Chat), None);
    let work_dir = data_dir.join("jobs").join(SKILL_DRAFT_KIND).join("work");
    std::fs::create_dir_all(&work_dir).map_err(|e| JobError::retry(format!("creating {}: {e}", work_dir.display())))?;
    let reply = misa_jobs::runner::run_runner(
        runner,
        model.as_deref(),
        &prompt,
        &misa_jobs::RunnerPrograms::default(),
        &work_dir,
        misa_jobs::RUNNER_TIMEOUT,
    )
    .await
    .map_err(JobError::retry)?;
    std::fs::create_dir_all(note.parent().expect("a draft has a folder"))
        .map_err(|e| JobError::retry(format!("creating the draft folder: {e}")))?;
    misa_db::sealed::write_data_file(&note, reply.as_bytes())
        .map_err(|e| JobError::retry(format!("writing {}: {e}", note.display())))?;
    if let Some(queue) = &state.job_queue {
        let body = format!("{name} is on the Agents page");
        let key = Some(format!("notify:{SKILL_DRAFT_KIND}:{name}"));
        if let Err(e) = crate::notifications::queue_notification(queue, "Skill draft ready", &body, key).await {
            tracing::warn!("skill draft: written, but its notification was not queued: {e:#}");
        }
    }
    let minutes = Duration::milliseconds(to_ms - from_ms).num_minutes();
    Ok(Some(json!({ "written": true, "runner": runner.name(), "minutes": minutes })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_lowercase_words_joined_by_single_hyphens() {
        for good in ["a", "file-expenses", "step2", &"x".repeat(64)] {
            assert!(valid_name(good), "{good}");
        }
        for bad in ["", "-a", "a-", "a--b", "A", "a b", "../x", "a/b", "a.md", &"x".repeat(65)] {
            assert!(!valid_name(bad), "{bad}");
        }
    }

    #[test]
    fn a_draft_lives_in_its_own_folder() {
        assert_eq!(draft_path(Path::new("/d"), "file-expenses"), Path::new("/d/skill-drafts/file-expenses/SKILL.md"));
    }

    #[test]
    fn a_range_must_end_after_it_starts_and_be_at_most_eight_hours() {
        assert!(range_problem(10, 10).is_some());
        assert!(range_problem(10, 5).is_some());
        assert!(range_problem(0, MAX_RANGE_MINUTES * 60_000).is_none());
        assert!(range_problem(0, MAX_RANGE_MINUTES * 60_000 + 1).is_some());
    }

    #[test]
    fn the_prompt_starts_with_task_and_holds_the_records() {
        let prompt = build_skill_prompt("file-expenses", "10:00  Safari - Expenses\n    New report\n").unwrap();
        assert!(prompt.starts_with("Task: file-expenses\n"), "{prompt}");
        assert!(prompt.contains("<records>\n10:00  Safari - Expenses\n    New report\n</records>"), "{prompt}");
        assert!(prompt.contains("SKILL.md"), "{prompt}");
    }

    #[test]
    fn nothing_recorded_gives_no_prompt() {
        assert!(build_skill_prompt("a", "").is_none());
        assert!(build_skill_prompt("a", " \n ").is_none());
    }

    #[test]
    fn very_long_records_are_cut() {
        let prompt = build_skill_prompt("a", &"x".repeat(MAX_RECORDS_CHARS + 10)).unwrap();
        assert!(prompt.contains(&format!("[records cut at {MAX_RECORDS_CHARS} characters]")));
        assert!(prompt.chars().count() < MAX_RECORDS_CHARS + 1000);
    }

    #[test]
    fn listed_drafts_are_sorted_and_skip_folders_without_a_skill_file() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["zeta", "alpha"] {
            let path = draft_path(dir.path(), name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, format!("# {name}")).unwrap();
        }
        std::fs::create_dir_all(dir.path().join(DRAFTS_DIR).join("empty")).unwrap();
        std::fs::create_dir_all(dir.path().join(DRAFTS_DIR).join("Bad Name")).unwrap();
        let names: Vec<String> = list_drafts(dir.path()).into_iter().map(|d| d.name).collect();
        assert_eq!(names, vec!["alpha", "zeta"]);
        assert!(list_drafts(&dir.path().join("missing")).is_empty());
    }
}
