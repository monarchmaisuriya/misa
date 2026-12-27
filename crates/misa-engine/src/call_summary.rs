//! A summary with action items for each call, written by the notes runner
//! when the call ends. Each summary is a durable `call-summary` job, so a
//! restart or a runner failure does not lose it.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Result;
use futures::StreamExt;
use misa_config::{load_user_config, ModelJob, NotesRunner};
use misa_db::{MeetingRecord, MeetingTranscriptSegment};
use misa_jobs::queue::{NewJob, Queue};
use misa_jobs::worker::{JobContext, JobError, KindSpec};
use misa_plugin::{BoxFuture, Manifest, Plugin, PluginContext, RunContext};
use misa_time::{DateTime, Local, TimeZone, Utc};
use serde_json::{json, Value};

use crate::plugins::EngineShared;
use crate::server::AppState;

pub const CALL_SUMMARY_KIND: &str = "call-summary";
/// How long after a call ends its summary starts, so the last lines of
/// speech are transcribed first.
const SUMMARY_DELAY_MS: i64 = 30_000;
/// Calls that ended this long ago or less get a summary at start if they
/// have none, which covers a summary lost while Misa was quit.
const OWED_WINDOW_MS: i64 = 24 * 60 * 60 * 1000;
const INSTRUCTIONS: &str = "Write detailed call notes in Markdown, with detail proportional to the conversation. \
Start with a short summary of the purpose and outcome. Use `## Discussion` grouped by topic: preserve \
concrete context, alternatives, constraints, technical details, numbers and stated reasons. \
Use `## Decisions` for actual agreements, distinguishing proposals and later reversals. \
Use `## Action items` for explicit commitments: action, owner, deadline and dependencies when stated. \
Mark missing owners or deadlines as unspecified; never invent them or assign an unknown speaker to the user. \
Use `## Open questions and blockers` for unresolved issues and the context needed to resume them. \
Cite transcript timestamps for important decisions and commitments. Preserve uncertainty, disagreements \
and corrections. Omit filler and repeated wording, not distinct facts. Use only transcript evidence; \
call metadata is context, not proof that someone attended or spoke. Write \"none recorded\" where appropriate.";

/// The file a call's summary goes in: `notes/calls/<local start>-<id>.md`.
/// A start time that does not parse uses the id alone, so the name stays
/// unique.
pub fn summary_path(data_dir: &Path, meeting: &MeetingRecord) -> PathBuf {
    let name = match DateTime::parse_from_rfc3339(&meeting.meeting_start) {
        Ok(start) => format!("{}-{}.md", start.with_timezone(&Local).format("%Y-%m-%d-%H%M"), meeting.id),
        Err(_) => format!("call-{}.md", meeting.id),
    };
    data_dir.join("notes").join("calls").join(name)
}

/// Complete call evidence and instructions, or `None` when nobody spoke.
pub fn build_call_note(
    meeting: &MeetingRecord,
    segments: &[MeetingTranscriptSegment],
    app_instructions: &[(String, String)],
) -> Option<misa_jobs::note::NoteInput> {
    let lines: Vec<String> = segments
        .iter()
        .filter(|s| !s.transcript.trim().is_empty())
        .map(|s| format!("[{}] {}: {}", s.captured_at, s.speaker_name.as_deref().filter(|name| !name.trim().is_empty()).unwrap_or("Unknown speaker"), s.transcript.trim()))
        .collect();
    if lines.is_empty() {
        return None;
    }
    let rules: String = app_instructions
        .iter()
        .filter(|(app, _)| app.eq_ignore_ascii_case(&meeting.meeting_app))
        .map(|(_, instructions)| format!("\nFor {} calls: {instructions}\n", meeting.meeting_app))
        .collect();
    let ended = meeting.meeting_end.as_deref().unwrap_or("unknown");
    Some(misa_jobs::note::NoteInput {
        context: format!("Call: {} from {} to {}\nTitle: {}", meeting.meeting_app, meeting.meeting_start, ended, meeting.title.as_deref().unwrap_or("not recorded")),
        instructions: format!("{INSTRUCTIONS}\n{rules}"),
        records: lines.join("\n"),
    })
}

/// The ended calls in `meetings` that are no older than the owed window
/// and have no summary file yet.
pub fn owed_calls<'a>(
    meetings: &'a [MeetingRecord],
    now_ms: i64,
    data_dir: &Path,
    exists: impl Fn(&Path) -> bool,
) -> Vec<&'a MeetingRecord> {
    meetings
        .iter()
        .filter(|m| {
            let ended = m.meeting_end.as_deref().and_then(|end| DateTime::parse_from_rfc3339(end).ok());
            ended.is_some_and(|end| now_ms - end.timestamp_millis() <= OWED_WINDOW_MS)
                && !exists(&summary_path(data_dir, m))
        })
        .collect()
}

/// Queues the summary job for one call. A call already queued is not
/// queued twice.
pub async fn queue_call_summary(queue: &Queue, meeting_id: i64, run_after_ms: i64) -> Result<()> {
    let job = NewJob {
        kind: CALL_SUMMARY_KIND.to_string(),
        payload: json!({ "meeting_id": meeting_id }),
        max_attempts: 3,
        dedupe_key: Some(format!("{CALL_SUMMARY_KIND}:{meeting_id}")),
        run_after_ms,
    };
    queue.enqueue(&job, Local::now().timestamp_millis()).await?;
    Ok(())
}

/// Writes call summaries, and queues one when each call ends.
pub struct CallSummaryPlugin {
    pub state: Arc<AppState>,
    pub data_dir: Option<PathBuf>,
}

impl Plugin<EngineShared> for CallSummaryPlugin {
    fn manifest(&self) -> Manifest {
        Manifest::built_in("call-summary", "Call summaries")
    }

    fn register(&self, cx: &mut PluginContext) -> Result<()> {
        let (state, data_dir) = (self.state.clone(), self.data_dir.clone());
        cx.job_handler(KindSpec::new(CALL_SUMMARY_KIND), move |_ctx: JobContext, payload: Value| {
            let (state, data_dir) = (state.clone(), data_dir.clone());
            async move { summarize(&state, data_dir.as_deref(), payload).await }
        });
        Ok(())
    }

    fn service(&self, mut cx: RunContext<EngineShared>) -> Option<BoxFuture<Result<()>>> {
        let queue = self.state.job_queue.clone()?;
        let data_dir = self.data_dir.clone()?;
        let db = self.state.db.clone();
        Some(Box::pin(async move {
            let mut ended = misa_events::subscribe_to_event::<Value>("meeting_ended");
            queue_owed(&db, &queue, &data_dir).await;
            loop {
                tokio::select! {
                    event = ended.next() => {
                        let Some(event) = event else { break };
                        // Events without an id come from an older detector and name no call.
                        let Some(id) = event.data.get("meeting_id").and_then(Value::as_i64) else { continue };
                        let at = Local::now().timestamp_millis() + SUMMARY_DELAY_MS;
                        if let Err(e) = queue_call_summary(&queue, id, at).await {
                            tracing::error!("call summary: could not queue call {id}: {e:#}");
                        }
                    }
                    _ = cx.stopped() => break,
                }
            }
            Ok(())
        }))
    }
}

async fn queue_owed(db: &misa_db::DatabaseManager, queue: &Queue, data_dir: &Path) {
    let now = Local::now();
    let since = Utc
        .timestamp_millis_opt(now.timestamp_millis() - 2 * OWED_WINDOW_MS)
        .single()
        .map(|t| t.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string());
    let meetings = match db.list_meetings(since.as_deref(), None, None, 200, 0).await {
        Ok(meetings) => meetings,
        Err(e) => return tracing::error!("call summary: could not list recent calls: {e}"),
    };
    for meeting in owed_calls(&meetings, now.timestamp_millis(), data_dir, Path::exists) {
        if let Err(e) = queue_call_summary(queue, meeting.id, 0).await {
            tracing::error!("call summary: could not queue call {}: {e:#}", meeting.id);
        }
    }
}

fn skipped(reason: &str) -> Result<Option<Value>, JobError> {
    Ok(Some(json!({ "written": false, "reason": reason })))
}

async fn summarize(state: &AppState, data_dir: Option<&Path>, payload: Value) -> Result<Option<Value>, JobError> {
    let data_dir = data_dir.ok_or_else(|| JobError::permanent("this program has no data folder"))?;
    let id = payload
        .get("meeting_id")
        .and_then(Value::as_i64)
        .ok_or_else(|| JobError::permanent("a call summary needs a meeting_id"))?;
    let config = load_user_config(data_dir).map_err(JobError::retry)?;
    if !config.call_summary {
        return skipped("call summaries are off in Misa's settings");
    }
    // The same runner and model as the daily note, so the three notes jobs
    // can never disagree. A setting that stops the runner fails the job at
    // once: another try cannot fix it, and Retry is there after the change.
    let (runner, model, blocked) = crate::routes::control::job_readiness(data_dir, ModelJob::Notes);
    if runner == NotesRunner::None {
        return skipped("no notes runner is set");
    }
    let meeting = state.db.get_meeting_by_id(id).await.map_err(|e| JobError::retry(format!("reading call {id}: {e}")))?;
    if meeting.meeting_end.is_none() {
        return Err(JobError::later(Local::now().timestamp_millis() + SUMMARY_DELAY_MS, "the call has not ended"));
    }
    let note = summary_path(data_dir, &meeting);
    if note.exists() {
        return skipped("this call already has a summary");
    }
    let segments = state
        .db
        .list_meeting_transcript_segments(id)
        .await
        .map_err(|e| JobError::retry(format!("reading call {id}'s transcript: {e}")))?;
    let Some(input) = build_call_note(&meeting, &segments, &config.app_instructions()) else {
        return skipped("nobody spoke in this call");
    };
    if let Some(reason) = blocked {
        return Err(JobError::permanent(reason));
    }
    let work_dir = data_dir.join("jobs").join(CALL_SUMMARY_KIND).join("work");
    std::fs::create_dir_all(&work_dir).map_err(|e| JobError::retry(format!("creating {}: {e}", work_dir.display())))?;
    let reply = misa_jobs::note::generate(
        &input,
        runner,
        model.as_deref(),
        &misa_jobs::RunnerPrograms::default(),
        &work_dir,
        misa_jobs::RUNNER_TIMEOUT,
    )
    .await
    .map_err(JobError::from)?;
    std::fs::create_dir_all(note.parent().expect("a summary has a folder"))
        .map_err(|e| JobError::retry(format!("creating the calls folder: {e}")))?;
    misa_db::sealed::write_data_file(&note, reply.as_bytes())
        .map_err(|e| JobError::retry(format!("writing {}: {e}", note.display())))?;
    if let Some(queue) = &state.job_queue {
        let body = format!("{} call summary is in Notes", meeting.meeting_app);
        let key = Some(format!("notify:{CALL_SUMMARY_KIND}:{id}"));
        if let Err(e) = crate::notifications::queue_notification(queue, "Call summary ready", &body, key).await {
            tracing::warn!("call summary: written, but its notification was not queued: {e:#}");
        }
    }
    Ok(Some(json!({ "written": true, "runner": runner.name() })))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(id: i64, start: &str, end: Option<&str>) -> MeetingRecord {
        MeetingRecord {
            id,
            meeting_start: start.to_string(),
            meeting_end: end.map(str::to_string),
            meeting_app: "Zoom".to_string(),
            title: None,
            attendees: None,
            note: None,
            detection_source: "app".to_string(),
            created_at: start.to_string(),
        }
    }

    fn line(speaker: Option<&str>, text: &str) -> MeetingTranscriptSegment {
        MeetingTranscriptSegment {
            id: 0,
            meeting_id: 7,
            source: "audio".to_string(),
            provider: "whisper".to_string(),
            model: None,
            item_id: String::new(),
            device_name: "mic".to_string(),
            device_type: "input".to_string(),
            audio_transcription_id: None,
            audio_chunk_id: None,
            audio_file_path: None,
            speaker_id: None,
            speaker_name: speaker.map(str::to_string),
            transcript: text.to_string(),
            captured_at: "2026-12-24T10:00:00.000Z".to_string(),
            created_at: "2026-12-24T10:00:00.000Z".to_string(),
        }
    }

    #[test]
    fn a_summary_is_named_by_the_call_s_local_start_and_id() {
        let start = "2026-12-24T10:05:00.000Z";
        let local = DateTime::parse_from_rfc3339(start).unwrap().with_timezone(&Local).format("%Y-%m-%d-%H%M").to_string();
        let path = summary_path(Path::new("/d"), &call(7, start, None));
        assert_eq!(path, Path::new("/d/notes/calls").join(format!("{local}-7.md")));
        assert_eq!(summary_path(Path::new("/d"), &call(8, "garbage", None)), Path::new("/d/notes/calls/call-8.md"));
    }

    #[test]
    fn the_prompt_has_every_spoken_line_in_order_and_the_call_app_s_rules() {
        let meeting = call(7, "2026-12-24T10:00:00.000Z", Some("2026-12-24T10:30:00.000Z"));
        let lines = [line(Some("Asha"), "ship friday"), line(None, "  "), line(None, "ok")];
        let rules = vec![("zoom".to_string(), "name owners".to_string()), ("Slack".to_string(), "skip".to_string())];
        let note = build_call_note(&meeting, &lines, &rules).unwrap();
        let prompt = note.prompt();
        assert!(note.context.starts_with("Call: Zoom"), "{prompt}");
        assert_eq!(note.records, "[2026-12-24T10:00:00.000Z] Asha: ship friday\n[2026-12-24T10:00:00.000Z] Unknown speaker: ok");
        assert!(prompt.contains("For Zoom calls: name owners"), "{prompt}");
        assert!(!prompt.contains("skip"), "{prompt}");
        assert!(prompt.contains("## Action items"), "{prompt}");
    }

    #[test]
    fn a_call_where_nobody_spoke_gives_no_prompt() {
        let meeting = call(7, "2026-12-24T10:00:00.000Z", Some("2026-12-24T10:30:00.000Z"));
        assert!(build_call_note(&meeting, &[], &[]).is_none());
        assert!(build_call_note(&meeting, &[line(None, " \n ")], &[]).is_none());
    }

    #[test]
    fn a_long_call_preserves_its_title_and_final_reversal() {
        let mut meeting = call(7, "2026-12-24T10:00:00.000Z", Some("2026-12-24T10:30:00.000Z"));
        meeting.title = Some("Release review".into());
        let transcript = format!("{}\nThe release is postponed pending validation.", "earlier discussion ".repeat(15_000));
        let note = build_call_note(&meeting, &[line(None, &transcript)], &[]).unwrap();
        assert!(note.context.contains("Title: Release review"));
        assert!(note.records.ends_with("The release is postponed pending validation."));
        assert!(note.records.contains(&transcript));
    }

    #[test]
    fn only_recent_ended_calls_without_a_summary_are_owed() {
        let now = DateTime::parse_from_rfc3339("2026-12-24T12:00:00.000Z").unwrap().timestamp_millis();
        let calls = [
            call(1, "2026-12-24T10:00:00.000Z", Some("2026-12-24T11:00:00.000Z")),
            call(2, "2026-12-24T10:00:00.000Z", None),
            call(3, "2026-12-22T10:00:00.000Z", Some("2026-12-22T11:00:00.000Z")),
            call(4, "2026-12-24T09:00:00.000Z", Some("2026-12-24T09:30:00.000Z")),
        ];
        let done = summary_path(Path::new("/d"), &calls[3]);
        let owed: Vec<i64> = owed_calls(&calls, now, Path::new("/d"), |p| p == done).iter().map(|m| m.id).collect();
        assert_eq!(owed, vec![1]);
    }
}
