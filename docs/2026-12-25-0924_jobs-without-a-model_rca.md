## RCA: Call summary and memory notes jobs ran on Ollama with no model

- **Bottom line:** Call summary and memory notes jobs failed with "the ollama runner needs `model: <name>` in job.md". Five places each worked out which program and model a job uses, and only the daily note looked at the model written in its job file. One shared rule now decides the program and model for every job, so two jobs on the same program can no longer disagree.
- **Where we are:** the fix is in the code and proven by its test. It is not released until the new build is installed.
- **Need from M:** nothing.

- **Impact:** every call summary and memory notes job, on a Mac where the notes program is Ollama and no model was chosen in Settings. Each job was tried 3 times and then failed. The daily note was not affected. No data left the Mac and none was lost: the recordings stay, and a failed job can be retried from Settings, "Plugins and jobs".
- **Timeline:** first bad: when call summaries and memory notes were added as jobs. Detected: on the jobs page of the window. Diagnosed and fixed in one sitting. No config change started it.
- **Symptom -> mechanism -> root cause:**

  ```
  Settings: notes program = ollama        models.toml: missing
  daily-note/job.md: model: <name>

  daily note job      -> model_for(notes, fallback = job.md model) -> model found
  call summary job    -> model_for(notes, fallback = none)         -> no model  <-- fails here
  memory notes job    -> model_for(notes, fallback = none)         -> no model  <-- fails here
                                                                      |
                                              runner refuses: "needs model: <name> in job.md"
                                              job queue treats it as a passing fault: retries 3 times
  ```

  - Symptom: "the ollama runner needs `model: <name>` in job.md" on both job kinds.
  - Immediate cause: both jobs asked for a model with no fallback, so Ollama got none.
  - Systemic cause: the program and model were worked out in five places (daily note, call summary, memory notes, skill draft, the readiness check), each with its own arguments.
  - Root cause: no single owner for the rule "which program and model does this job use".
  - Second defect: a missing model is a settings fault, but the job returned it as a fault worth retrying, and the message pointed at a file that these two jobs do not have.
- **Trigger:** the notes program set to Ollama while the model name existed only in the daily note's job file.
- **Structural fix:** `runner_and_model` in `crates/misa-config/src/models.rs:87` is the only function that pairs a job with its program and model; the older `model_for` is private to that file. Callers: `crates/misa-engine/src/routes/control.rs:107` (readiness check), `crates/misa-engine/src/call_summary.rs:190`, `crates/misa-engine/src/memory_notes.rs:255`, `crates/misa-engine/src/skill_draft.rs:220`, `crates/misa-jobs/src/scheduler.rs:253`. A missing model is now a permanent job error with the text "Ollama needs a model: choose one in Settings, AI models" (`crates/misa-engine/src/routes/control.rs:117`). Recurrence test: no. A new job kind cannot pick a model without calling the shared rule, because nothing else is public.
- **Prevention:** test `every_notes_job_on_ollama_gets_the_daily_note_s_model` (`crates/misa-config/src/models.rs:285`). On the old rule it fails with `left: (Ollama, None)`, `right: (Ollama, Some("gemma4:12b"))`; on the new rule it passes. Test `a_notes_job_takes_ollama_s_model_from_job_md_but_never_its_runner` (`crates/misa-engine/src/routes/control.rs:1074`) checks the function the call summary and memory notes handlers call. Test `notes_switched_off_in_settings_stay_off_whatever_job_md_says` (`crates/misa-config/src/models.rs:308`) keeps "off" in Settings stronger than the job file. The AI models page now shows "Ollama needs a model. Pick one below or type its name." on the row, so the fault is visible before a job runs.
- **Detection gap:** the job handlers cannot be tested end to end without a real Ollama, so no test ran a call summary on Ollama. The shared rule is now a plain function, and its test covers every notes job at once.
- **Follow-up actions:**
  - After the new build is installed, read the jobs page for one day: no row should show a model error. Owner: the person running Misa. Priority: normal.

## Same fault in other places

A scan for the same four shapes (one setting worked out in several places, a settings fault treated as worth retrying, a message that points at a file, a setting only a file can change) found these. Each was fixed at the layer that owns the decision.

| Found | Where | Fix |
| --- | --- | --- |
| A fault that lasts until a setting or an install changes was retried like a passing fault: no program chosen, Ollama with no model, a program that is not installed, an Ollama model that is not pulled (HTTP 404) | `crates/misa-jobs/src/runner.rs` returned plain text, so no caller could tell the two kinds apart | The runner returns `RunnerFault { message, setup }`. One conversion, `From<RunnerFault> for JobError`, fails a job once on a setup fault and retries the rest. Call summary, memory notes and skill drafts use it. |
| The daily note retried a setup fault 3 times, 30 minutes apart | `crates/misa-jobs/src/scheduler.rs` | A setup fault uses up the day's tries at once. The jobs list offers Retry after the setting is changed. |
| Chat ran an agent program a second time when the program was not installed | `crates/misa-engine/src/chat.rs` | A setup fault is shown in the chat at once. |
| `misa doctor` told the reader to edit `config.toml` for two settings the window can change | `crates/misa-engine/src/cli/doctor.rs` | Both lines name the Settings page. |
| `misa doctor` passed while notes jobs could not run (Ollama with no model) | `crates/misa-engine/src/cli/doctor.rs` | Doctor asks the same readiness rule the jobs use and fails the check with its message. |

- **Prevention:** `only_setup_faults_stop_a_job_from_trying_again` (runner), `a_note_that_fails_on_a_setting_is_tried_once_that_day` (scheduler), `a_missing_agent_program_fails_the_turn_at_once_and_names_the_settings_page` and `an_agent_program_that_exits_with_an_error_gets_one_more_run` (chat), `notes_jobs_that_cannot_run_fail_the_check_and_name_the_settings_page` and `ollama_without_a_model_is_found_from_the_files` (doctor). The scheduler and chat tests fail when the setup check is removed.
- **Left as it is:** `api_port` and the daily note's `runner:` line can be changed only in their files. A `config.toml` that cannot be read is still retried by call summary, memory notes and notifications, while the daily note tries it once that day. A daily note that failed on a setting is not written when the setting is fixed: it needs Retry on Plugins and jobs. Doctor's notes check does not read the `runner:` line in the daily note's `job.md`.
- **Source:** Ollama answers 404 when a model does not exist (https://docs.ollama.com/api/errors).

## In plain terms

- **The problem:** call summaries and memory notes kept failing and asked for a model in a file, while the daily note worked.
- **The fix:** every job now gets its program and model from one rule, and the model can be chosen in Settings, AI models. A job with no model fails once, with a message that names that page.
- **Closest software parallel:** five callers each built their own cache key for the same value and one of them missed a field; the fix is one key-building function that all callers use.
