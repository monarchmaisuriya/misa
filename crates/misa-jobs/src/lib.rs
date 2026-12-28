//! Scheduled note jobs.
//!
//! A job is `<data dir>/jobs/<name>/job.md`: a short header (`schedule`,
//! `enabled`, `runner`, ...) and a prompt. At the scheduled local time the job
//! reads that day's records, asks its runner (a local model server or an agent
//! CLI) for a note, and writes `<data dir>/notes/<output>/<YYYY-MM-DD>.md`.
//! Nothing starts when `[notes] runner` is `none`.

pub mod job_file;
pub mod note;
pub mod queue;
pub mod runner;
pub mod scheduler;
pub mod worker;

pub use job_file::{ensure_default_jobs, parse_job_file, read_daily_note, save_daily_note, JobFile, DAILY_NOTE_JOB};
pub use runner::{RunnerPrograms, RUNNER_TIMEOUT};
pub use scheduler::{notes_job, prepare, Clock, CurrentRunner, DayText, JobOutcome, JobSettings, NoteJobs, OutcomeReporter, RecordSource, Scheduler, SystemClock, NOTES_JOB_KIND};
