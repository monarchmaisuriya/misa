//! Explicitly approved context. The chat id selects the scope, never the client.
use super::*;
use crate::objectives::{for_chat, Goal};

const MAX_MEMORY: usize = 4_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recall {
    pub scope: String,
    pub memory: String,
    pub goals: String,
}

#[derive(Serialize)]
struct Memory {
    scope: &'static str,
    memory: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    objective_status: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct Edit {
    scope: String,
    expected: String,
    memory: String,
    #[serde(default)]
    confirmed: bool,
}

fn location(dir: &Path, goal: Option<&Goal>) -> (&'static str, PathBuf) {
    match goal {
        Some(goal) => ("goal", dir.join(format!("memory-{}.txt", goal.id))),
        None => ("shared", dir.join("memory.txt")),
    }
}

fn load(path: &Path) -> Result<String, String> {
    match misa_db::sealed::read_data_text(path) {
        Ok(text) if text.chars().count() <= MAX_MEMORY => Ok(text),
        Ok(_) => Err("Saved memory is longer than 4000 characters".into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(format!("Could not read saved memory: {e}")),
    }
}

fn linked(data_dir: &Path, id: &str) -> Result<Option<Goal>, String> {
    let goal = for_chat(data_dir, id)?;
    if id.starts_with("goal-") && goal.is_none() {
        return Err("This chat's goal is unavailable. Restore the complete chats folder.".into());
    }
    Ok(goal)
}

pub(super) fn active(data_dir: &Path, id: &str) -> Result<Option<Goal>, String> {
    let goal = linked(data_dir, id)?;
    if goal.as_ref().is_some_and(|g| g.status != "active") {
        return Err("This goal is read-only".into());
    }
    Ok(goal)
}

pub(super) fn recall(data_dir: &Path, id: &str) -> Result<Recall, String> {
    let goal = active(data_dir, id)?;
    let goals = match &goal {
        Some(goal) => goal.prompt(),
        None => crate::goals::load(data_dir).map_err(|e| format!("Could not read your goals: {e}"))?,
    };
    let (scope, path) = location(&data_dir.join(CHATS_DIR), goal.as_ref());
    Ok(Recall { scope: scope.into(), memory: load(&path)?, goals: goals.trim().into() })
}

pub(super) async fn get_memory(State(state): State<Arc<AppState>>, UrlPath(id): UrlPath<String>) -> Response {
    access(state, id, None).await
}

pub(super) async fn save_memory(
    State(state): State<Arc<AppState>>,
    UrlPath(id): UrlPath<String>,
    Json(edit): Json<Edit>,
) -> Response {
    if !edit.confirmed || edit.memory.chars().count() > MAX_MEMORY {
        return json_error(StatusCode::BAD_REQUEST, "Confirm saving up to 4000 characters of memory");
    }
    access(state, id, Some(edit)).await
}

async fn access(state: Arc<AppState>, id: String, edit: Option<Edit>) -> Response {
    let (data_dir, _) = match parts(&state) {
        Ok(parts) => parts,
        Err(response) => return response,
    };
    blocking(move || {
        with_chats(&data_dir, |dir| {
            let Some(chat) = read_chat(dir, &id)? else { return Ok(refusal_response(Refusal::NotFound)) };
            let goal = match if edit.is_some() { active(&data_dir, &id) } else { linked(&data_dir, &id) } {
                Ok(goal) => goal,
                Err(e) => return Ok(json_error(StatusCode::CONFLICT, &e)),
            };
            let (scope, path) = location(dir, goal.as_ref());
            let mut memory = load(&path)?;
            if let Some(edit) = edit {
                if chat.pending.is_some() {
                    return Ok(refusal_response(Refusal::Busy));
                }
                if edit.scope != scope || edit.expected != memory {
                    return Ok(json_error(StatusCode::CONFLICT, "Memory changed. Reload it before saving."));
                }
                memory = edit.memory;
                misa_db::sealed::write_data_file(&path, memory.as_bytes())
                    .map_err(|e| format!("Could not save memory: {e}"))?;
            }
            Ok(Json(Memory { scope, memory, objective_status: goal.map(|g| g.status) }).into_response())
        })
    })
    .await
    .unwrap_or_else(store_error)
}
