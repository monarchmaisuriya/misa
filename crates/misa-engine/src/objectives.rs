//! One goal owns its conversation id, tasks and review state. Store them
//! together so a delayed check cannot overwrite a newer user edit.

use crate::followup::{self, FollowUp, FollowUpSettings};
use crate::server::{json_error, AppState};
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use misa_db::sealed;
use misa_jobs::worker::now_ms;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::Arc;
use uuid::Uuid;

const STORE: &str = "chats/objectives.json";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Goal {
    pub request_id: String,
    pub id: String,
    pub chat_id: String,
    pub revision: u64,
    pub title: String,
    pub constraints: String,
    pub criteria: String,
    pub status: String,
    pub tasks: Vec<Task>,
    pub updates: Vec<Update>,
    #[serde(default)]
    pub followup: FollowUp,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Task {
    pub id: String,
    pub title: String,
    pub state: String,
    pub evidence: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Update {
    pub at_ms: i64,
    pub kind: String,
    pub text: String,
    pub evidence: String,
}

impl Goal {
    pub fn prompt(&self) -> String {
        let mut text = format!("Goal: {}\nCompletion criteria: {}\nConstraints: {}", self.title, self.criteria, self.constraints);
        let done = self.tasks.iter().filter(|task| task.state == "done").count();
        text.push_str(&format!("\nTasks done: {done}/{}", self.tasks.len()));
        for task in self.tasks.iter().filter(|task| task.state != "done").take(8) {
            text.push_str(&format!("\n{}: {}", task.state, task.title));
        }
        for update in self.updates.iter().rev().filter(|u| matches!(u.kind.as_str(), "progress" | "decision")).take(3) {
            text.push_str(&format!("\n{}: {}", update.kind, update.text.chars().take(500).collect::<String>()));
        }
        text
    }
}

// Atomic replacement makes unlocked reads see one complete version.
pub fn list(dir: &Path) -> Result<Vec<Goal>, String> {
    let text = match sealed::read_data_text(&dir.join(STORE)) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("Could not read goals: {e}")),
    };
    let goals: Vec<Goal> = serde_json::from_str(&text).map_err(|e| format!("Could not decode goals: {e}"))?;
    let mut requests = std::collections::HashSet::new();
    let mut ids = std::collections::HashSet::new();
    for goal in &goals {
        followup::validate(&goal.followup.settings)?;
        if !valid_request_id(&goal.request_id) || !requests.insert(&goal.request_id)
            || !Uuid::parse_str(&goal.id).is_ok_and(|id| id.to_string() == goal.id)
            || goal.chat_id != format!("goal-{}", goal.id) || !ids.insert(&goal.id)
            || !matches!(goal.status.as_str(), "active" | "paused" | "completed")
        {
            return Err("Invalid saved goal identity or status".into());
        }
    }
    Ok(goals)
}

pub fn for_chat(dir: &Path, id: &str) -> Result<Option<Goal>, String> {
    if !id.starts_with("goal-") {
        return Ok(None);
    }
    Ok(list(dir)?.into_iter().find(|g| g.chat_id == id))
}

fn save(dir: &Path, goals: &[Goal]) -> Result<(), String> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir.join("chats"))
        .map_err(|e| format!("Could not create the chats folder: {e}"))?;
    let bytes = serde_json::to_vec(goals).map_err(|e| format!("Could not encode goals: {e}"))?;
    sealed::write_data_file(&dir.join(STORE), &bytes).map_err(|e| format!("Could not save goals: {e}"))
}

fn transaction<T>(dir: &Path, f: impl FnOnce(&mut Vec<Goal>) -> Result<(T, bool), String>) -> Result<T, String> {
    misa_config::with_lock(dir, "objectives.lock", || {
        let mut goals = list(dir)?;
        let (result, changed) = f(&mut goals)?;
        if changed {
            save(dir, &goals)?;
        }
        Ok(result)
    })
}

fn revise<T>(goal: &mut Goal, edit: impl FnOnce(&mut Goal) -> Result<T, String>) -> Result<(T, bool), String> {
    let before = goal.clone();
    let result = edit(goal)?;
    let changed = before != *goal;
    if changed {
        goal.revision = before.revision.checked_add(1).ok_or("Goal revision exhausted")?;
    }
    Ok((result, changed))
}

pub fn mutate<T>(dir: &Path, id: &str, edit: impl FnOnce(&mut Goal) -> Result<T, String>) -> Result<T, String> {
    transaction(dir, |goals| {
        let goal = goals.iter_mut().find(|g| g.id == id).ok_or("Goal not found")?;
        revise(goal, edit)
    })
}

#[derive(Deserialize)]
pub(crate) struct Request {
    id: Option<String>,
    revision: Option<u64>,
    #[serde(flatten)]
    action: Action,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    Create { request_id: String, title: String, #[serde(default)] constraints: String, criteria: String },
    Edit(Description),
    AddTask { title: String },
    Task { task_id: String, state: String, #[serde(default)] evidence: String },
    Progress(Report),
    Decision(Report),
    Complete { text: String, evidence: String, confirmed: bool },
    Pause,
    Resume,
    Followup { settings: FollowUpSettings },
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Description {
    title: String,
    #[serde(default)]
    constraints: String,
    criteria: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Report {
    text: String,
    #[serde(default)]
    evidence: String,
}

fn checked(value: String, field: &str, max: usize, required: bool) -> Result<String, String> {
    let value = value.trim();
    if required && value.is_empty() {
        return Err(format!("Enter {field}"));
    }
    if value.chars().count() > max {
        return Err(format!("Keep {field} within {max} characters"));
    }
    Ok(value.to_owned())
}

impl Description {
    fn validate(self) -> Result<Self, String> {
        Ok(Self {
            title: checked(self.title, "a title", 160, true)?,
            constraints: checked(self.constraints, "constraints", 2000, false)?,
            criteria: checked(self.criteria, "completion criteria", 1000, true)?,
        })
    }
}

impl Goal {
    fn create(request_id: String, description: Description) -> Self {
        let id = Uuid::new_v4().to_string();
        Self {
            request_id,
            chat_id: format!("goal-{id}"),
            id,
            revision: 1,
            title: description.title,
            constraints: description.constraints,
            criteria: description.criteria,
            status: "active".into(),
            tasks: Vec::new(),
            updates: Vec::new(),
            followup: FollowUp::default(),
        }
    }

    fn report(&mut self, kind: &str, report: Report, now: i64) -> Result<(), String> {
        self.updates.push(Update {
            at_ms: now,
            kind: kind.into(),
            text: checked(report.text, "an update", 2000, true)?,
            evidence: checked(report.evidence, "evidence", 1000, kind == "complete")?,
        });
        Ok(())
    }

    fn apply(&mut self, action: Action) -> Result<(), String> {
        if self.status == "completed" {
            return Err("Completed goals are read-only".into());
        }
        if self.status == "paused" && !matches!(action, Action::Resume) {
            return Err("Resume this goal before changing it".into());
        }
        let now = now_ms();
        let kind = match action {
            Action::Create { .. } => return Err("Create a new goal separately".into()),
            Action::Edit(description) => {
                let description = description.validate()?;
                self.title = description.title;
                self.constraints = description.constraints;
                self.criteria = description.criteria;
                "edit"
            }
            Action::AddTask { title } => {
                self.tasks.push(Task {
                    id: Uuid::new_v4().to_string(),
                    title: checked(title, "a task title", 240, true)?,
                    state: "todo".into(),
                    evidence: String::new(),
                });
                "add_task"
            }
            Action::Task { task_id, state, evidence } => {
                if !matches!(state.as_str(), "todo" | "doing" | "blocked" | "done") {
                    return Err("Choose a valid task state".into());
                }
                let task = self.tasks.iter_mut().find(|task| task.id == task_id).ok_or("Task not found")?;
                task.evidence = checked(evidence, "evidence", 1000, state == "done")?;
                task.state = state;
                "task"
            }
            Action::Decision(report) => {
                self.report("decision", report, now)?;
                "decision"
            }
            Action::Progress(report) => {
                self.report("progress", report, now)?;
                "progress"
            }
            Action::Complete { text, evidence, confirmed } => {
                if !confirmed || self.tasks.is_empty() || self.tasks.iter().any(|t| t.state != "done" || t.evidence.trim().is_empty()) {
                    return Err("Finish every task with evidence and confirm the completion criteria".into());
                }
                self.report("complete", Report { text, evidence }, now)?;
                self.status = "completed".into();
                "complete"
            }
            Action::Pause => {
                self.status = "paused".into();
                "pause"
            }
            Action::Resume => {
                if self.status != "paused" {
                    return Err("Only paused goals can resume".into());
                }
                self.status = "active".into();
                "resume"
            }
            Action::Followup { settings } => return followup::configure(self, settings, now),
        };
        followup::on_edit(self, kind, now)
    }
}

fn valid_request_id(value: &str) -> bool {
    Uuid::parse_str(value).is_ok_and(|id| id.get_version_num() == 4 && id.to_string() == value)
}

fn change(dir: &Path, request: Request) -> Result<Response, String> {
    let Request { id, revision, action } = request;
    if let Action::Create { request_id, title, constraints, criteria } = action {
        if id.is_some() || revision.is_some() || !valid_request_id(&request_id) {
            return Ok(json_error(StatusCode::BAD_REQUEST, "Start a new goal with a unique request id"));
        }
        let description = match (Description { title, constraints, criteria }).validate() {
            Ok(d) => d,
            Err(e) => return Ok(json_error(StatusCode::BAD_REQUEST, &e)),
        };
        // Persist the draft identity before creating the separate chat. A lost
        // response or failed chat write can then resume at the same goal.
        let goal = transaction(dir, |goals| {
            if let Some(existing) = goals.iter().find(|g| g.request_id == request_id) {
                return Ok((existing.clone(), false));
            }
            let goal = Goal::create(request_id, description.clone());
            goals.insert(0, goal.clone());
            Ok((goal, true))
        })?;
        if goal.title != description.title || goal.constraints != description.constraints || goal.criteria != description.criteria {
            return Ok(json_error(StatusCode::CONFLICT, "This draft was already saved. Reload Goals to review it."));
        }
        crate::chat::ensure_chat(dir, &goal.chat_id, &goal.title)
            .map_err(|e| format!("Goal saved. Reload Goals to open its chat: {e}"))?;
        return Ok(Json(goal).into_response());
    }
    let (Some(id), Some(revision)) = (id, revision) else {
        return Ok(json_error(StatusCode::BAD_REQUEST, "Choose a goal and its revision"));
    };
    transaction(dir, |goals| {
        let Some(goal) = goals.iter_mut().find(|g| g.id == id) else {
            return Ok((json_error(StatusCode::NOT_FOUND, "Goal not found"), false));
        };
        if goal.revision != revision {
            return Ok((json_error(StatusCode::CONFLICT, "Goal changed. Reload before saving."), false));
        }
        match revise(goal, |g| g.apply(action)) {
            Ok(((), changed)) => Ok((Json(goal).into_response(), changed)),
            Err(e) => Ok((json_error(StatusCode::BAD_REQUEST, &e), false)),
        }
    })
}

async fn control(state: Arc<AppState>, operation: impl FnOnce(&Path) -> Result<Response, String> + Send + 'static) -> Response {
    let Some(recorder) = &state.recorder_control else {
        return json_error(StatusCode::SERVICE_UNAVAILABLE, "The recorder is unavailable");
    };
    let dir = recorder.data_dir.clone();
    match tokio::task::spawn_blocking(move || operation(&dir)).await {
        Ok(Ok(response)) => response,
        Ok(Err(e)) => json_error(StatusCode::INTERNAL_SERVER_ERROR, &e),
        Err(e) => json_error(StatusCode::INTERNAL_SERVER_ERROR, &format!("Goal operation stopped: {e}")),
    }
}

pub(crate) async fn read(State(state): State<Arc<AppState>>) -> Response {
    control(state, |dir| {
        let goals = list(dir)?;
        for goal in &goals {
            crate::chat::ensure_chat(dir, &goal.chat_id, &goal.title)?;
        }
        Ok(Json(serde_json::json!({ "goals": goals })).into_response())
    }).await
}

pub(crate) async fn write(State(state): State<Arc<AppState>>, Json(request): Json<Request>) -> Response {
    control(state, move |dir| change(dir, request)).await
}

#[cfg(test)]
mod tests;
