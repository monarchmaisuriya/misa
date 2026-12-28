//! Runs each enabled job when the local clock passes its time.
//!
//! Each job keeps `<jobs dir>/<name>/progress.json`: the day misa first saw
//! the job, the days already done, and failed tries per day. A day is owed
//! when it is one of the last 7 days, on or after the first day seen, its
//! time has passed, and it is not done. So a note missed while the Mac was
//! off or asleep is written later, for its own date, and a restart never
//! writes a day twice. A note deleted after it was written is not written
//! again, and a note already on disk is kept. A day whose time passed while
//! the job was disabled, or while `[notes] runner` was `none`, is not owed:
//! each check that sees the job off moves its first owed day past now. A
//! missed day with nothing
//! recorded is skipped. A failed day is tried at most 3 times, 30 minutes
//! apart, and the count survives a restart. Failures are logged as
//! `job_failed name=<job> reason=<why>`. Every outcome also goes to the
//! `OutcomeReporter` the caller passes in, so the menu bar can show that the
//! last note failed.

use crate::job_file::{ensure_default_jobs, read_jobs, JobFile};
use crate::queue::{Enqueued, NewJob, Queue, RetryPolicy};
use crate::runner::{run_runner, RunnerFault, RunnerPrograms};
use crate::worker::{Handler, JobContext, JobError, KindSpec};
use misa_time::{DateTime, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeDelta};
use futures::future::BoxFuture;
use misa_config::NotesRunner;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tracing::{info, warn};

/// How often the scheduler looks at the clock.
const CHECK_INTERVAL: Duration = Duration::from_secs(30);

/// Days, today included, that a missed note is still written for.
const CATCH_UP_DAYS: i64 = 7;

/// Most tries for one day's note.
const MAX_TRIES: u32 = 3;

/// Least time between two tries for one day's note.
const RETRY_GAP: TimeDelta = TimeDelta::minutes(30);

/// Most characters of records put in one prompt. Keeps the prompt well under
/// the 1 MiB argument limit of macOS, since `opencode` takes it as an argument.
pub const MAX_RECORD_CHARS: usize = 200_000;

pub trait Clock: Send + Sync {
    fn now(&self) -> DateTime<Local>;
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> DateTime<Local> {
        Local::now()
    }
}

/// A day's records as text, oldest first.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DayText {
    pub text: String,
    /// What a reader of the note must know when the day did not fit.
    pub left_out: Option<String>,
}

impl DayText {
    /// `note` with the words about what was left out at its end.
    pub fn say_what_was_left_out(&self, note: String) -> String {
        match &self.left_out {
            Some(said) => format!("{}\n\n_{said}_\n", note.trim_end()),
            None => note,
        }
    }
}

pub trait RecordSource: Send + Sync {
    /// The day in at most `most` characters, taken from across all of it.
    fn day_records(&self, day: NaiveDate, most: usize) -> BoxFuture<'_, anyhow::Result<DayText>>;
}

/// Returns `[notes] runner` as it is now, so a runner chosen while misa runs
/// writes the next note without a restart.
pub type CurrentRunner = Arc<dyn Fn() -> NotesRunner + Send + Sync>;

#[derive(Clone)]
pub struct JobSettings {
    pub data_dir: PathBuf,
    /// `[notes] runner`: used by jobs that name no runner.
    pub current_runner: CurrentRunner,
    pub programs: RunnerPrograms,
    /// For a whole daily note. Other jobs send one request, which gets
    /// `RUNNER_TIMEOUT` at most.
    pub timeout: Duration,
}

impl JobSettings {
    fn jobs_dir(&self) -> PathBuf {
        self.data_dir.join("jobs")
    }

    fn config_runner(&self) -> NotesRunner {
        (self.current_runner)()
    }

    fn runner_for(&self, job: &JobFile) -> NotesRunner {
        job.runner.unwrap_or_else(|| self.config_runner())
    }
}

/// The days whose note is owed, oldest first: the last `CATCH_UP_DAYS` days
/// up to `today`, on or after `first_seen`, not done, whose time has passed.
pub fn days_owed(
    schedule: NaiveTime,
    first_seen: NaiveDate,
    done: &BTreeSet<NaiveDate>,
    today: NaiveDate,
    now: DateTime<Local>,
) -> Vec<NaiveDate> {
    let mut owed = Vec::new();
    let mut day = today - TimeDelta::days(CATCH_UP_DAYS - 1);
    while day <= today {
        let passed = due_at(day, schedule).is_some_and(|at| at <= now);
        if day >= first_seen && !done.contains(&day) && passed {
            owed.push(day);
        }
        day = day.succ_opt().expect("date in range");
    }
    owed
}

/// When `day`'s run is due. A time that a clock change skips that day runs at
/// the first valid minute after it.
fn due_at(day: NaiveDate, schedule: NaiveTime) -> Option<DateTime<Local>> {
    first_valid_instant(day.and_time(schedule), |at| at.and_local_timezone(Local).earliest())
}

/// The first of `start` and the 180 minutes after it that `resolve` accepts.
/// A clock change skips at most a few hours.
fn first_valid_instant<T>(start: NaiveDateTime, resolve: impl Fn(NaiveDateTime) -> Option<T>) -> Option<T> {
    (0..=180).find_map(|minute| resolve(start + TimeDelta::minutes(minute)))
}

/// A job's record of the days it wrote and the tries that failed.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Progress {
    first_seen: NaiveDate,
    done: BTreeSet<NaiveDate>,
    /// Day to (failed tries, Unix seconds of the last one).
    tries: BTreeMap<NaiveDate, (u32, i64)>,
}

const DATE_FORMAT: &str = "%Y-%m-%d";

impl Progress {
    fn new(first_seen: NaiveDate) -> Self {
        Self { first_seen, done: BTreeSet::new(), tries: BTreeMap::new() }
    }

    fn path(jobs_dir: &Path, job: &JobFile) -> PathBuf {
        jobs_dir.join(&job.name).join("progress.json")
    }

    /// `None` when the job has no progress file yet.
    fn load(path: &Path) -> Result<Option<Self>, String> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("reading {}: {e}", path.display())),
        };
        Self::parse(&text).map(Some).map_err(|why| format!("{} is not valid: {why}", path.display()))
    }

    fn parse(text: &str) -> Result<Self, String> {
        let value: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
        let date = |v: &serde_json::Value| {
            v.as_str()
                .and_then(|s| NaiveDate::parse_from_str(s, DATE_FORMAT).ok())
                .ok_or_else(|| format!("{v} is not a YYYY-MM-DD date"))
        };
        let mut progress = Self::new(date(&value["first_seen"])?);
        for day in value["done"].as_array().ok_or("done is not a list")? {
            progress.done.insert(date(day)?);
        }
        for (day, tries) in value["tries"].as_object().ok_or("tries is not a map")? {
            let day = date(&serde_json::Value::String(day.clone()))?;
            let count = tries["count"].as_u64().ok_or("a try count is missing")?;
            let last = tries["last"].as_i64().ok_or("a last try time is missing")?;
            progress.tries.insert(day, (u32::try_from(count).unwrap_or(u32::MAX), last));
        }
        Ok(progress)
    }

    fn to_json(&self) -> String {
        let text = |day: &NaiveDate| day.format(DATE_FORMAT).to_string();
        let tries: serde_json::Map<String, serde_json::Value> = self
            .tries
            .iter()
            .map(|(day, (count, last))| (text(day), serde_json::json!({ "count": count, "last": last })))
            .collect();
        let value = serde_json::json!({
            "first_seen": text(&self.first_seen),
            "done": self.done.iter().map(text).collect::<Vec<_>>(),
            "tries": tries,
        });
        serde_json::to_string_pretty(&value).expect("progress is plain JSON")
    }

    /// Drops days too old to be owed again.
    fn forget_before(&mut self, oldest: NaiveDate) {
        self.done.retain(|day| *day >= oldest);
        self.tries.retain(|day, _| *day >= oldest);
    }

    /// Whether `day` may be tried at `now`: under `MAX_TRIES` failed tries,
    /// the last one at least `RETRY_GAP` ago.
    fn may_try(&self, day: NaiveDate, now: DateTime<Local>) -> bool {
        match self.tries.get(&day) {
            None => true,
            Some((count, last)) => *count < MAX_TRIES && now.timestamp() - last >= RETRY_GAP.num_seconds(),
        }
    }
}

/// Writes `text` to `path` through a temporary file, so a crash never leaves
/// half a file at `path`.
fn write_whole(path: &Path, text: &str) -> Result<(), String> {
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".tmp");
    let temporary = PathBuf::from(temporary);
    std::fs::write(&temporary, text).map_err(|e| format!("writing {}: {e}", temporary.display()))?;
    std::fs::rename(&temporary, path).map_err(|e| format!("moving {} into place: {e}", path.display()))
}

fn note_path(settings: &JobSettings, job: &JobFile, day: NaiveDate) -> PathBuf {
    settings
        .data_dir
        .join("notes")
        .join(&job.output)
        .join(format!("{}.md", day.format(DATE_FORMAT)))
}

/// Runs one job for `day` and returns the note it wrote. With
/// `skip_if_empty`, a day with nothing recorded starts no runner and gives
/// `None`.
pub async fn run_job(
    job: &JobFile,
    settings: &JobSettings,
    records: &dyn RecordSource,
    day: NaiveDate,
    skip_if_empty: bool,
) -> Result<Option<PathBuf>, RunnerFault> {
    let runner = settings.runner_for(job);
    if runner == NotesRunner::None {
        return Err(RunnerFault::setup("no notes runner: choose one in Settings, Notes and memory"));
    }
    let daily = job.name == "daily-note";
    let most = if daily { crate::note::MAX_SOURCE_CHARS } else { MAX_RECORD_CHARS };
    let records = records
        .day_records(day, most)
        .await
        .map_err(|e| format!("reading the day's records: {e}"))?;
    if skip_if_empty && records.text.trim().is_empty() {
        return Ok(None);
    }
    let app_instructions = misa_config::load_user_config(&settings.data_dir).map_err(RunnerFault::setup)?.app_instructions();

    let work_dir = settings.jobs_dir().join(&job.name).join("work");
    std::fs::create_dir_all(&work_dir)
        .map_err(|e| format!("creating {}: {e}", work_dir.display()))?;
    let models = misa_config::load_models_config(&settings.data_dir).map_err(RunnerFault::setup)?;
    let file = misa_config::JobFileModel { runner: job.runner, model: job.model.as_deref() };
    let (runner, model) = misa_config::runner_and_model(misa_config::ModelJob::Notes, &models, settings.config_runner(), file);
    let reply = if daily {
        let instructions = format!("{}\n\n{}", job.prompt, crate::job_file::DAILY_NOTE_QUALITY);
        let note = note_input(day, &instructions, &records.text, &app_instructions);
        crate::note::generate(&note, runner, model.as_deref(), &settings.programs, &work_dir, settings.timeout).await?
    } else {
        // Custom scheduled jobs retain their existing single-request contract.
        let prompt = build_prompt(day, &job.prompt, &records.text, &app_instructions);
        let timeout = one_request_timeout(settings.timeout);
        run_runner(runner, model.as_deref(), &prompt, &settings.programs, &work_dir, timeout).await?
    };
    let reply = records.say_what_was_left_out(reply);

    let note = note_path(settings, job, day);
    std::fs::create_dir_all(note.parent().expect("note has a folder"))
        .map_err(|e| format!("creating the notes folder: {e}"))?;
    misa_db::sealed::write_data_file(&note, reply.as_bytes()).map_err(|e| format!("writing {}: {e}", note.display()))?;
    Ok(Some(note))
}

/// A job other than the daily note sends one request, so it gets no more time
/// than any other single request.
fn one_request_timeout(whole_note: Duration) -> Duration {
    whole_note.min(crate::RUNNER_TIMEOUT)
}

/// Starts with `Date:`, so an agent CLI never reads the prompt as a flag.
fn build_prompt(day: NaiveDate, job_prompt: &str, records: &str, app_instructions: &[(String, String)]) -> String {
    let records = if records.trim().is_empty() {
        "(nothing was recorded)".to_string()
    } else {
        records.to_string()
    };
    let rules: String = app_instructions
        .iter()
        .map(|(app, instructions)| format!("When records come from {app}: {instructions}\n"))
        .collect();
    let rules = if rules.is_empty() { rules } else { format!("\n{rules}") };
    format!(
        "Date: {}\n\n{job_prompt}\n{rules}\n<records>\n{records}\n</records>\n",
        day.format("%Y-%m-%d")
    )
}

fn note_input(day: NaiveDate, instructions: &str, records: &str, app_instructions: &[(String, String)]) -> crate::note::NoteInput {
    let rules = app_instructions.iter().map(|(app, rule)| format!("When records come from {app}: {rule}\n")).collect::<String>();
    crate::note::NoteInput {
        context: format!("Date: {}. Record times are local observations, not proof of time spent.", day.format("%Y-%m-%d")),
        instructions: format!("{instructions}\n{rules}"),
        records: if records.trim().is_empty() { "(nothing was recorded)".into() } else { records.into() },
    }
}

/// The one-line notice for runners that send text off this Mac.
pub fn cloud_notice(runner: NotesRunner) -> Option<String> {
    match runner {
        NotesRunner::Claude | NotesRunner::Codex | NotesRunner::Opencode => Some(format!(
            "notes runner {}: when a note job runs, that day's captured screen text and call transcripts are sent to the {} provider",
            runner.name(),
            runner.name()
        )),
        NotesRunner::None | NotesRunner::Ollama => None,
    }
}

/// How one job ended: the note it wrote, or why it wrote none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobOutcome {
    Done { name: String, note: PathBuf },
    Failed { name: String, reason: String },
}

/// Receives every job outcome, in the order they happen.
pub type OutcomeReporter = Arc<dyn Fn(JobOutcome) + Send + Sync>;

pub struct Scheduler {
    settings: JobSettings,
    clock: Arc<dyn Clock>,
    records: Arc<dyn RecordSource>,
    reported_invalid: HashSet<(String, String)>,
    report: OutcomeReporter,
}

impl Scheduler {
    pub fn new(settings: JobSettings, clock: Arc<dyn Clock>, records: Arc<dyn RecordSource>) -> Self {
        Self {
            settings,
            clock,
            records,
            reported_invalid: HashSet::new(),
            report: Arc::new(|_| {}),
        }
    }

    /// Sends every job outcome to `report` as well as to the log.
    pub fn reporting_to(mut self, report: OutcomeReporter) -> Self {
        self.report = report;
        self
    }

    /// Logs the cloud notice once per cloud runner the enabled jobs use.
    pub fn log_start_notices(&self) {
        let mut runners: Vec<NotesRunner> = Vec::new();
        for job in read_jobs(&self.settings.jobs_dir()).into_iter().flatten() {
            let runner = self.settings.runner_for(&job);
            if job.enabled && !runners.contains(&runner) {
                runners.push(runner);
            }
        }
        for notice in runners.into_iter().filter_map(cloud_notice) {
            warn!("{notice}");
        }
    }

    /// Runs every job for every day it owes, oldest day first. Returns the
    /// notes written.
    pub async fn tick(&mut self) -> Vec<PathBuf> {
        let now = self.clock.now();
        let mut written = Vec::new();
        for job in self.jobs_on(now) {
            for (day, skip_if_empty) in self.owed_days(&job, now) {
                if let Ok(Some(note)) = self.run_day(&job, day, skip_if_empty).await {
                    written.push(note);
                }
            }
        }
        written
    }

    /// Queues one `notes.daily` job per owed day, instead of running it. The
    /// job's handler writes the note; a day already queued or running is
    /// not queued twice. Returns how many jobs were added.
    pub async fn enqueue_owed(&mut self, queue: &Queue) -> usize {
        let now = self.clock.now();
        let mut added = 0;
        for job in self.jobs_on(now) {
            for (day, skip_if_empty) in self.owed_days(&job, now) {
                let day_text = day.format(DATE_FORMAT).to_string();
                let new = NewJob {
                    kind: NOTES_JOB_KIND.into(),
                    payload: serde_json::json!({
                        "job": job.name,
                        "day": day_text,
                        "skip_if_empty": skip_if_empty,
                    }),
                    max_attempts: 1,
                    dedupe_key: Some(format!("{}/{}", job.name, day_text)),
                    run_after_ms: crate::worker::now_ms(),
                };
                match queue.enqueue(&new, crate::worker::now_ms()).await {
                    Ok(Enqueued::Added(_)) => added += 1,
                    Ok(Enqueued::AlreadyQueued(_)) => {}
                    Err(e) => warn!("job_failed name={} reason=could not queue the note for {day_text}: {e:#}", job.name),
                }
            }
        }
        added
    }

    /// The jobs that write notes at `now`. Writes the default job when notes
    /// are on, reports invalid job files once, and moves each off job's first
    /// owed day past `now`.
    fn jobs_on(&mut self, now: DateTime<Local>) -> Vec<JobFile> {
        if self.settings.config_runner() != NotesRunner::None {
            if let Err(e) = ensure_default_jobs(&self.settings.jobs_dir()) {
                self.report_invalid("daily-note".into(), format!("could not write the default job.md: {e}"));
            }
        }
        let mut on = Vec::new();
        for job in read_jobs(&self.settings.jobs_dir()) {
            match job {
                Ok(job) if self.is_on(&job) => on.push(job),
                Ok(job) => self.owe_nothing_until_after(&job, now),
                Err((name, reason)) => self.report_invalid(name, format!("invalid job.md: {reason}")),
            }
        }
        on
    }

    /// Whether `job` writes notes now: enabled, with notes on and a runner.
    fn is_on(&self, job: &JobFile) -> bool {
        job.enabled
            && self.settings.config_runner() != NotesRunner::None
            && self.settings.runner_for(job) != NotesRunner::None
    }

    /// The job is off at `now`: no day whose time has passed by `now` is
    /// owed later, so turning it on never writes the days it was off.
    fn owe_nothing_until_after(&mut self, job: &JobFile, now: DateTime<Local>) {
        let path = Progress::path(&self.settings.jobs_dir(), job);
        let today = now.date_naive();
        let first_owed = if due_at(today, job.schedule).is_some_and(|at| at <= now) {
            today.succ_opt().expect("date in range")
        } else {
            today
        };
        let mut progress = match Progress::load(&path) {
            Ok(Some(progress)) => progress,
            Ok(None) => Progress::new(first_owed),
            Err(reason) => {
                self.report_invalid(job.name.clone(), reason);
                return;
            }
        };
        if progress.first_seen >= first_owed && path.exists() {
            return;
        }
        progress.first_seen = progress.first_seen.max(first_owed);
        if let Err(reason) = write_whole(&path, &progress.to_json()) {
            self.report_invalid(job.name.clone(), reason);
        }
    }

    /// Logs and reports a problem that stops a job, once per problem.
    fn report_invalid(&mut self, name: String, reason: String) {
        if self.reported_invalid.insert((name.clone(), reason.clone())) {
            warn!("job_failed name={name} reason={reason}");
            (self.report)(JobOutcome::Failed { name, reason });
        }
    }

    /// The days `job` owes at `now` that may be tried, oldest first, each
    /// with whether a day with nothing recorded is skipped. Marks days whose
    /// note is already on disk as done.
    fn owed_days(&mut self, job: &JobFile, now: DateTime<Local>) -> Vec<(NaiveDate, bool)> {
        let today = now.date_naive();
        let path = Progress::path(&self.settings.jobs_dir(), job);
        let mut progress = match Progress::load(&path) {
            Ok(Some(progress)) => progress,
            Ok(None) => Progress::new(today),
            Err(reason) => {
                self.report_invalid(job.name.clone(), reason);
                return Vec::new();
            }
        };
        let before = progress.clone();
        let mut owed = Vec::new();
        for day in days_owed(job.schedule, progress.first_seen, &progress.done, today, now) {
            if !progress.may_try(day, now) {
                continue;
            }
            if note_path(&self.settings, job, day).exists() {
                progress.done.insert(day);
                continue;
            }
            owed.push((day, day < today));
        }
        progress.forget_before(today - TimeDelta::days(CATCH_UP_DAYS - 1));
        if progress != before || !path.exists() {
            if let Err(reason) = write_whole(&path, &progress.to_json()) {
                self.report_invalid(job.name.clone(), reason);
            }
        }
        owed
    }

    /// Writes `job`'s note for `day` and records the outcome in its progress.
    /// A note already on disk is kept and the day marked done, so a day run
    /// twice (after a crash) still writes its note once.
    async fn run_day(&mut self, job: &JobFile, day: NaiveDate, skip_if_empty: bool) -> Result<Option<PathBuf>, String> {
        let path = Progress::path(&self.settings.jobs_dir(), job);
        let already = note_path(&self.settings, job, day).exists();
        let outcome = if already {
            Ok(None)
        } else {
            run_job(job, &self.settings, self.records.as_ref(), day, skip_if_empty).await
        };
        let now = self.clock.now();
        let mut progress = match Progress::load(&path) {
            Ok(Some(progress)) => progress,
            Ok(None) => Progress::new(day),
            Err(reason) => {
                self.report_invalid(job.name.clone(), reason.clone());
                return Err(reason);
            }
        };
        match &outcome {
            Ok(Some(note)) => {
                info!("job_done name={} note={}", job.name, note.display());
                (self.report)(JobOutcome::Done { name: job.name.clone(), note: note.clone() });
                progress.done.insert(day);
                progress.tries.remove(&day);
            }
            Ok(None) => {
                if !already {
                    info!("job_skipped name={} day={} reason=nothing was recorded", job.name, day.format(DATE_FORMAT));
                }
                progress.done.insert(day);
                progress.tries.remove(&day);
            }
            Err(fault) => {
                warn!("job_failed name={} reason={fault}", job.name);
                (self.report)(JobOutcome::Failed { name: job.name.clone(), reason: fault.message.clone() });
                // A setup fault uses up the day's tries: another try cannot
                // fix it, and the jobs list offers Retry after the change.
                let tries = progress.tries.entry(day).or_insert((0, 0));
                *tries = (if fault.setup { MAX_TRIES } else { tries.0 + 1 }, now.timestamp());
            }
        }
        if let Err(reason) = write_whole(&path, &progress.to_json()) {
            self.report_invalid(job.name.clone(), reason);
        }
        outcome.map_err(String::from)
    }

    /// Runs one queued `notes.daily` job. A job whose `job.md` is gone, or
    /// that was turned off after it was queued, writes nothing.
    async fn run_queued(&mut self, payload: &serde_json::Value) -> Result<Option<PathBuf>, String> {
        let name = payload["job"].as_str().ok_or("the job has no name")?;
        let day = payload["day"]
            .as_str()
            .and_then(|d| NaiveDate::parse_from_str(d, DATE_FORMAT).ok())
            .ok_or("the job has no valid day")?;
        let skip_if_empty = payload["skip_if_empty"].as_bool().unwrap_or(false);
        let job = read_jobs(&self.settings.jobs_dir())
            .into_iter()
            .flatten()
            .find(|job| job.name == name);
        match job {
            Some(job) if self.is_on(&job) => self.run_day(&job, day, skip_if_empty).await,
            _ => {
                info!("job_skipped name={name} day={} reason=the job is gone or off", day.format(DATE_FORMAT));
                Ok(None)
            }
        }
    }
}

/// The job kind that writes one day's note.
pub const NOTES_JOB_KIND: &str = "notes.daily";

/// The `notes.daily` kind and its handler. The handler shares `scheduler`
/// with the loop that queues days, so each job's `progress.json` has one
/// writer at a time.
pub fn notes_job(scheduler: Arc<tokio::sync::Mutex<Scheduler>>) -> (KindSpec, impl Handler) {
    let spec = KindSpec { retry: RetryPolicy::ONCE, ..KindSpec::new(NOTES_JOB_KIND) };
    let handler = move |mut ctx: JobContext, payload: serde_json::Value| {
        let scheduler = scheduler.clone();
        async move {
            // Stopping drops the run: the runner process is killed on drop and
            // the note is written by rename, so no half note is left, and the
            // worker hands the job back for the next start.
            tokio::select! {
                done = async { scheduler.lock().await.run_queued(&payload).await } => match done {
                    Ok(note) => Ok(note.map(|n| serde_json::json!({ "note": n.display().to_string() }))),
                    Err(reason) => Err(JobError::permanent(reason)),
                },
                _ = ctx.stop.wait_for(|stop| *stop) => Err(JobError::retry("stopped before the note was written")),
            }
        }
    };
    (spec, handler)
}

/// The note scheduler, ready to queue owed days. `notes_job` turns its
/// `scheduler` into the handler that writes the notes.
pub struct NoteJobs {
    pub scheduler: Arc<tokio::sync::Mutex<Scheduler>>,
    notes_on: bool,
}

/// Sets up the note scheduler. When notes are on, writes the default
/// daily-note job if missing and logs the start notices. Every job outcome
/// goes to `report`.
pub fn prepare(settings: JobSettings, records: Arc<dyn RecordSource>, report: OutcomeReporter) -> NoteJobs {
    let notes_on = settings.config_runner() != NotesRunner::None;
    if notes_on {
        if let Err(e) = ensure_default_jobs(&settings.jobs_dir()) {
            let reason = format!("could not write the default job.md: {e}");
            warn!("job_failed name=daily-note reason={reason}");
            report(JobOutcome::Failed { name: "daily-note".into(), reason });
        }
    }
    let scheduler = Scheduler::new(settings, Arc::new(SystemClock), records).reporting_to(report);
    if notes_on {
        scheduler.log_start_notices();
        info!("note jobs: checking {} every {}s", scheduler.settings.jobs_dir().display(), CHECK_INTERVAL.as_secs());
    }
    NoteJobs { scheduler: Arc::new(tokio::sync::Mutex::new(scheduler)), notes_on }
}

impl NoteJobs {
    /// Queues owed days on `queue` every `CHECK_INTERVAL`, until the future
    /// is dropped. While `[notes] runner` is `none` it queues nothing: it
    /// only keeps each job's first owed day past now, so notes turned on
    /// later don't make up the days they were off.
    pub async fn queue_owed_days(&self, queue: &Queue) {
        if self.notes_on {
            tokio::time::sleep(CHECK_INTERVAL).await;
        }
        loop {
            self.scheduler.lock().await.enqueue_owed(queue).await;
            tokio::time::sleep(CHECK_INTERVAL).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::job_file::DAILY_NOTE_JOB;
    use crate::runner::tests::{all_fake, fake_ollama, fake_runner, recorded_argv, write_script};
    use misa_time::TimeZone;
    use std::collections::BTreeSet;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    struct FakeClock(Mutex<DateTime<Local>>);

    impl FakeClock {
        fn at(text: &str) -> Arc<Self> {
            Arc::new(Self(Mutex::new(local(text))))
        }
        fn set(&self, text: &str) {
            *self.0.lock().unwrap() = local(text);
        }
    }

    impl Clock for FakeClock {
        fn now(&self) -> DateTime<Local> {
            *self.0.lock().unwrap()
        }
    }

    fn local(text: &str) -> DateTime<Local> {
        let naive = misa_time::NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M").unwrap();
        Local.from_local_datetime(&naive).earliest().unwrap()
    }

    /// Fixture records; remembers which days were asked for.
    struct FixtureRecords(Mutex<Vec<NaiveDate>>);

    impl RecordSource for FixtureRecords {
        fn day_records(&self, day: NaiveDate, _most: usize) -> BoxFuture<'_, anyhow::Result<DayText>> {
            self.0.lock().unwrap().push(day);
            Box::pin(async {
                Ok(DayText { text: "2026-12-21 09:15:00  Terminal - deploy.sh\n    deploy failed: exit code 1\n".into(), left_out: None })
            })
        }
    }

    fn settings(data_dir: &Path, runner: NotesRunner, programs: RunnerPrograms) -> JobSettings {
        JobSettings {
            data_dir: data_dir.to_path_buf(),
            current_runner: Arc::new(move || runner),
            programs,
            timeout: Duration::from_secs(10),
        }
    }

    fn fixture_records() -> Arc<FixtureRecords> {
        Arc::new(FixtureRecords(Mutex::new(Vec::new())))
    }

    /// Captures log lines written while `f` runs on this thread.
    fn capture_logs<T>(f: impl FnOnce() -> T) -> (T, String) {
        #[derive(Clone, Default)]
        struct Buffer(Arc<Mutex<Vec<u8>>>);
        impl std::io::Write for Buffer {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let buffer = Buffer::default();
        let writer = buffer.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(move || writer.clone())
            .with_ansi(false)
            .finish();
        let out = tracing::subscriber::with_default(subscriber, f);
        let text = String::from_utf8(buffer.0.lock().unwrap().clone()).unwrap();
        (out, text)
    }

    fn block_on<F: std::future::Future>(f: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(f)
    }

    fn write_job(data_dir: &Path, name: &str, text: &str) {
        let dir = data_dir.join("jobs").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("job.md"), text).unwrap();
    }

    fn date(text: &str) -> NaiveDate {
        NaiveDate::parse_from_str(text, "%Y-%m-%d").unwrap()
    }

    /// Records with nothing in them.
    struct EmptyRecords;

    impl RecordSource for EmptyRecords {
        fn day_records(&self, _day: NaiveDate, _most: usize) -> BoxFuture<'_, anyhow::Result<DayText>> {
            Box::pin(async { Ok(DayText::default()) })
        }
    }

    #[test]
    fn the_days_owed_are_the_last_week_since_first_seen_whose_time_passed() {
        let six_pm = misa_time::NaiveTime::from_hms_opt(18, 0, 0).unwrap();
        let none = BTreeSet::new();
        let owed = |first: &str, done: &BTreeSet<NaiveDate>, now: &str| {
            let now = local(now);
            days_owed(six_pm, date(first), done, now.date_naive(), now)
        };
        assert!(owed("2026-12-21", &none, "2026-12-21 17:59").is_empty());
        assert_eq!(owed("2026-12-21", &none, "2026-12-21 18:00"), vec![date("2026-12-21")]);
        assert_eq!(
            owed("2026-12-20", &none, "2026-12-22 09:00"),
            vec![date("2026-12-20"), date("2026-12-21")],
            "oldest first, today not yet due"
        );
        assert!(owed("2026-12-22", &none, "2026-12-22 09:00").is_empty(), "no day before first seen");
        let done = BTreeSet::from([date("2026-12-20")]);
        assert_eq!(owed("2026-12-20", &done, "2026-12-22 09:00"), vec![date("2026-12-21")]);
        let week = owed("2026-11-01", &none, "2026-12-22 18:00");
        assert_eq!(week.first(), Some(&date("2026-12-16")), "only the last 7 days");
        assert_eq!(week.len(), 7);
    }

    #[test]
    fn a_time_lost_to_a_clock_change_runs_at_the_first_valid_minute_after_it() {
        let start = misa_time::NaiveDateTime::parse_from_str("2027-03-28 02:30", "%Y-%m-%d %H:%M").unwrap();
        let skips_two_am = |at: misa_time::NaiveDateTime| {
            let hour = at.format("%H").to_string();
            (hour != "02").then_some(at)
        };
        let found = first_valid_instant(start, skips_two_am).unwrap();
        assert_eq!(found.format("%Y-%m-%d %H:%M").to_string(), "2027-03-28 03:00");
    }

    #[test]
    fn a_daily_note_is_sealed_when_a_data_key_is_set() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "scheduler::tests::sealed_note_in_this_process", "--ignored", "--nocapture"])
            .status()
            .unwrap();
        assert!(status.success(), "the sealed note check failed in its own process");
    }

    #[test]
    #[ignore = "sets a process-wide data key; run by a_daily_note_is_sealed_when_a_data_key_is_set"]
    fn sealed_note_in_this_process() {
        assert!(misa_db::set_data_key([6u8; 32]));
        let data = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let fake = fake_runner(bin.path(), "## Summary\nFixed the deploy.");
        ensure_default_jobs(&data.path().join("jobs")).unwrap();
        let clock = FakeClock::at("2026-12-21 18:00");
        let mut scheduler =
            Scheduler::new(settings(data.path(), NotesRunner::Claude, all_fake(&fake)), clock, fixture_records());

        let note = data.path().join("notes/daily/2026-12-21.md");
        assert_eq!(block_on(scheduler.tick()), vec![note.clone()]);
        assert!(misa_db::sealed::is_sealed(&std::fs::read(&note).unwrap()), "the note is sealed on disk");
        assert_eq!(misa_db::sealed::read_data_text(&note).unwrap(), "## Summary\nFixed the deploy.");
    }

    #[test]
    fn the_daily_note_is_written_at_six_pm_from_the_days_records() {
        let data = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let fake = fake_runner(bin.path(), "## Summary\nFixed the deploy.");
        ensure_default_jobs(&data.path().join("jobs")).unwrap();
        let clock = FakeClock::at("2026-12-21 17:59");
        let records = fixture_records();
        let mut scheduler = Scheduler::new(
            settings(data.path(), NotesRunner::Claude, all_fake(&fake)),
            clock.clone(),
            records.clone(),
        );

        assert!(block_on(scheduler.tick()).is_empty());
        assert!(!bin.path().join("argv").exists(), "a runner started before 18:00");

        clock.set("2026-12-21 18:00");
        let written = block_on(scheduler.tick());
        let note = data.path().join("notes/daily/2026-12-21.md");
        assert_eq!(written, vec![note.clone()]);
        assert_eq!(std::fs::read_to_string(&note).unwrap(), "## Summary\nFixed the deploy.");
        assert_eq!(*records.0.lock().unwrap(), vec![NaiveDate::from_ymd_opt(2026, 12, 21).unwrap()]);

        let prompt = std::fs::read_to_string(bin.path().join("stdin")).unwrap();
        assert!(prompt.contains("Date: 2026-12-21.") && prompt.contains("Write my daily note"), "{prompt}");
        assert!(prompt.contains(crate::job_file::DAILY_NOTE_QUALITY), "existing default jobs must receive quality instructions");
        assert!(prompt.contains("<records>\n2026-12-21 09:15:00  Terminal - deploy.sh"), "{prompt}");
        assert_eq!(recorded_argv(bin.path())[0], "-p");

        clock.set("2026-12-21 18:30");
        assert!(block_on(scheduler.tick()).is_empty(), "the job ran twice");
    }

    #[test]
    fn an_ollama_model_line_is_not_passed_to_an_agent_cli_but_a_model_chosen_for_it_is() {
        let data = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let fake = fake_runner(bin.path(), "note");
        write_job(data.path(), "daily-note", &DAILY_NOTE_JOB.replace("# model: llama3.2", "model: llama3.2"));
        let clock = FakeClock::at("2026-12-21 18:01");
        let mut scheduler =
            Scheduler::new(settings(data.path(), NotesRunner::Claude, all_fake(&fake)), clock.clone(), fixture_records());
        assert_eq!(block_on(scheduler.tick()).len(), 1);
        let argv = recorded_argv(bin.path());
        assert!(!argv.iter().any(|a| a == "--model" || a == "llama3.2"), "{argv:?}");

        let sonnet = misa_config::ModelChoice { runner: Some(NotesRunner::Claude), model: Some("sonnet".into()) };
        misa_config::save_model_choice(data.path(), misa_config::ModelJob::Notes, &sonnet).unwrap();
        clock.set("2026-12-22 18:01");
        assert_eq!(block_on(scheduler.tick()).len(), 1);
        let argv = recorded_argv(bin.path());
        assert!(argv.windows(2).any(|w| w == ["--model", "sonnet"]), "{argv:?}");
    }

    #[test]
    fn the_ollama_daily_note_calls_only_127_0_0_1() {
        let data = tempfile::tempdir().unwrap();
        write_job(
            data.path(),
            "daily-note",
            &DAILY_NOTE_JOB.replace("# model: llama3.2", "model: llama3.2"),
        );
        let clock = FakeClock::at("2026-12-21 17:59");
        block_on(async {
            let (port, server) = fake_ollama("local summary").await;
            let programs = RunnerPrograms { ollama_port: port, ..RunnerPrograms::default() };
            let mut scheduler = Scheduler::new(settings(data.path(), NotesRunner::Ollama, programs), clock.clone(), fixture_records());
            clock.set("2026-12-21 18:01");
            assert_eq!(scheduler.tick().await.len(), 1);
            assert!(server.await.unwrap().contains(&format!("host: 127.0.0.1:{port}")));
        });
        let note = std::fs::read_to_string(data.path().join("notes/daily/2026-12-21.md")).unwrap();
        assert_eq!(note, "local summary");
    }

    /// A runner that fails and counts its runs in `<dir>/count`.
    fn counting_failure(dir: &Path) -> PathBuf {
        let count = dir.join("count");
        write_script(dir, "failing", &format!("#!/bin/sh\necho run >> '{}'\nexit 3\n", count.display()))
    }

    fn runs(dir: &Path) -> usize {
        std::fs::read_to_string(dir.join("count")).map(|text| text.lines().count()).unwrap_or(0)
    }

    async fn memory_queue() -> Queue {
        let db = misa_db::DatabaseManager::new("sqlite::memory:", Default::default()).await.unwrap();
        Queue::new(Arc::new(db))
    }

    /// Counts its runs in `<dir>/count` and replies "note".
    fn counting_success(dir: &Path) -> PathBuf {
        let count = dir.join("count");
        write_script(
            dir,
            "succeeding",
            &format!(
                "#!/bin/sh\necho run >> '{}'\nout=''\nprev=''\n\
                 for a in \"$@\"; do [ \"$prev\" = '-o' ] && out=\"$a\"; prev=\"$a\"; done\n\
                 [ -n \"$out\" ] && printf note > \"$out\"\nprintf note\n",
                count.display()
            ),
        )
    }

    /// Runs the job worker with the notes handler until no job is queued or
    /// running.
    async fn work_off(queue: &Queue, scheduler: Arc<tokio::sync::Mutex<Scheduler>>) {
        let mut worker = crate::worker::Worker::new(queue.clone(), crate::worker::WorkerTiming::default());
        let (spec, handler) = notes_job(scheduler);
        worker.register(spec, handler).unwrap();
        let (stop, stopped) = tokio::sync::watch::channel(false);
        let running = tokio::spawn(worker.run(stopped));
        for _ in 0..500 {
            let rows = queue.list(None, 100).await.unwrap();
            if rows.iter().all(|r| !matches!(r.state, crate::queue::JobState::Queued | crate::queue::JobState::Running)) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        stop.send(true).unwrap();
        running.await.unwrap().unwrap();
    }

    #[test]
    fn an_owed_day_is_queued_once_and_its_note_written_by_the_job_worker() {
        let data = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let program = counting_success(bin.path());
        ensure_default_jobs(&data.path().join("jobs")).unwrap();
        let clock = FakeClock::at("2026-12-21 18:00");
        let scheduler = Arc::new(tokio::sync::Mutex::new(Scheduler::new(
            settings(data.path(), NotesRunner::Claude, all_fake(&program)),
            clock.clone(),
            fixture_records(),
        )));
        block_on(async {
            let queue = memory_queue().await;
            assert_eq!(scheduler.lock().await.enqueue_owed(&queue).await, 1);
            assert_eq!(scheduler.lock().await.enqueue_owed(&queue).await, 0, "a queued day was queued again");
            work_off(&queue, scheduler.clone()).await;
            assert_eq!(scheduler.lock().await.enqueue_owed(&queue).await, 0, "a written day was queued again");
            let rows = queue.list(None, 10).await.unwrap();
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].state, crate::queue::JobState::Succeeded);
        });
        assert_eq!(std::fs::read_to_string(data.path().join("notes/daily/2026-12-21.md")).unwrap(), "note");
        assert_eq!(runs(bin.path()), 1);
    }

    #[test]
    fn the_notes_handler_stops_when_asked_and_asks_for_a_retry() {
        let data = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let program = counting_success(bin.path());
        let scheduler = Arc::new(tokio::sync::Mutex::new(Scheduler::new(
            settings(data.path(), NotesRunner::Claude, all_fake(&program)),
            FakeClock::at("2026-12-21 18:00"),
            fixture_records(),
        )));
        block_on(async {
            // The scheduler is busy, so the handler is still waiting when the stop comes.
            let busy = scheduler.clone().lock_owned().await;
            let (_spec, handler) = notes_job(scheduler.clone());
            let (stop, stop_rx) = tokio::sync::watch::channel(false);
            let ctx = JobContext { id: 1, attempt: 1, stop: stop_rx };
            let run = handler.run(ctx, serde_json::json!({ "day": "2026-12-21" }));
            stop.send(true).unwrap();
            let ended = tokio::time::timeout(Duration::from_secs(2), run).await;
            drop(busy);
            let err = ended.expect("the handler ignored the stop").unwrap_err();
            assert!(!err.permanent, "a stopped note must be retried, not failed for good");
        });
        assert_eq!(runs(bin.path()), 0);
    }

    #[test]
    fn a_failed_queued_day_is_not_queued_again_before_thirty_minutes() {
        let data = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let failing = counting_failure(bin.path());
        ensure_default_jobs(&data.path().join("jobs")).unwrap();
        let clock = FakeClock::at("2026-12-21 18:00");
        let scheduler = Arc::new(tokio::sync::Mutex::new(Scheduler::new(
            settings(data.path(), NotesRunner::Codex, all_fake(&failing)),
            clock.clone(),
            fixture_records(),
        )));
        block_on(async {
            let queue = memory_queue().await;
            assert_eq!(scheduler.lock().await.enqueue_owed(&queue).await, 1);
            work_off(&queue, scheduler.clone()).await;
            let rows = queue.list(Some(crate::queue::JobState::Failed), 10).await.unwrap();
            assert_eq!(rows.len(), 1, "the failed note is not listed as a failed job");
            assert!(rows[0].last_error.as_deref().unwrap_or("").contains("codex exited with"), "{:?}", rows[0].last_error);
            clock.set("2026-12-21 18:29");
            assert_eq!(scheduler.lock().await.enqueue_owed(&queue).await, 0, "queued again before 30 minutes");
            clock.set("2026-12-21 18:30");
            assert_eq!(scheduler.lock().await.enqueue_owed(&queue).await, 1);
        });
        assert_eq!(runs(bin.path()), 1);
    }

    #[test]
    fn a_note_job_killed_mid_run_writes_its_note_once_after_a_restart() {
        let data = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let program = counting_success(bin.path());
        ensure_default_jobs(&data.path().join("jobs")).unwrap();
        let clock = FakeClock::at("2026-12-21 18:00");
        let config = settings(data.path(), NotesRunner::Claude, all_fake(&program));
        block_on(async {
            let queue = memory_queue().await;
            let before = Arc::new(tokio::sync::Mutex::new(Scheduler::new(config.clone(), clock.clone(), fixture_records())));
            assert_eq!(before.lock().await.enqueue_owed(&queue).await, 1);
            // The worker claims the job, then Misa is killed: nothing finishes it.
            let claimed = queue.claim(NOTES_JOB_KIND, 1, Duration::from_millis(1), crate::worker::now_ms()).await.unwrap();
            assert!(claimed.is_some());
            tokio::time::sleep(Duration::from_millis(5)).await;

            let restarted = Arc::new(tokio::sync::Mutex::new(Scheduler::new(config.clone(), clock.clone(), fixture_records())));
            queue.recover_expired(crate::worker::now_ms(), &[]).await.unwrap();
            assert_eq!(restarted.lock().await.enqueue_owed(&queue).await, 1, "the day was not queued again after the crash");
            work_off(&queue, restarted.clone()).await;
            assert_eq!(restarted.lock().await.enqueue_owed(&queue).await, 0);
        });
        assert_eq!(std::fs::read_to_string(data.path().join("notes/daily/2026-12-21.md")).unwrap(), "note");
        assert_eq!(runs(bin.path()), 1, "the note was written more than once");
    }

    #[test]
    fn a_note_written_just_before_a_crash_is_kept_and_not_written_again() {
        let data = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let program = counting_success(bin.path());
        ensure_default_jobs(&data.path().join("jobs")).unwrap();
        let clock = FakeClock::at("2026-12-21 18:00");
        let scheduler = Arc::new(tokio::sync::Mutex::new(Scheduler::new(
            settings(data.path(), NotesRunner::Claude, all_fake(&program)),
            clock.clone(),
            fixture_records(),
        )));
        block_on(async {
            let queue = memory_queue().await;
            assert_eq!(scheduler.lock().await.enqueue_owed(&queue).await, 1);
            // Killed after the note reached disk but before progress.json was updated.
            std::fs::create_dir_all(data.path().join("notes/daily")).unwrap();
            std::fs::write(data.path().join("notes/daily/2026-12-21.md"), "first").unwrap();
            work_off(&queue, scheduler.clone()).await;
            assert_eq!(scheduler.lock().await.enqueue_owed(&queue).await, 0);
        });
        assert_eq!(std::fs::read_to_string(data.path().join("notes/daily/2026-12-21.md")).unwrap(), "first");
        assert_eq!(runs(bin.path()), 0, "the runner ran for a day whose note was on disk");
    }

    #[test]
    fn a_failed_note_is_tried_three_times_thirty_minutes_apart_even_across_a_restart() {
        let data = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let failing = counting_failure(bin.path());
        ensure_default_jobs(&data.path().join("jobs")).unwrap();
        let clock = FakeClock::at("2026-12-21 17:59");
        let config = settings(data.path(), NotesRunner::Codex, all_fake(&failing));
        let mut scheduler = Scheduler::new(config.clone(), clock.clone(), fixture_records());

        clock.set("2026-12-21 18:00");
        let (written, logs) = capture_logs(|| block_on(scheduler.tick()));
        assert!(written.is_empty());
        assert!(logs.contains("job_failed name=daily-note reason=codex exited with"), "{logs}");
        assert_eq!(runs(bin.path()), 1);

        clock.set("2026-12-21 18:10");
        block_on(scheduler.tick());
        assert_eq!(runs(bin.path()), 1, "retried before 30 minutes passed");

        clock.set("2026-12-21 18:30");
        block_on(scheduler.tick());
        assert_eq!(runs(bin.path()), 2);

        let mut restarted = Scheduler::new(config, clock.clone(), fixture_records());
        clock.set("2026-12-21 18:45");
        block_on(restarted.tick());
        assert_eq!(runs(bin.path()), 2, "a restart reset the wait");
        clock.set("2026-12-21 19:00");
        block_on(restarted.tick());
        assert_eq!(runs(bin.path()), 3);

        clock.set("2026-12-22 09:00");
        block_on(restarted.tick());
        assert_eq!(runs(bin.path()), 3, "tried more than 3 times");
        assert!(!data.path().join("notes/daily/2026-12-21.md").exists());
    }

    #[test]
    fn a_note_that_fails_on_a_setting_is_tried_once_that_day() {
        let data = tempfile::tempdir().unwrap();
        ensure_default_jobs(&data.path().join("jobs")).unwrap();
        let clock = FakeClock::at("2026-12-21 17:59");
        let missing = PathBuf::from("/nonexistent/misa-test-runner");
        let config = settings(data.path(), NotesRunner::Codex, all_fake(&missing));
        let mut scheduler = Scheduler::new(config, clock.clone(), fixture_records());

        clock.set("2026-12-21 18:00");
        let (_, logs) = capture_logs(|| block_on(scheduler.tick()));
        assert!(logs.contains("job_failed name=daily-note"), "{logs}");
        assert!(logs.contains("Settings, AI models"), "{logs}");

        for later in ["2026-12-21 18:30", "2026-12-21 19:00"] {
            clock.set(later);
            let (_, logs) = capture_logs(|| block_on(scheduler.tick()));
            assert!(!logs.contains("job_failed"), "tried again at {later}: {logs}");
        }
    }

    #[test]
    fn a_note_missed_while_misa_was_off_is_written_for_its_own_day() {
        let data = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let fake = fake_runner(bin.path(), "a note");
        ensure_default_jobs(&data.path().join("jobs")).unwrap();
        let config = settings(data.path(), NotesRunner::Claude, all_fake(&fake));
        let mut first = Scheduler::new(config.clone(), FakeClock::at("2026-12-20 10:00"), fixture_records());
        block_on(first.tick());

        let records = fixture_records();
        let mut later = Scheduler::new(config, FakeClock::at("2026-12-22 09:00"), records.clone());
        let written = block_on(later.tick());
        let notes = data.path().join("notes/daily");
        assert_eq!(written, vec![notes.join("2026-12-20.md"), notes.join("2026-12-21.md")]);
        assert_eq!(*records.0.lock().unwrap(), vec![date("2026-12-20"), date("2026-12-21")]);
        let prompt = std::fs::read_to_string(bin.path().join("stdin")).unwrap();
        assert!(prompt.contains("Date: 2026-12-21."), "{prompt}");
        let leftovers: Vec<_> = std::fs::read_dir(&notes)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| !name.ends_with(".md"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }

    #[test]
    fn days_before_the_job_was_first_seen_are_not_written() {
        let data = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let fake = fake_runner(bin.path(), "a note");
        ensure_default_jobs(&data.path().join("jobs")).unwrap();
        let mut scheduler = Scheduler::new(
            settings(data.path(), NotesRunner::Claude, all_fake(&fake)),
            FakeClock::at("2026-12-22 09:00"),
            fixture_records(),
        );
        assert!(block_on(scheduler.tick()).is_empty());
        assert!(!bin.path().join("argv").exists(), "a runner started");
    }

    #[test]
    fn days_a_disabled_job_missed_are_not_made_up() {
        let data = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let fake = fake_runner(bin.path(), "a note");
        let config = settings(data.path(), NotesRunner::Claude, all_fake(&fake));
        let clock = FakeClock::at("2026-12-19 19:00");
        let mut scheduler = Scheduler::new(config, clock.clone(), fixture_records());
        write_job(data.path(), "daily-note", DAILY_NOTE_JOB);
        assert_eq!(block_on(scheduler.tick()).len(), 1, "the day it was on");
        write_job(data.path(), "daily-note", &DAILY_NOTE_JOB.replace("enabled: true", "enabled: false"));
        clock.set("2026-12-20 09:00");
        block_on(scheduler.tick());
        clock.set("2026-12-21 19:00");
        block_on(scheduler.tick());

        write_job(data.path(), "daily-note", DAILY_NOTE_JOB);
        clock.set("2026-12-22 19:00");
        let note = data.path().join("notes/daily/2026-12-22.md");
        assert_eq!(block_on(scheduler.tick()), vec![note], "only the day it was on");
    }

    #[test]
    fn a_runner_chosen_after_start_writes_the_next_note() {
        let data = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let fake = fake_runner(bin.path(), "a note");
        let chosen = Arc::new(Mutex::new(NotesRunner::None));
        let mut config = settings(data.path(), NotesRunner::None, all_fake(&fake));
        let read = chosen.clone();
        config.current_runner = Arc::new(move || *read.lock().unwrap());
        let clock = FakeClock::at("2026-12-21 17:59");
        let mut scheduler = Scheduler::new(config, clock.clone(), fixture_records());
        assert!(block_on(scheduler.tick()).is_empty());

        *chosen.lock().unwrap() = NotesRunner::Claude;
        clock.set("2026-12-21 18:00");
        let note = data.path().join("notes/daily/2026-12-21.md");
        assert_eq!(block_on(scheduler.tick()), vec![note]);
        assert_eq!(recorded_argv(bin.path())[0], "-p");
    }

    #[test]
    fn days_with_notes_off_are_not_made_up_when_notes_turn_on() {
        let data = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let fake = fake_runner(bin.path(), "a note");
        ensure_default_jobs(&data.path().join("jobs")).unwrap();
        let mut on = Scheduler::new(
            settings(data.path(), NotesRunner::Claude, all_fake(&fake)),
            FakeClock::at("2026-12-19 19:00"),
            fixture_records(),
        );
        assert_eq!(block_on(on.tick()).len(), 1, "the day notes were on");
        let mut off = Scheduler::new(
            settings(data.path(), NotesRunner::None, all_fake(&fake)),
            FakeClock::at("2026-12-20 09:00"),
            fixture_records(),
        );
        assert!(block_on(off.tick()).is_empty());
        let off_clock = FakeClock::at("2026-12-21 19:00");
        let mut off = Scheduler::new(
            settings(data.path(), NotesRunner::None, all_fake(&fake)),
            off_clock,
            fixture_records(),
        );
        assert!(block_on(off.tick()).is_empty());

        let mut on = Scheduler::new(
            settings(data.path(), NotesRunner::Claude, all_fake(&fake)),
            FakeClock::at("2026-12-22 19:00"),
            fixture_records(),
        );
        let note = data.path().join("notes/daily/2026-12-22.md");
        assert_eq!(block_on(on.tick()), vec![note], "only the day notes were on");
    }

    #[test]
    fn a_job_turned_off_before_its_time_is_owed_that_day_when_turned_back_on() {
        let data = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let fake = fake_runner(bin.path(), "a note");
        let config = settings(data.path(), NotesRunner::Claude, all_fake(&fake));
        let clock = FakeClock::at("2026-12-21 19:00");
        let mut scheduler = Scheduler::new(config, clock.clone(), fixture_records());
        write_job(data.path(), "daily-note", DAILY_NOTE_JOB);
        assert_eq!(block_on(scheduler.tick()).len(), 1);
        write_job(data.path(), "daily-note", &DAILY_NOTE_JOB.replace("enabled: true", "enabled: false"));
        clock.set("2026-12-22 09:00");
        block_on(scheduler.tick());

        write_job(data.path(), "daily-note", DAILY_NOTE_JOB);
        clock.set("2026-12-22 18:00");
        let note = data.path().join("notes/daily/2026-12-22.md");
        assert_eq!(block_on(scheduler.tick()), vec![note]);
    }

    #[test]
    fn a_deleted_note_is_not_written_again() {
        let data = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let fake = fake_runner(bin.path(), "a note");
        ensure_default_jobs(&data.path().join("jobs")).unwrap();
        let clock = FakeClock::at("2026-12-21 17:59");
        let config = settings(data.path(), NotesRunner::Claude, all_fake(&fake));
        let mut scheduler = Scheduler::new(config.clone(), clock.clone(), fixture_records());
        clock.set("2026-12-21 18:00");
        let note = data.path().join("notes/daily/2026-12-21.md");
        assert_eq!(block_on(scheduler.tick()), vec![note.clone()]);
        std::fs::remove_file(&note).unwrap();

        clock.set("2026-12-21 18:30");
        assert!(block_on(scheduler.tick()).is_empty(), "the job ran twice");
        let mut restarted = Scheduler::new(config, FakeClock::at("2026-12-22 09:00"), fixture_records());
        assert!(block_on(restarted.tick()).is_empty(), "the deleted note came back");
        assert!(!note.exists());
    }

    #[test]
    fn a_note_already_there_is_kept() {
        let data = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let fake = fake_runner(bin.path(), "new text");
        ensure_default_jobs(&data.path().join("jobs")).unwrap();
        let config = settings(data.path(), NotesRunner::Claude, all_fake(&fake));
        block_on(Scheduler::new(config.clone(), FakeClock::at("2026-12-21 10:00"), fixture_records()).tick());
        let note = data.path().join("notes/daily/2026-12-21.md");
        std::fs::create_dir_all(note.parent().unwrap()).unwrap();
        std::fs::write(&note, "my own text").unwrap();

        let mut later = Scheduler::new(config, FakeClock::at("2026-12-22 09:00"), fixture_records());
        assert!(block_on(later.tick()).is_empty());
        assert_eq!(std::fs::read_to_string(&note).unwrap(), "my own text");
    }

    #[test]
    fn a_missed_day_with_nothing_recorded_is_skipped_but_today_is_still_written() {
        let data = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let fake = fake_runner(bin.path(), "a note");
        ensure_default_jobs(&data.path().join("jobs")).unwrap();
        let config = settings(data.path(), NotesRunner::Claude, all_fake(&fake));
        block_on(Scheduler::new(config.clone(), FakeClock::at("2026-12-20 10:00"), Arc::new(EmptyRecords)).tick());

        let clock = FakeClock::at("2026-12-22 09:00");
        let mut later = Scheduler::new(config, clock.clone(), Arc::new(EmptyRecords));
        assert!(block_on(later.tick()).is_empty());
        assert!(!bin.path().join("argv").exists(), "a runner started for an empty missed day");

        clock.set("2026-12-22 18:00");
        let written = block_on(later.tick());
        assert_eq!(written, vec![data.path().join("notes/daily/2026-12-22.md")]);
        let prompt = std::fs::read_to_string(bin.path().join("stdin")).unwrap();
        assert!(prompt.contains("(nothing was recorded)"), "{prompt}");
    }

    #[test]
    fn every_job_outcome_reaches_the_reporter() {
        let data = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let failing = write_script(bin.path(), "failing", "#!/bin/sh\nexit 3\n");
        let working = fake_runner(bin.path(), "a note");
        ensure_default_jobs(&data.path().join("jobs")).unwrap();
        write_job(data.path(), "weekly", "---\nschedule: noon\nenabled: true\n---\nx\n");
        let outcomes = Arc::new(Mutex::new(Vec::new()));
        let sink = outcomes.clone();
        let report: OutcomeReporter = Arc::new(move |outcome| sink.lock().unwrap().push(outcome));

        let clock = FakeClock::at("2026-12-21 17:59");
        let mut scheduler = Scheduler::new(
            settings(data.path(), NotesRunner::Codex, all_fake(&failing)),
            clock.clone(),
            fixture_records(),
        )
        .reporting_to(report.clone());
        clock.set("2026-12-21 18:00");
        block_on(scheduler.tick());
        let seen = outcomes.lock().unwrap().clone();
        assert_eq!(seen.len(), 2, "{seen:?}");
        assert!(matches!(&seen[0], JobOutcome::Failed { name, reason } if name == "weekly" && reason.starts_with("invalid job.md")), "{seen:?}");
        assert!(matches!(&seen[1], JobOutcome::Failed { name, .. } if name == "daily-note"), "{seen:?}");

        outcomes.lock().unwrap().clear();
        let clock = FakeClock::at("2026-12-22 17:59");
        let mut scheduler = Scheduler::new(
            settings(data.path(), NotesRunner::Codex, all_fake(&working)),
            clock.clone(),
            fixture_records(),
        )
        .reporting_to(report);
        clock.set("2026-12-22 18:00");
        block_on(scheduler.tick());
        let note = data.path().join("notes/daily/2026-12-22.md");
        let seen = outcomes.lock().unwrap().clone();
        assert!(seen.contains(&JobOutcome::Done { name: "daily-note".into(), note }), "{seen:?}");
    }

    #[test]
    fn an_invalid_job_file_is_reported_once() {
        let data = tempfile::tempdir().unwrap();
        write_job(data.path(), "weekly", "---\nschedule: noon\nenabled: true\n---\nx\n");
        let clock = FakeClock::at("2026-12-21 17:59");
        let mut scheduler = Scheduler::new(settings(data.path(), NotesRunner::Claude, RunnerPrograms::default()), clock.clone(), fixture_records());
        let (_, first) = capture_logs(|| block_on(scheduler.tick()));
        assert!(first.contains("job_failed name=weekly reason=invalid job.md: schedule must be a local time HH:MM"), "{first}");
        let (_, second) = capture_logs(|| block_on(scheduler.tick()));
        assert!(!second.contains("job_failed"), "{second}");
    }

    #[test]
    fn notes_runner_none_writes_no_job_and_no_note() {
        let data = tempfile::tempdir().unwrap();
        block_on(async {
            let jobs = prepare(settings(data.path(), NotesRunner::None, RunnerPrograms::default()), fixture_records(), Arc::new(|_| {}));
            let queue = memory_queue().await;
            let _ = tokio::time::timeout(Duration::from_millis(200), jobs.queue_owed_days(&queue)).await;
        });
        assert!(!data.path().join("jobs").exists(), "default job written with notes off");
        assert!(!data.path().join("notes").exists(), "a note written with notes off");
    }

    #[test]
    fn a_cloud_runner_is_announced_once_at_start() {
        let data = tempfile::tempdir().unwrap();
        ensure_default_jobs(&data.path().join("jobs")).unwrap();
        write_job(data.path(), "second", "---\nschedule: 09:00\nenabled: true\n---\nx\n");
        let scheduler = Scheduler::new(
            settings(data.path(), NotesRunner::Opencode, RunnerPrograms::default()),
            FakeClock::at("2026-12-21 08:00"),
            fixture_records(),
        );
        let (_, logs) = capture_logs(|| scheduler.log_start_notices());
        let line = "notes runner opencode: when a note job runs, that day's captured screen text and call transcripts are sent to the opencode provider";
        assert_eq!(logs.matches(line).count(), 1, "{logs}");

        let local_only = Scheduler::new(
            settings(data.path(), NotesRunner::Ollama, RunnerPrograms::default()),
            FakeClock::at("2026-12-21 08:00"),
            fixture_records(),
        );
        let (_, logs) = capture_logs(|| local_only.log_start_notices());
        assert!(!logs.contains("notes runner"), "{logs}");
    }

    #[test]
    fn daily_quality_respects_custom_instructions_without_changing_the_job_file() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 21).unwrap();
        let job_text = "---\nschedule: 18:00\nenabled: true\noutput: daily\n---\nWrite in French with project headings.\n";
        let job = crate::parse_job_file("daily-note", job_text).unwrap();
        let instructions = format!("{}\n\n{}", job.prompt, crate::job_file::DAILY_NOTE_QUALITY);
        let input = note_input(day, &instructions, "observed source", &[("Editor".into(), "Keep file names".into())]);
        assert!(input.instructions.contains("Write in French with project headings."));
        assert!(input.instructions.contains("Keep file names"));
        assert_eq!(job.prompt, "Write in French with project headings.");
    }

    #[test]
    fn a_failed_long_daily_note_does_not_write_partial_results() {
        struct LongRecords;
        impl RecordSource for LongRecords {
            fn day_records(&self, _: NaiveDate, _most: usize) -> BoxFuture<'_, anyhow::Result<DayText>> {
                Box::pin(async { Ok(DayText { text: format!("{}\nfinal decision", "source line\n".repeat(3_000)), left_out: None }) })
            }
        }
        let data = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let script = crate::runner::tests::write_script(bin.path(), "fail-second-section", &format!(
            "#!/bin/sh\ncat > /dev/null\nif [ -f '{}/first' ]; then echo 'section failed' >&2; exit 3; fi\nprintf done > '{}/first'\nprintf 'first evidence'\n",
            bin.path().display(), bin.path().display()
        ));
        let settings = settings(data.path(), NotesRunner::Claude, all_fake(&script));
        let job = crate::parse_job_file("daily-note", crate::DAILY_NOTE_JOB).unwrap();
        let error = block_on(run_job(&job, &settings, &LongRecords, date("2026-12-21"), false)).unwrap_err();
        assert!(error.message.contains("note section 2 of 2"), "{error}");
        assert!(!data.path().join("notes/daily/2026-12-21.md").exists());
    }

    #[test]
    fn a_note_from_part_of_a_day_says_so_and_asks_for_what_its_time_allows() {
        struct LongDay(Mutex<Vec<usize>>);
        impl RecordSource for LongDay {
            fn day_records(&self, _: NaiveDate, most: usize) -> BoxFuture<'_, anyhow::Result<DayText>> {
                self.0.lock().unwrap().push(most);
                Box::pin(async { Ok(DayText { text: "worked".into(), left_out: Some("About 30% was read.".into()) }) })
            }
        }
        let data = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let script = crate::runner::tests::write_script(bin.path(), "note", "#!/bin/sh\ncat > /dev/null\nprintf 'The note.'\n");
        let settings = settings(data.path(), NotesRunner::Claude, all_fake(&script));
        let records = LongDay(Mutex::default());
        for name in ["daily-note", "standup"] {
            let job = crate::parse_job_file(name, crate::DAILY_NOTE_JOB).unwrap();
            let note = block_on(run_job(&job, &settings, &records, date("2026-12-21"), false)).unwrap().unwrap();
            assert_eq!(misa_db::sealed::read_data_text(&note).unwrap(), "The note.\n\n_About 30% was read._\n", "{name}");
            std::fs::remove_file(note).unwrap();
        }
        assert_eq!(*records.0.lock().unwrap(), [crate::note::MAX_SOURCE_CHARS, MAX_RECORD_CHARS]);
    }

    #[test]
    fn a_custom_job_keeps_the_time_of_one_request() {
        assert_eq!(one_request_timeout(crate::note::NOTE_TIMEOUT), crate::RUNNER_TIMEOUT);
        assert_eq!(one_request_timeout(Duration::from_secs(5)), Duration::from_secs(5));
    }

    #[test]
    fn daily_note_source_keeps_the_end_of_a_long_day() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 21).unwrap();
        let records = format!("{}\n18:00 release cancelled after final validation", "morning context\n".repeat(15_000));
        let input = note_input(day, "Write detailed notes", &records, &[]);
        assert!(input.records.contains("18:00 release cancelled after final validation"), "late-day evidence must reach note generation");
    }

    #[test]
    fn full_records_reach_preparation_and_empty_records_are_named() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 21).unwrap();
        let long = "x".repeat(MAX_RECORD_CHARS + 10);
        let prompt = build_prompt(day, "p", &long, &[]);
        assert!(prompt.contains(&long));
        assert!(prompt.chars().count() < MAX_RECORD_CHARS + 200);
        assert!(build_prompt(day, "p", " \n", &[]).contains("(nothing was recorded)"));
    }

    #[test]
    fn app_instructions_reach_the_note_prompt_before_the_records() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 21).unwrap();
        let rules = [("Slack".to_string(), "Work chat; names are coworkers".to_string())];
        let prompt = build_prompt(day, "p", "Slack: hello", &rules);
        let line = prompt.find("When records come from Slack: Work chat; names are coworkers").expect(&prompt);
        assert!(line < prompt.find("<records>").unwrap(), "{prompt}");
        assert!(!build_prompt(day, "p", "x", &[]).contains("When records come from"));
    }
}
