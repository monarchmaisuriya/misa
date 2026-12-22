//! Runs each enabled job when the local clock passes its time.
//!
//! A job runs when its time falls after the previous check and at or before
//! the current one, so a job whose time passed while misa was off is not run
//! late, and a restart does not run it twice. Failures are logged as
//! `job_failed name=<job> reason=<why>` and not retried. Every outcome also
//! goes to the `OutcomeReporter` the caller passes in, so the menu bar can
//! show that the last note failed.

use crate::job_file::{ensure_default_jobs, read_jobs, JobFile};
use crate::runner::{run_runner, RunnerPrograms};
use misa_time::{DateTime, Local, NaiveDate};
use futures::future::BoxFuture;
use misa_config::NotesRunner;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tracing::{info, warn};

/// How often the scheduler looks at the clock.
const CHECK_INTERVAL: Duration = Duration::from_secs(30);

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

/// The day's records as text, oldest first.
pub trait RecordSource: Send + Sync {
    fn day_records(&self, day: NaiveDate) -> BoxFuture<'_, anyhow::Result<String>>;
}

#[derive(Debug, Clone)]
pub struct JobSettings {
    pub data_dir: PathBuf,
    /// `[notes] runner`: used by jobs that name no runner.
    pub config_runner: NotesRunner,
    pub programs: RunnerPrograms,
    pub timeout: Duration,
}

impl JobSettings {
    fn jobs_dir(&self) -> PathBuf {
        self.data_dir.join("jobs")
    }

    fn runner_for(&self, job: &JobFile) -> NotesRunner {
        job.runner.unwrap_or(self.config_runner)
    }
}

/// Enabled jobs whose time on some day falls in `(after, until]`.
pub fn jobs_due<'a>(
    jobs: &'a [JobFile],
    after: DateTime<Local>,
    until: DateTime<Local>,
) -> Vec<&'a JobFile> {
    jobs.iter()
        .filter(|job| job.enabled)
        .filter(|job| {
            let mut day = after.date_naive();
            while day <= until.date_naive() {
                if let Some(at) = day.and_time(job.schedule).and_local_timezone(Local).earliest() {
                    if at > after && at <= until {
                        return true;
                    }
                }
                day = day.succ_opt().expect("date in range");
            }
            false
        })
        .collect()
}

/// Runs one job for `day` and returns the note it wrote.
pub async fn run_job(
    job: &JobFile,
    settings: &JobSettings,
    records: &dyn RecordSource,
    day: NaiveDate,
) -> Result<PathBuf, String> {
    let runner = settings.runner_for(job);
    if runner == NotesRunner::None {
        return Err("no runner: set [notes] runner in config.toml or runner in job.md".into());
    }
    let text = records
        .day_records(day)
        .await
        .map_err(|e| format!("reading the day's records: {e}"))?;
    let prompt = build_prompt(day, &job.prompt, &text);

    let work_dir = settings.jobs_dir().join(&job.name).join("work");
    std::fs::create_dir_all(&work_dir)
        .map_err(|e| format!("creating {}: {e}", work_dir.display()))?;
    let reply = run_runner(
        runner,
        job.model.as_deref(),
        &prompt,
        &settings.programs,
        &work_dir,
        settings.timeout,
    )
    .await?;

    let note = settings
        .data_dir
        .join("notes")
        .join(&job.output)
        .join(format!("{}.md", day.format("%Y-%m-%d")));
    std::fs::create_dir_all(note.parent().expect("note has a folder"))
        .map_err(|e| format!("creating the notes folder: {e}"))?;
    std::fs::write(&note, reply).map_err(|e| format!("writing {}: {e}", note.display()))?;
    Ok(note)
}

/// Starts with `Date:`, so an agent CLI never reads the prompt as a flag.
fn build_prompt(day: NaiveDate, job_prompt: &str, records: &str) -> String {
    let records = if records.chars().count() > MAX_RECORD_CHARS {
        let kept: String = records.chars().take(MAX_RECORD_CHARS).collect();
        format!("{kept}\n[records cut at {MAX_RECORD_CHARS} characters]")
    } else if records.trim().is_empty() {
        "(nothing was recorded)".to_string()
    } else {
        records.to_string()
    };
    format!(
        "Date: {}\n\n{job_prompt}\n\n<records>\n{records}\n</records>\n",
        day.format("%Y-%m-%d")
    )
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
    last_check: DateTime<Local>,
    reported_invalid: HashSet<(String, String)>,
    report: OutcomeReporter,
}

impl Scheduler {
    pub fn new(settings: JobSettings, clock: Arc<dyn Clock>, records: Arc<dyn RecordSource>) -> Self {
        let last_check = clock.now();
        Self {
            settings,
            clock,
            records,
            last_check,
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

    /// Runs every job that came due since the last check. Returns the notes
    /// written.
    pub async fn tick(&mut self) -> Vec<PathBuf> {
        let now = self.clock.now();
        let mut jobs = Vec::new();
        for job in read_jobs(&self.settings.jobs_dir()) {
            match job {
                Ok(job) => jobs.push(job),
                Err((name, reason)) => {
                    if self.reported_invalid.insert((name.clone(), reason.clone())) {
                        let reason = format!("invalid job.md: {reason}");
                        warn!("job_failed name={name} reason={reason}");
                        (self.report)(JobOutcome::Failed { name, reason });
                    }
                }
            }
        }
        let mut written = Vec::new();
        for job in jobs_due(&jobs, self.last_check, now) {
            match run_job(job, &self.settings, self.records.as_ref(), now.date_naive()).await {
                Ok(note) => {
                    info!("job_done name={} note={}", job.name, note.display());
                    (self.report)(JobOutcome::Done { name: job.name.clone(), note: note.clone() });
                    written.push(note);
                }
                Err(reason) => {
                    warn!("job_failed name={} reason={reason}", job.name);
                    (self.report)(JobOutcome::Failed { name: job.name.clone(), reason });
                }
            }
        }
        self.last_check = now;
        written
    }
}

/// Starts the scheduler, unless `[notes] runner` is `none`: then nothing
/// starts and `None` comes back. Writes the default daily-note job if missing.
/// Every job outcome goes to `report`.
pub fn start(
    settings: JobSettings,
    records: Arc<dyn RecordSource>,
    report: OutcomeReporter,
) -> Option<tokio::task::JoinHandle<()>> {
    if settings.config_runner == NotesRunner::None {
        return None;
    }
    if let Err(e) = ensure_default_jobs(&settings.jobs_dir()) {
        let reason = format!("could not write the default job.md: {e}");
        warn!("job_failed name=daily-note reason={reason}");
        report(JobOutcome::Failed { name: "daily-note".into(), reason });
    }
    let mut scheduler = Scheduler::new(settings, Arc::new(SystemClock), records).reporting_to(report);
    scheduler.log_start_notices();
    info!("note jobs: checking {} every {}s", scheduler.settings.jobs_dir().display(), CHECK_INTERVAL.as_secs());
    Some(tokio::spawn(async move {
        loop {
            tokio::time::sleep(CHECK_INTERVAL).await;
            scheduler.tick().await;
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::job_file::DAILY_NOTE_JOB;
    use crate::runner::tests::{all_fake, fake_ollama, fake_runner, recorded_argv, write_script};
    use misa_time::TimeZone;
    use std::path::Path;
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
        fn day_records(&self, day: NaiveDate) -> BoxFuture<'_, anyhow::Result<String>> {
            self.0.lock().unwrap().push(day);
            Box::pin(async {
                Ok("2026-12-21 09:15:00  Terminal - deploy.sh\n    deploy failed: exit code 1\n".to_string())
            })
        }
    }

    fn settings(data_dir: &Path, runner: NotesRunner, programs: RunnerPrograms) -> JobSettings {
        JobSettings {
            data_dir: data_dir.to_path_buf(),
            config_runner: runner,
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

    #[test]
    fn a_job_is_due_only_when_its_time_is_passed() {
        let job = crate::parse_job_file("daily-note", DAILY_NOTE_JOB).unwrap();
        let jobs = [job];
        assert_eq!(jobs_due(&jobs, local("2026-12-21 17:59"), local("2026-12-21 18:00")).len(), 1);
        assert!(jobs_due(&jobs, local("2026-12-21 17:00"), local("2026-12-21 17:59")).is_empty());
        assert!(jobs_due(&jobs, local("2026-12-21 18:00"), local("2026-12-21 18:30")).is_empty());
        assert_eq!(jobs_due(&jobs, local("2026-12-21 23:00"), local("2026-12-22 18:05")).len(), 1);
        let mut off = jobs[0].clone();
        off.enabled = false;
        assert!(jobs_due(&[off], local("2026-12-21 17:59"), local("2026-12-21 18:00")).is_empty());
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
        assert!(prompt.starts_with("Date: 2026-12-21\n\nWrite my daily note"), "{prompt}");
        assert!(prompt.contains("<records>\n2026-12-21 09:15:00  Terminal - deploy.sh"), "{prompt}");
        assert_eq!(recorded_argv(bin.path())[0], "-p");

        clock.set("2026-12-21 18:30");
        assert!(block_on(scheduler.tick()).is_empty(), "the job ran twice");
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

    #[test]
    fn a_failed_job_logs_job_failed_and_is_not_retried() {
        let data = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let count = bin.path().join("count");
        let hang = write_script(
            bin.path(),
            "hang",
            &format!("#!/bin/sh\necho run >> '{}'\nexec sleep 30\n", count.display()),
        );
        ensure_default_jobs(&data.path().join("jobs")).unwrap();
        let clock = FakeClock::at("2026-12-21 17:59");
        let mut config = settings(data.path(), NotesRunner::Codex, all_fake(&hang));
        config.timeout = Duration::from_secs(2);
        let mut scheduler = Scheduler::new(config, clock.clone(), fixture_records());

        clock.set("2026-12-21 18:00");
        let (written, logs) = capture_logs(|| block_on(scheduler.tick()));
        assert!(written.is_empty());
        assert!(
            logs.contains("job_failed name=daily-note reason=codex timed out after"),
            "{logs}"
        );
        clock.set("2026-12-21 18:10");
        let (_, logs) = capture_logs(|| block_on(scheduler.tick()));
        assert!(!logs.contains("job_failed"), "{logs}");
        assert_eq!(std::fs::read_to_string(&count).unwrap(), "run\n", "the job was retried");
        assert!(!data.path().join("notes/daily/2026-12-21.md").exists());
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
    fn notes_runner_none_starts_nothing() {
        let data = tempfile::tempdir().unwrap();
        let started = block_on(async {
            start(settings(data.path(), NotesRunner::None, RunnerPrograms::default()), fixture_records(), Arc::new(|_| {})).is_some()
        });
        assert!(!started);
        assert!(!data.path().join("jobs").exists(), "default job written with notes off");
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
    fn long_records_are_cut_and_empty_records_are_named() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 21).unwrap();
        let long = "x".repeat(MAX_RECORD_CHARS + 10);
        let prompt = build_prompt(day, "p", &long);
        assert!(prompt.contains(&format!("[records cut at {MAX_RECORD_CHARS} characters]")));
        assert!(prompt.chars().count() < MAX_RECORD_CHARS + 200);
        assert!(build_prompt(day, "p", " \n").contains("(nothing was recorded)"));
    }
}
