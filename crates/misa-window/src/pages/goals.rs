//! Individual goals use the recorder's revision, including when a review arrives during an edit.
use crate::app::{hidden, Reading, Section, Shell, Start};
use crate::recorder;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use dioxus::prelude::*;
use misa_time::{DateTime, Local, NaiveDateTime, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::Path;

#[derive(Deserialize)]
struct List {
    goals: Vec<Goal>,
}

#[derive(Clone, PartialEq, Deserialize)]
struct Goal {
    id: String,
    chat_id: String,
    revision: u64,
    title: String,
    constraints: String,
    criteria: String,
    status: String,
    tasks: Vec<Task>,
    updates: Vec<Update>,
    followup: Followup,
}

#[derive(Clone, PartialEq, Deserialize)]
struct Task {
    id: String,
    title: String,
    state: String,
    evidence: String,
}

#[derive(Clone, PartialEq, Deserialize)]
struct Update {
    at_ms: i64,
    kind: String,
    text: String,
    evidence: String,
}

#[derive(Clone, PartialEq, Deserialize)]
struct Followup {
    settings: Settings,
    watch_error: Option<String>,
}

#[derive(Clone, PartialEq, Deserialize)]
struct Settings {
    next_review_ms: Option<i64>,
    repeat_minutes: Option<u32>,
    watch_path: Option<String>,
    alerts: bool,
}

fn local_time(ms: i64, format: &str) -> String {
    DateTime::<Utc>::from_timestamp_millis(ms).map(|t| t.with_timezone(&Local).format(format).to_string())
        .unwrap_or_else(|| "Date out of range".into())
}

const INPUT_TIME: &str = "%Y-%m-%dT%H:%M";
const DISPLAY_TIME: &str = "%b %d, %Y · %H:%M";

#[derive(Debug, Clone, PartialEq)]
enum Action {
    Create, Edit, AddTask, Task(String), Progress, Decision, Complete, Pause, Resume, Followup,
}

impl Action {
    fn label(&self) -> &'static str {
        match self {
            Self::Create => "New goal",
            Self::Edit => "Edit goal",
            Self::AddTask => "Add task",
            Self::Task(_) => "Update task",
            Self::Progress => "Log progress",
            Self::Decision => "Record decision",
            Self::Complete => "Complete goal",
            Self::Pause => "Pause goal",
            Self::Resume => "Resume goal",
            Self::Followup => "Review settings",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Draft {
    action: Action,
    target: Option<(String, u64)>,
    request_id: Option<uuid::Uuid>,
    text: String,
    criteria: String,
    constraints: String,
    evidence: String,
    state: String,
    confirmed: bool,
    due: String,
    repeat: String,
    path: Option<String>,
    alerts: bool,
}

impl Draft {
    fn new(action: Action, goal: Option<&Goal>) -> Self {
        let mut draft = Self {
            request_id: (action == Action::Create).then(uuid::Uuid::new_v4),
            action, target: goal.map(|g| (g.id.clone(),g.revision)),
            text:String::new(), criteria:String::new(), constraints:String::new(), evidence:String::new(),
            state:String::new(), confirmed:false, due:String::new(), repeat:String::new(), path:None, alerts:false,
        };
        if let Some(g) = goal {
            match &draft.action {
                Action::Edit => {
                    draft.text = g.title.clone();
                    draft.constraints = g.constraints.clone();
                    draft.criteria = g.criteria.clone();
                }
                Action::Complete => draft.criteria = g.criteria.clone(),
                Action::Task(id) => {
                    if let Some(task) = g.tasks.iter().find(|t| &t.id == id) {
                        draft.text = task.title.clone();
                        draft.state = task.state.clone();
                        draft.evidence = task.evidence.clone();
                    }
                }
                Action::Followup => {
                    let settings = &g.followup.settings;
                    draft.due = settings.next_review_ms.map(|ms| local_time(ms,INPUT_TIME)).unwrap_or_default();
                    draft.repeat = settings.repeat_minutes.map(|n| n.to_string()).unwrap_or_default();
                    draft.path = settings.watch_path.clone();
                    draft.alerts = settings.alerts;
                }
                _ => {}
            }
        }
        draft
    }

    fn stale(&self, goal: Option<&Goal>) -> bool {
        match (&self.target, goal) {
            (Some((id, revision)), Some(g)) => id != &g.id || *revision != g.revision,
            (None, None) => self.action != Action::Create,
            _ => true,
        }
    }

    fn body(&self) -> anyhow::Result<Value> {
        let mut body = match &self.action {
            Action::Create | Action::Edit => json!({
                "action": if self.action == Action::Create { "create" } else { "edit" },
                "title": self.text, "constraints": self.constraints, "criteria": self.criteria
            }),
            Action::AddTask => json!({"action":"add_task","title":self.text}),
            Action::Task(id) => json!({"action":"task","task_id":id,"state":self.state,"evidence":self.evidence}),
            Action::Pause => json!({"action":"pause"}),
            Action::Resume => json!({"action":"resume"}),
            Action::Progress => json!({"action":"progress","text":self.text,"evidence":self.evidence}),
            Action::Decision => json!({"action":"decision","text":self.text,"evidence":self.evidence}),
            Action::Complete => {
                anyhow::ensure!(self.confirmed, "Confirm that the goal meets its completion criteria.");
                json!({"action":"complete","text":self.text,"evidence":self.evidence,"confirmed":true})
            }
            Action::Followup => {
                let due = if self.due.is_empty() {
                    None
                } else {
                    let local = NaiveDateTime::parse_from_str(&self.due, INPUT_TIME)?;
                    let time = local.and_local_timezone(Local).single()
                        .ok_or_else(|| anyhow::anyhow!("Choose a local time outside the clock change."))?;
                    Some(time.timestamp_millis())
                };
                let repeat = if self.repeat.is_empty() {
                    None
                } else {
                    anyhow::ensure!(due.is_some(), "Choose a first review before setting a repeat interval.");
                    Some(self.repeat.parse::<u32>().map_err(|_| anyhow::anyhow!("Enter whole minutes."))?)
                };
                json!({"action":"followup","settings":{
                    "next_review_ms":due,"repeat_minutes":repeat,"watch_path":self.path,"alerts":self.alerts
                }})
            }
        };
        if let Some(request) = self.request_id {
            body["request_id"] = json!(request.to_string());
        }
        if let Some((id,revision)) = &self.target {
            body["id"] = json!(id);
            body["revision"] = json!(revision);
        }
        Ok(body)
    }
}

#[derive(Default, Clone, PartialEq)]
struct Goals {
    list: Option<Vec<Goal>>,
    selected: Option<String>,
    draft: Option<Draft>,
    error: Option<String>,
    busy: bool,
    uncertain_create: bool,
    notice: Option<String>,
}

impl Goals {
    fn current(&self) -> Option<&Goal> {
        let id = self.selected.as_ref()?;
        self.list.as_ref()?.iter().find(|g| &g.id == id)
    }

    fn loaded(&mut self, result: anyhow::Result<Option<List>>) {
        self.busy = false;
        self.error = match result {
            Ok(Some(list)) => {
                self.list = Some(list.goals);
                if self.selected.is_some() && self.current().is_none() {
                    self.selected = None;
                    Some("This goal is unavailable. Check the saved goals.".into())
                } else {
                    None
                }
            }
            Ok(None) => Some("Start Misa and refresh to load goals.".into()),
            Err(e) => Some(format!("Couldn't load goals. Refresh to try again. {e}")),
        };
    }

    fn submit(&mut self) -> Option<Value> {
        if self.busy { return None; }
        let draft = self.draft.as_ref()?;
        if draft.stale(self.current()) { return None; }
        let body = match draft.body() {
            Ok(body) => body,
            Err(e) => { self.error = Some(e.to_string()); return None; }
        };
        self.busy = true;
        Some(body)
    }

    fn saved(&mut self, result: anyhow::Result<Goal>) {
        self.busy = false;
        match result {
            Err(e) => {
                self.uncertain_create = self.draft.as_ref().is_some_and(|d| d.action == Action::Create);
                self.error = Some(format!("Couldn't confirm the change. Refresh to check before saving again. {e}"));
            }
            Ok(goal) => {
                self.uncertain_create = false;
                self.selected = Some(goal.id.clone());
                let list = self.list.get_or_insert_with(Vec::new);
                list.retain(|g| g.id != goal.id);
                list.insert(0, goal);
                self.draft = None;
                self.error = None;
                self.notice = Some("Saved".into());
            }
        }
    }
}

async fn save(dir: &Path, body: Value) -> anyhow::Result<Goal> {
    recorder::post(dir,"objectives",body).await
}

enum Act {
    Refresh, Select(Option<String>), Start(Action), Cancel, Change(fn(&mut Draft, String),String), Pick, Submit, Chat(String),
}

#[component]
pub fn GoalsPage() -> Element {
    let dir = use_context::<Start>().data_dir;
    let mut shell = use_context::<Shell>();
    let mut goals = use_signal(Goals::default);
    let mut reload = use_signal(|| 0);
    let running = use_memo(move || matches!(*shell.reading.read(), Reading::Running(_)));
    let reader = dir.clone();
    use_effect(move || {
        let _ = (running(), reload());
        if (shell.nav)().open != Section::Goals || goals.peek().busy {
            return;
        }
        let dir = reader.clone();
        goals.write().busy = true;
        goals.write().notice = None;
        spawn(async move { let result = recorder::read(&dir,"objectives").await; goals.write().loaded(result); });
    });
    let on = move |act| {
        if goals.peek().busy { return; }
        match act {
            Act::Refresh => reload += 1,
            Act::Select(id) => {
                let mut g = goals.write();
                g.selected = id;
                g.notice = None;
            }
            Act::Chat(id) => {
                shell.chat.set(Some(id));
                shell.show(Section::Chat);
            }
            Act::Start(action) => {
                let mut g = goals.write();
                g.notice = None;
                g.draft = Some(Draft::new(action,g.current()));
            }
            Act::Change(set,value) => { if let Some(draft) = &mut goals.write().draft { set(draft,value); } }
            Act::Cancel => {
                goals.write().draft = None;
                goals.write().uncertain_create = false;
                reload += 1;
            }
            Act::Pick => {
                goals.write().busy = true;
                spawn(async move {
                    let picked = rfd::AsyncFileDialog::new().set_title("Watch a local document").pick_file().await;
                    let mut g = goals.write();
                    g.busy = false;
                    if let Some(file) = picked {
                        if let Some(path) = file.path().to_str() {
                            if let Some(draft) = &mut g.draft { draft.path = Some(path.to_owned()); }
                        } else {
                            g.error = Some("Choose a document with a UTF-8 path.".into());
                        }
                    }
                });
            }
            Act::Submit => {
                let Some(body) = goals.write().submit() else { return };
                let dir = dir.clone();
                spawn(async move {
                    let saved = save(&dir,body).await;
                    if saved.is_ok() { shell.chats_changed += 1; }
                    goals.write().saved(saved);
                });
            }
        }
    };
    let state = goals();
    let chat_on = !hidden(Section::Chat, shell.reading.read().plugins_off());
    rsx! { GoalsView { state, on, chat_on } }
}

use crate::parts::FIELD;
const CHECK: &str = "flex min-h-8 items-center gap-2";
const GROUP: &str = "flex flex-wrap items-center gap-2";

#[component]
fn Editor(draft: Draft, on: EventHandler<Act>, stale: bool) -> Element {
    let action = draft.action.clone();
    let change = move |set: fn(&mut Draft,String)| move |event: FormEvent| on.call(Act::Change(set,event.value()));
    rsx! {
        div { class: "flex flex-col gap-4",
            h1 { tabindex:"-1", class: "text-2xl font-semibold", "{action.label()}" }
            if matches!(action, Action::Create | Action::Edit | Action::AddTask) {
                label { if action == Action::AddTask { "Task" } else { "Goal title" }
                    input { class: FIELD, value: draft.text.clone(), oninput: change(|d,v| d.text = v) }
                }
                if action != Action::AddTask {
                    label { "Completion criteria"
                        textarea { class: FIELD, value: draft.criteria.clone(), oninput: change(|d,v| d.criteria = v) }
                    }
                    label { "Constraints (optional)"
                        textarea { class: FIELD, value: draft.constraints.clone(), oninput: change(|d,v| d.constraints = v) }
                    }
                }
            } else if action == Action::Followup {
                p { "Misa checks once a minute while running. Clear both time fields to stop scheduled reviews." }
                div { class: GROUP,
                    label { class: "min-w-0 grow basis-56", "Next review (local time)"
                        input { class: FIELD, r#type:"datetime-local", value:draft.due, oninput:change(|d,v| d.due = v) }
                    }
                    label { class: "min-w-0 grow basis-56", "Repeat every (minutes, optional)"
                        input { class: FIELD, r#type:"number", min:1, max:525600, value:draft.repeat, oninput:change(|d,v| d.repeat = v) }
                    }
                }
                div { class: "space-y-2",
                    h3 { class: "font-medium", "Review when a file changes" }
                    p { "Choose one local file up to 2 MiB. Misa checks its contents for changes without storing or sending them." }
                    if let Some(path) = draft.path {
                        p { "{path}" }
                        Button { size:ButtonSize::Sm, variant:ButtonVariant::Outline,
                            onclick:move |_| on.call(Act::Change(|d,_| d.path = None,String::new())), "Remove file" }
                    } else {
                        Button { size:ButtonSize::Sm, variant:ButtonVariant::Outline, onclick:move |_| on.call(Act::Pick), "Choose file" }
                    }
                }
                label { class: CHECK,
                    input { r#type:"checkbox", checked:draft.alerts,
                        onchange:move |e| on.call(Act::Change(|d,v| d.alerts = v == "true",e.checked().to_string())) }
                    "Allow Mac alerts for this goal"
                }
            } else if matches!(action, Action::Resume | Action::Pause) {
                if action == Action::Pause { "Pause reviews, alerts, conversation and edits until you resume." }
                else { "Resume this goal and its configured reviews." }
            } else {
                if matches!(action, Action::Task(_)) {
                    p { "{draft.text}" }
                    label { "Task status"
                        select { class: FIELD, value:draft.state.clone(), onchange:change(|d,v| d.state = v),
                            for (state, label) in [("todo","To do"),("doing","In progress"),("blocked","Blocked"),("done","Done")] {
                                option { value:state, selected:draft.state == state, "{label}" }
                            }
                        }
                    }
                } else {
                    label { "Summary"
                        textarea { class:FIELD, value:draft.text.clone(), oninput:change(|d,v| d.text = v) }
                    }
                }
                label {
                    if draft.state == "done" || action == Action::Complete { "Evidence" } else { "Evidence (optional)" }
                    textarea { class:FIELD, value:draft.evidence, oninput:change(|d,v| d.evidence = v) }
                }
                if action == Action::Complete {
                    p { class: "whitespace-pre-wrap", "Completion is final. Criteria: {draft.criteria}" }
                    label { class:CHECK,
                        input { r#type:"checkbox", checked:draft.confirmed,
                            onchange:move |e| on.call(Act::Change(|d,v| d.confirmed = v == "true",e.checked().to_string())) }
                        "I checked the evidence and the goal meets these criteria."
                    }
                }
            }
            if stale {
                p { role:"alert", "This goal changed. Copy your draft, then cancel and reopen to review the latest version." }
            }
            div { class:GROUP,
                Button { disabled:stale, onclick:move |_| on.call(Act::Submit),
                    match action {
                        Action::Create => "Create goal",
                        Action::Complete | Action::Pause | Action::Resume => action.label(),
                        _ => "Save changes"
                    }
                }
                Button { variant:ButtonVariant::Outline, onclick:move |_| on.call(Act::Cancel), "Cancel" }
            }
        }
    }
}

fn progress(goal: &Goal) -> String {
    let done = goal.tasks.iter().filter(|t| t.state == "done").count();
    let blocked = goal.tasks.iter().filter(|t| t.state == "blocked").count();
    format!("{} · {done} of {} done · {blocked} blocked",goal.status,goal.tasks.len())
}

#[component]
fn Detail(goal: Goal, on: EventHandler<Act>, chat_on: bool) -> Element {
    let active = goal.status == "active";
    let finished = !goal.tasks.is_empty() && goal.tasks.iter().all(|t| t.state == "done" && !t.evidence.trim().is_empty());
    let settings = &goal.followup.settings;
    let action = |a: Action| {
        let label = a.label();
        rsx! { Button { size:ButtonSize::Sm, variant:ButtonVariant::Outline, onclick:move |_| on.call(Act::Start(a.clone())), "{label}" } }
    };
    rsx! {
        section { class:"space-y-3",
            h1 { tabindex:"-1", class:"text-2xl font-semibold", "{goal.title}" }
            p { class:"text-muted-foreground", "{progress(&goal)}" }
            p { class:"whitespace-pre-wrap", strong { "Completion criteria  " } "{goal.criteria}" }
            if !goal.constraints.is_empty() {
                p { class:"whitespace-pre-wrap", strong { "Constraints  " } "{goal.constraints}" }
            }
            div { class:GROUP,
                if chat_on {
                    Button { size:ButtonSize::Sm, onclick:move |_| on.call(Act::Chat(goal.chat_id.clone())), "Open conversation" }
                } else { "Enable Chat to open this conversation." }
                if active {
                    {action(Action::Edit)}
                    {action(Action::Pause)}
                    if finished { {action(Action::Complete)} }
                } else if goal.status == "paused" {
                    {action(Action::Resume)}
                    "Reviews and edits are paused."
                } else { "Completed goals are read-only." }
            }
        }
        section { class:"space-y-3 border-t pt-4",
            div { class:GROUP,
                h2 { class:"mr-auto text-lg font-semibold", "Tasks" }
                if active { {action(Action::AddTask)} }
            }
            if active && !finished { p { "To finish this goal, add at least one task and complete every task with evidence." } }
            for task in goal.tasks {
                div { key:"{task.id}", class:"flex flex-wrap items-start justify-between gap-2",
                    div { class:"min-w-0 flex-1",
                        p { class:"font-medium", "{task.title}" }
                        p { class:"whitespace-pre-wrap text-muted-foreground", "{task.state}" if !task.evidence.is_empty() { " · {task.evidence}" } }
                    }
                    if active { {action(Action::Task(task.id.clone()))} }
                }
            }
        }
        section { class:"space-y-2 border-t pt-4",
            div { class:GROUP,
                h2 { class:"mr-auto text-lg font-semibold", "Check-ins" }
                if active { {action(Action::Followup)} }
            }
            p {
                if let Some(ms) = settings.next_review_ms { "Next review · {local_time(ms, DISPLAY_TIME)}" } else { "No schedule" }
                if let Some(n) = settings.repeat_minutes { " · Every {n} min" }
                if settings.alerts { " · Alerts on" } else { " · Alerts off" }
            }
            if let Some(path) = &settings.watch_path { p { "Linked file · {path}" } } else { p { "File monitoring off" } }
            if let Some(problem) = &goal.followup.watch_error { p { role:"alert", "{problem}" } }
        }
        section { class:"space-y-3 border-t pt-4",
            div { class:GROUP,
                h2 { class:"mr-auto text-lg font-semibold", "Progress" }
                if active {
                    {action(Action::Progress)}
                    {action(Action::Decision)}
                }
            }
            if goal.updates.is_empty() { p { "No updates yet." } }
            for update in goal.updates.iter().rev() {
                div {
                    p { class:"text-sm font-medium text-muted-foreground", "{update.kind} · {local_time(update.at_ms, DISPLAY_TIME)}" }
                    p { class:"whitespace-pre-wrap", "{update.text}" }
                    if !update.evidence.is_empty() { p { class:"whitespace-pre-wrap", "Evidence · {update.evidence}" } }
                }
            }
        }
    }
}

#[component]
fn GoalsView(state: Goals, on: EventHandler<Act>, chat_on: bool) -> Element {
    let goal = state.current().cloned();
    rsx! {
        div { class:"min-h-0 flex-1 overflow-y-auto scrollbar-thin",
            fieldset { disabled:state.busy, class:"mx-auto min-w-0 max-w-3xl space-y-6 px-6 py-4 [overflow-wrap:anywhere]",
                div { class:GROUP,
                    if state.draft.is_some() {
                        span { class:"mr-auto font-medium", {goal.as_ref().map_or("Goals",|g| g.title.as_str())} }
                    } else if goal.is_some() {
                        Button { variant:ButtonVariant::Ghost, size:ButtonSize::Sm, class:"mr-auto", onclick:move |_| on.call(Act::Select(None)), "All goals" }
                    } else {
                        h1 { tabindex:"-1", class:"mr-auto text-2xl font-semibold", "Goals" }
                        if state.list.is_some() {
                            Button { size:ButtonSize::Sm, onclick:move |_| on.call(Act::Start(Action::Create)), "New goal" }
                        }
                    }
                    Button { variant:ButtonVariant::Outline, size:ButtonSize::Sm, onclick:move |_| on.call(Act::Refresh), "Refresh" }
                    if state.busy { span { role:"status","Working…" } }
                    else if let Some(note) = state.notice { span { role:"status","{note}" } }
                }
                if let Some(problem) = state.error { p { role:"alert","{problem}" } }
                if state.uncertain_create {
                    section { class:"space-y-2",
                        h2 { class:"font-medium", "Saved goals" }
                        p { "Refresh to check saved goals. Submit this draft unchanged to open or create the exact goal, even if another has the same name." }
                        if let Some(list) = &state.list {
                            if list.is_empty() { p { "No saved goals." } }
                            for g in list {
                                p { strong { "{g.title}" } " · {g.criteria}" }
                            }
                        }
                    }
                }
                if let Some(draft) = state.draft {
                    Editor { stale:draft.stale(goal.as_ref()), draft, on }
                } else if let Some(goal) = goal {
                    Detail { goal, on, chat_on }
                } else if let Some(list) = state.list {
                    if list.is_empty() {
                        p { "Create a goal to track tasks, collect evidence and schedule reviews." }
                    }
                    for g in list {
                        button { key:"{g.id}", class:"block w-full rounded-md border-b p-3 text-left hover:bg-accent focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-foreground",
                            onclick:move |_| on.call(Act::Select(Some(g.id.clone()))),
                            span { class:"block font-semibold", "{g.title}" }
                            span { class:"text-sm text-muted-foreground", "{progress(&g)}" }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn detail_and_editor_offer_one_focus_destination() {
        for action in [None, Some(Action::Complete)] {
            let name = if action.is_some() { "goal-editor" } else { "goal-detail" };
            let body = page("active", action);
            crate::app::shared_sample::preview(name, &body);
            assert_eq!(body.matches("<h1").count(), 1);
            assert!(body.split_once("<h1").unwrap().1.split_once('>').unwrap().0.contains("tabindex=\"-1\""));
        }
    }

    use super::*;
    use crate::fake_misa::FakeMisa;
    use std::sync::Arc;

    fn goal() -> Goal {
        serde_json::from_value(json!({
            "id":"a","chat_id":"goal-a","title":"Ship the release","criteria":"All checks pass","constraints":"Offline",
            "status":"active","revision":3,"tasks":[{"id":"t","title":"Check installer","state":"blocked","evidence":"Waiting for build"}],
            "updates":[{"at_ms":1741000000000_i64,"kind":"progress","text":"Built the app","evidence":"Build log"}],
            "followup":{"settings":{"next_review_ms":null,"repeat_minutes":null,"watch_path":null,"alerts":false}}
        })).unwrap()
    }

    #[test]
    fn a_stale_save_preserves_the_original_goal_draft() {
        let mut draft = Draft::new(Action::Followup,Some(&goal()));
        draft.repeat = "60".into();
        draft.due = "2030-01-03T10:30".into();
        let mut state = Goals { selected:Some(goal().id), draft:Some(draft.clone()), ..Default::default() };
        state.loaded(Ok(Some(List { goals:vec![goal()] })));
        let work=state.submit().unwrap();
        assert_eq!(work["revision"],3);
        assert_eq!(work["id"],goal().id);
        assert!(state.submit().is_none());
        state.saved(Err(anyhow::anyhow!("stale revision")));
        for changed in [Goal { id:"other".into(),..goal() }, Goal { revision:4,..goal() }] {
            state.selected=Some(changed.id.clone());
            state.loaded(Ok(Some(List { goals:vec![changed] })));
            assert!(state.submit().is_none());
            assert!(!state.busy);
        }
        assert_eq!(state.current().unwrap().revision,4);
        assert_eq!(state.draft,Some(draft));
        assert_eq!(state.draft.unwrap().body().unwrap()["revision"],3);
    }

    #[test]
    fn uncertain_creates_reuse_one_request_id_only_for_this_draft() {
        let draft = Draft::new(Action::Create,None);
        let request = draft.body().unwrap()["request_id"].clone();
        assert!(request.is_string());
        let mut goals = Goals { draft:Some(draft), ..Default::default() };
        goals.saved(Err(anyhow::anyhow!("Lost response")));
        goals.loaded(Ok(Some(List { goals:vec![goal()] })));
        assert!(goals.uncertain_create);
        assert_eq!(goals.draft.unwrap().body().unwrap()["request_id"],request);
        assert_ne!(Draft::new(Action::Create,None).body().unwrap()["request_id"],request);
        assert!(Draft::new(Action::Edit,Some(&goal())).body().unwrap().get("request_id").is_none());
    }

    #[tokio::test]
    async fn stale_followup_keeps_the_draft_and_uses_the_original_revision() {
        let misa = FakeMisa::running(Arc::new(|_,_,_| (409,"Reload the goal".into())));
        let mut draft = Draft::new(Action::Followup, Some(&goal()));
        let body = draft.body().unwrap();
        assert_eq!(body["settings"], json!({"next_review_ms":null,"repeat_minutes":null,"watch_path":null,"alerts":false}));
        draft.path = Some("/private/tmp/selected.txt".into());
        draft.alerts = true;
        draft.due = "2030-01-03T10:30".into();
        draft.repeat = "60".into();
        let mut state = Goals { draft:Some(draft.clone()), ..Default::default() };
        state.loaded(Ok(Some(List { goals:vec![Goal { revision:4,..goal() }] })));
        let result = save(&misa.data_dir(), state.draft.as_ref().unwrap().body().unwrap()).await;
        state.saved(result);
        assert!(state.error.is_some());
        assert_eq!(state.draft, Some(draft));
        let (method, route, body) = misa.sent();
        assert_eq!((method.as_str(),route.as_str()), ("post","/control/objectives"));
        assert_eq!(body["revision"], 3);
        assert_eq!(body["settings"]["repeat_minutes"], 60);
        assert_eq!(local_time(body["settings"]["next_review_ms"].as_i64().unwrap(),INPUT_TIME), "2030-01-03T10:30");
        assert_eq!(body["settings"]["alerts"], true);
        assert_eq!(body["settings"]["watch_path"], "/private/tmp/selected.txt");
    }

    fn page(status: &str, action: Option<Action>) -> String {
        let mut selected = goal();
        selected.status = status.into();
        let state = Goals {
            selected:Some(selected.id.clone()), draft:action.map(|a| Draft::new(a,Some(&selected))),
            list:Some(vec![selected]), ..Default::default()
        };
        #[component]
        fn Sample(state: Goals) -> Element {
            rsx! { GoalsView { state, on: |_| {}, chat_on:true } }
        }
        let mut dom = VirtualDom::new_with_props(Sample,SampleProps { state });
        dom.rebuild_in_place();
        crate::page::keep_sample(dioxus_ssr::render(&dom))
    }

    #[test]
    fn completion_requires_a_deliberate_check_against_the_criteria() {
        let mut draft = Draft::new(Action::Complete,Some(&goal()));
        assert!(draft.body().is_err());
        assert_eq!(draft.criteria, "All checks pass");
        draft.confirmed = true;
        draft.text = "Ready".into();
        draft.evidence = "Log".into();
        assert_eq!(draft.body().unwrap(),json!({"id":"a","revision":3,"action":"complete","text":"Ready","evidence":"Log","confirmed":true}));
    }

    #[test]
    fn active_goal_shows_evidence_and_remaining_work() {
        let html = page("active",None);
        for label in ["0 of 1", "Waiting for build", "Built the app", "Open conversation", "Pause", "Add task"] {
            assert!(html.contains(label), "{label}");
        }
    }

    #[test]
    fn followup_is_explicit_and_off_by_default() {
        let html = page("active",Some(Action::Followup));
        assert!(html.contains("Choose file") && html.contains("alerts") && !html.contains(" checked"));
    }

    #[test]
    fn inactive_goals_hide_edits() {
        for status in ["paused","completed"] {
            let html = page(status,None);
            assert_eq!(html.contains("Resume"),status == "paused");
            assert!(!html.contains("Add task") && !html.contains("Pause goal"));
        }
    }
}
