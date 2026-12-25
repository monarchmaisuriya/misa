# Job ids are never reused

- Date: 2026-12-25 11:45
- Status: done; full, because the recommended option rebuilds a table that holds stored data
- Repos: misa   Folders: `crates/misa-db`, `crates/misa-jobs`, `docs`   Files: see the file table under Parts
- Subagents: none

## Context and problem

Misa is a local recorder for one Mac user. Its background work (call summaries, memory notes, chat answers, the daily note) runs as jobs. A job is one row in the SQLite table `jobs`, and its id is the row's `id`.

Other parts of Misa hold a job id and later act on it:

- A chat file on disk stores the id of the job that is answering the current message.
- The Plugins and jobs page lists jobs by id, and its Retry and Cancel buttons send that id.

Today an id can be given to a second job. Example: job 104 is the newest row and finished 30 days ago. The 30-day cleanup deletes it. The next job queued gets id 104 again. A chat file that still names job 104 now reads the state of an unrelated job, and a Retry pressed on a stale row for 104 acts on that unrelated job.

The function the solution must perform: **an id, once given to a job, is never given to another job in the same database.**

Constraints:

- No feature or ability changes. Queueing, retry, cancel, cleanup, and every job kind behave as they do now.
- The job rows already in the user's database survive, with their ids.
- macOS only. One user, one database file.

## Goals / Non-goals

Goals:

- After any delete of any job row, a newly queued job gets an id that no earlier job in that database had.
- The rule holds without each delete statement having to remember it.

Non-goals:

- Changing how long finished jobs are kept (30 days stays).
- Changing chat's handling of a stopped reply that is retried quickly (a separate, existing behavior).
- Remembering ids that were deleted before this change ships. The rule holds from the migration forward.
- Giving any other table the same treatment.
- Keeping the promise across a recovery from a damaged database file. The recovery command copies tables but not SQLite's own `sqlite_sequence` table, so a recovered `jobs` table continues from the largest id still present. [verified: `copy_missing_tables_on` skips `sqlite_%` tables, `crates/misa-db/src/db.rs:566-598`, called from `crates/misa-engine/src/cli/db.rs:605`] The encrypt and decrypt path does keep it: `sqlcipher_export` copies `sqlite_sequence`. [verified: `sqlcipher-src-420.0.0+sqlcipher-4.20.0-sqlite-3.54.1-libtomcrypt-1.18.2/sqlcipher/sqlcipher.c:114972-114979`, used at `crates/misa-db/src/encrypt_in_place.rs:163`]

Metrics:

- Success: the two new tests that reuse an id today pass (0 reused ids).
- Guardrail: the full test suite stays at 0 failures, and no job is lost on the user's database: every job id that is queued, running, or succeeded before the first start of the new build is still listed after it, with the same kind. A plain row count is not used, because the worker's start-up sweeps delete rows on purpose (`crates/misa-jobs/src/worker.rs:241`, `:247`).
- Checked: at the first start of the new build after install.

## What is true today

- `jobs.id` is declared `id INTEGER PRIMARY KEY`, with no `AUTOINCREMENT`. [verified: `crates/misa-db/src/migrations/20261223090300_jobs.sql`]
- A second migration adds the column `claim_token INTEGER NOT NULL DEFAULT 0`. [verified: `crates/misa-db/src/migrations/20261223113553_jobs_claim_token.sql`]
- The table has three indexes: `jobs_dedupe_unfinished` (unique, partial), `jobs_ready`, `jobs_finished`. [verified: `20261223090300_jobs.sql`]
- No other migration mentions `jobs`: no foreign key, trigger, or view refers to it. [verified: `grep -rln jobs crates/misa-db/src/migrations` lists only the two files above]
- Without `AUTOINCREMENT`, SQLite gives a new row the largest id in the table plus one, so deleting the row with the largest id frees that id. [verified: https://www.sqlite.org/autoinc.html section 2, page not versioned; Misa builds SQLCipher 4.20.0 on SQLite 3.54.1, per the crate `sqlcipher-src-420.0.0+sqlcipher-4.20.0-sqlite-3.54.1-libtomcrypt-1.18.2` and `libsqlite3-sys-0.40.0/sqlcipher/bindgen_bundled_version.rs:26`]
- With `AUTOINCREMENT`, a new id is larger than any id that ever existed in the table. SQLite keeps the largest id in its own table `sqlite_sequence`. [verified: same page, section 3]
- New jobs are inserted without an id, so SQLite picks it. [verified: `crates/misa-jobs/src/queue.rs:216`]
- Job rows are deleted in three places, all in `crates/misa-jobs/src/queue.rs`:
  - `enqueue` (line 197) deletes a failed or cancelled row for the same work after inserting the new row (line 231). The new row is then the largest, so no id is freed.
  - `delete_superseded` (line 542) deletes only rows that have a newer row for the same work, so never the largest.
  - `delete_finished_before` (line 528) deletes every finished row older than a cutoff. **This can delete the row with the largest id.** The worker calls it with a 30-day cutoff. [verified: `crates/misa-jobs/src/worker.rs:129`, `:212`]
- A chat file stores `Pending.job_id` and reads that job's state when the chat is opened. [verified: `crates/misa-engine/src/chat.rs:91-95`, `:334-339`]
- The control route `POST /control/jobs/{id}/cancel|retry` acts on the id it is sent. [verified: `crates/misa-engine/src/routes/control.rs:1357`]
- Migrations run at every start of every Misa program that opens the database, inside `DatabaseManager::new`. [verified: the call at `crates/misa-db/src/db.rs:747`; `run_migrations` is defined at `:757`] sqlx runs each migration in its own transaction. [verified: `sqlx-sqlite-0.9.1/src/migrate.rs:165-173`]
- A build that does not know an applied migration ignores it. [verified: `set_ignore_missing(true)` at `crates/misa-db/src/db.rs:759`]
- Seventeen earlier migration files already use `AUTOINCREMENT`, and one rebuilds a table to add it. [verified: `grep -lci autoincrement crates/misa-db/src/migrations/*.sql` counts 17; `crates/misa-db/src/migrations/20241210205142_fix_audio_transcriptions.sql`]
- The user's database holds 104 job rows. [verified: a count from the control route `GET /control/jobs?limit=500`, read in this session]
- SQLite cannot add `AUTOINCREMENT` with `ALTER TABLE`. The documented way is: create a new table, copy the rows, drop the old table, rename the new one. [verified: https://www.sqlite.org/lang_altertable.html section 8]

Assumptions on the changed path:

- `enqueue` assumes SQLite picks an unused id: true for rows present, `nothing found` for ids of deleted rows.
- `delete_finished_before` assumes deleting a finished row has no effect on later ids: `nothing found` that makes it true.

## Options considered

| | A. `AUTOINCREMENT` on `jobs.id` | B. The cleanup never deletes the newest row | C. Keep as is |
| --- | --- | --- | --- |
| How it works | One migration rebuilds `jobs` with `id INTEGER PRIMARY KEY AUTOINCREMENT` and copies every row with its id | `delete_finished_before` adds `AND id < (SELECT MAX(id) FROM jobs)` | Nothing changes |
| Why it fits our code | The database owns id assignment; seventeen migrations already use it | All three deletes live in one file | n/a |
| What it gives up | A table rebuild on the user's database; a little more work per insert (SQLite docs) | The rule lives in each delete statement; a future delete can break it; one old row is kept past 30 days | The rule itself |
| Cost | 2 to 6 hours; runs once on 104 rows | About 1 hour | None |
| When it fails | The migration fails at start: its transaction rolls back and Misa refuses to start, table unchanged | A new delete is written without the guard | The newest row is cleaned up while a chat file or a stale page still names its id |
| Evidence | Scratch trial below; SQLite docs | Reading of `queue.rs` | Scenario in Context |
| Completeness | 9/10 | 6/10 | 2/10 |

Scratch trial (system `sqlite3` 3.54.0, a throwaway database): a table with ids 1, 2, 7 was rebuilt with the four steps of option A. `sqlite_sequence` then held 7. Deleting row 7 and inserting gave id 8. [verified: `sqlite3` output `seq|jobs|7`, `ids|1,2,8`]

RECOMMENDATION: A because the rule then holds for every present and future delete, at the layer that assigns ids.

## Decision

- [proposed] Rebuild `jobs` once so that `id` is `INTEGER PRIMARY KEY AUTOINCREMENT`. Decision record: `docs/adr/0001-job-ids-are-never-reused.md`.
  - Structural reason: SQLite assigns the id, so SQLite is the layer that can promise it is new. A guard in each delete statement treats the symptom at the delete site.
  - Consequences: one table rebuild at the first start of the new build; inserts into `jobs` also update one row in `sqlite_sequence`.
- Rejected: B. It is correct today, but only while every delete statement carries the guard. Nothing stops a later delete from omitting it.
- Rejected: C. The failure is rare, but when it happens a button acts on the wrong job without any error.
- Assumption: ids freed before the migration are not remembered. The sequence starts at the largest id present when the migration runs. Every conclusion below holds from the migration forward.

## Cost and scope

- Effort (assumption: no record of a similar migration's real duration exists in this repo's plans):
  - Part 1: best 1 h, likely 2 h, worst 3 h.
  - Part 2: best 1 h, likely 1.5 h, worst 3 h (a full test run and a release build take most of it).
  - Total: 2 to 6 hours.
- The assumption that moves the estimate most: the migration test can build the old table shape from the two existing migration files on a plain in-memory connection.
- Cut first if time runs out: nothing; the change is one migration and two tests.
- Risk: the migration runs on real job rows. Likelihood of failure is low (trial passed; statement shapes are the documented ones). Impact if it fails: Misa does not start until an earlier build is installed; no row is lost, because the transaction rolls back.
- Blast radius: the `jobs` table and everything that reads or writes it: `crates/misa-jobs/src/queue.rs` (all queries), the worker, the control routes for jobs, chat's job-state read. None of their SQL changes.
- Can it be undone: an earlier build runs unchanged on the rebuilt table (same columns, same indexes). Removing `AUTOINCREMENT` again would need another rebuild migration; nothing requires that.

## Design

Target behavior: the same as today, plus the promise that a new job's id is larger than every id the table has held since the migration.

### Migration sequence

New file `crates/misa-db/src/migrations/20261225120000_jobs_ids_never_reused.sql`. sqlx wraps it in one transaction.

1. Create `jobs_new` with the columns of `jobs` in their current order (the fourteen original columns, then `claim_token`), the same `CHECK` and `NOT NULL` rules and defaults, and `id INTEGER PRIMARY KEY AUTOINCREMENT`.
2. Copy: `INSERT INTO jobs_new (<all fifteen columns, id included>) SELECT <the same columns> FROM jobs`. Copying the ids sets the sequence to the largest id copied.
3. `DROP TABLE jobs`. This also drops its three indexes.
4. `ALTER TABLE jobs_new RENAME TO jobs`. SQLite moves the sequence row to the new name (seen in the trial).
5. Create the three indexes again, with the same names and definitions as today.

This is the "correct" order from the SQLite docs: create new, copy, drop old, rename new. Each statement rewrites or locks only `jobs` (104 rows on the user's database). Foreign-key steps of the documented procedure do not apply: nothing refers to `jobs`.

Point of no return: the commit of this migration at the first start of the new build.

### Behavior in the cases that matter

- Empty table: the copy moves nothing; the first job gets id 1.
- A job in state `running` when the migration runs: the row is copied as it is. The worker's existing start-up sweep handles it as before.
- Migration fails midway: the transaction rolls back, `DatabaseManager::new` returns the error, and the program exits with it. The old table is intact. [inferred: sqlx begins a transaction per migration (`migrate.rs:173`) and SQLite schema changes are part of the transaction]
- Another Misa program has the database open: SQLite waits up to 5 seconds for the write lock (`crates/misa-db/src/db.rs:661`), then the start fails with a busy error and can be tried again.
- An earlier build started afterwards: it ignores the migration it does not know and runs on the rebuilt table.
- Retries, timeouts, invalid input: n/a, the migration takes no input and runs once.

### Design checklist

1. Safe defaults: n/a, no config value, flag, or route is added.
2. Contract changes: the `jobs` schema changes in a `compatible` way: same columns, same indexes, same queries. Old and new builds both run on it.
3. Quality scenarios: n/a, speed and cost are unchanged at this row count; the one need (no reused id) is an acceptance criterion.
4. Reliability targets: stored data. Recovery: install an earlier build (minutes). Data loss allowed: none; the migration copies every row inside one transaction, and Part 2 checks that no job id is lost.
5. Threat model: n/a, no trust boundary is crossed.
6. Views: n/a, one table in one component.
7. Watching it: a failure is the start error itself, because `run_migrations` returns it (`crates/misa-db/src/db.rs:757-781`). Success is Misa starting. Whether sqlx also logs each applied migration: [unverified: read the log after the first start].
8. Accessibility and personal data: n/a, no interface and no new data.
9. Experiments: n/a.
10. What is missing: nothing; no new dependency, access, or skill.
11. Edge cases: covered under "Behavior in the cases that matter".
12. Leverage points: the `jobs` table is used by five callers (queue, worker, control routes, chat, tests that insert raw rows). Each was walked: none names the table's definition, only its columns. Two more paths copy whole tables by definition: the encrypt and decrypt path (keeps the sequence) and the recovery command (does not; see Non-goals).
13. Margins: n/a, no limit or timeout is set.
14. Room to grow: n/a.

## Risks and mitigations

| Risk | Likelihood | Impact | Mitigation | How it would be noticed |
| --- | --- | --- | --- | --- |
| The migration fails on the real database | Low | Misa does not start; no data lost | Runs in one transaction; a test runs the same file on the old table shape; the database files are copied before install, with Misa stopped | Start error naming the migration |
| The copy drops or changes a row | Low | A job is lost or altered | The migration test compares every column of every row; Part 2 checks on the real database that no job id is lost | Test failure; a missing id |
| An index is missing after the rebuild | Low | Duplicate unfinished jobs for one piece of work, or slow claims | The migration test compares the stored definition of each of the three indexes before and after, and checks the unique one still refuses a duplicate | Test failure |
| `enqueue` assumed unused ids (`nothing found` today) | n/a after the change | n/a | The schema now makes it true | New queue test |
| `delete_finished_before` assumed no effect on ids (`nothing found` today) | n/a after the change | n/a | The schema now makes it true | New queue test |
| Another program holds the write lock at first start | Low | That start fails after 5 s | Start again; nothing was changed | Busy error at start |

## Acceptance criteria

- Given a queue whose newest job finished long ago, when `delete_finished_before` deletes it and a new job is queued, then the new job's id is larger than the deleted job's id.
- Given a database with the old `jobs` table holding rows in every state with ids that have gaps, when the new migration runs, then every row is present with every column unchanged.
- Given that migrated database, when the row with the largest id is deleted and a row is inserted without an id, then the new id is the old largest id plus one.
- Given that migrated database, then the indexes `jobs_dedupe_unfinished`, `jobs_ready`, and `jobs_finished` exist, and inserting a second queued row with the same `dedupe_key` is refused.
- Given that migrated database, then the stored definitions of the three indexes (their `sql` in `sqlite_schema`) equal the ones before the migration, a row with a `state` outside the five allowed values is refused, and a row with `max_attempts` 0 is refused.
- Given the whole workspace, when the full test suite runs, then 0 tests fail.

## Rollout and rollback

One user, one machine, no flag and no stages.

- Order: build, then (with approval) stop Misa, copy the database file together with its `-wal` and `-shm` files if they exist (the database uses a write-ahead log, `crates/misa-db/src/db.rs:662`, so the main file alone can be incomplete), install the new build, start it.
- Entry condition: every acceptance criterion observed; the release bundle passes `scripts/check-bundle.sh`.
- Abort condition: Misa does not start, or a job id that was queued, running, or succeeded before the first start is missing after it.
- Last known safe state: the build installed before this one, on the same database file.
- How to undo: install the earlier build. It runs on the rebuilt table. If the table itself is suspect, restore the copy of the database made before install (recordings made after the copy would be lost, so this is the last resort).
- Side effect a rollback cannot undo: the table keeps `AUTOINCREMENT`. Earlier builds read and write it unchanged, so no roll-forward path is needed.
- Cleanup afterwards: the database copy made before install is deleted only on request.

## Parts

| Path | Action | Why |
| --- | --- | --- |
| `crates/misa-db/src/migrations/20261225120000_jobs_ids_never_reused.sql` | create | The rebuild |
| `crates/misa-db/tests/jobs_ids_never_reused_test.rs` | create | Proves the migration keeps rows and indexes and stops id reuse |
| `crates/misa-jobs/src/queue.rs` | change (one test, one comment) | Proves the queue no longer reuses an id after the 30-day cleanup; the comment in `enqueue` (lines 229-230) says a new row gets "the highest id plus one", which becomes untrue |
| `docs/2026-12-25-0924_jobs-without-a-model_rca.md` | change | Two bullets become untrue: "Replacing a job does not reuse its id" (it describes highest id plus one) and "Limit" |
| `docs/adr/0001-job-ids-are-never-reused.md` | change | Status moves to accepted on sign-off |

### Part 1: the migration and its tests

- [x] Add the queue test `a_new_job_never_gets_the_id_of_a_cleaned_up_newest_job` in `crates/misa-jobs/src/queue.rs`. Done when it fails with the new id equal to the deleted id.
- [x] Add `crates/misa-db/tests/jobs_ids_never_reused_test.rs`: build the old shape by running the text of the two existing jobs migrations on an in-memory connection (the `include_str!` pattern of `crates/misa-db/tests/meaning_index_test.rs:404`), insert rows, run the new migration's text, and check the four migration criteria. Done when it fails to compile or run because the migration file does not exist.
- [x] Add the migration file as the Design section describes. Done when both tests pass: `cargo test --locked -p misa-jobs` and `cargo test --locked -p misa-db --test jobs_ids_never_reused_test`.

### Part 2: record, full check, build

- [x] Reword the comment in `enqueue` (`crates/misa-jobs/src/queue.rs:229-230`): the schema now stops id reuse; the insert-then-delete order stays. Done when the comment no longer says "highest id plus one".
- [x] In the RCA file, replace the "Limit" bullet with one line saying the schema now rules out id reuse, and reword the "Replacing a job does not reuse its id" bullet the same way. Done when the file no longer says reuse is possible or describes highest id plus one as current.
- [x] Run `cargo test --locked --workspace --no-fail-fast`. Done when 0 tests fail.
- [x] Build the release bundle and run `scripts/check-bundle.sh` on it. Done when both exit 0.
- [x] After install (needs approval): read the job list from the control route `GET /control/jobs?limit=500` before stopping the old build and after the first start of the new one, and compare ids, kinds and states only. Done when every id that was queued, running, or succeeded before is listed after with the same kind.

## Independent check

One round, by a reader that saw only the files. Its account of the plan matched the request. Verdict: no blocking finding; 2 must-verify, 6 notes. Each fix below is `Applied, not re-checked`.

| Finding | Severity | Answer |
| --- | --- | --- |
| A database copy that leaves out `sqlite_sequence` loses the promise; the plan did not say so | must-verify | fix: both copy paths were read. The encrypt and decrypt path keeps the sequence; the recovery command does not. Stated as a limit in Non-goals and in the decision record |
| The row-count guardrail cannot be observed: start-up sweeps delete rows on purpose | must-verify | fix: the guardrail compares job ids, kinds and states from the control route for jobs |
| A comment in `enqueue` and a second RCA bullet become untrue | note | fix: both added to Parts |
| "Three earlier migrations" is wrong | note | fix: seventeen, with the count command |
| `db.rs:757` is the function, not the call | note | fix: the call is at `:747` |
| The migration test would pass with a missing `CHECK` or a changed index | note | fix: one more acceptance criterion |
| "About 104 rows" had no evidence; cost differed between sections | note | fix: evidence added; cost is 2 to 6 hours everywhere |
| "Copy the database file" named no method | note | fix: stop Misa, then copy the file with its `-wal` and `-shm` files |

Also corrected while answering: the SQLite version evidence pointed at a header Misa does not build; Misa builds SQLCipher 4.20.0 on SQLite 3.54.1.

Not checked by the reader or the author: that every Misa program exits when `DatabaseManager::new` fails; how sqlx-core treats `set_ignore_missing`; whether `sqlite3 .recover` output carries `sqlite_sequence`.

## Changes made

- `crates/misa-db/src/migrations/20261225120000_jobs_ids_never_reused.sql`: new. Rebuilds `jobs` with `AUTOINCREMENT` on `id`; rows, columns, rules and the three indexes are unchanged.
- `crates/misa-db/tests/jobs_ids_never_reused_test.rs`: new. Six tests run the rebuild on the old table shape with rows in it. Seen failing first: the migration file did not exist; then the index definition differed by line layout, which the migration now matches.
- `crates/misa-jobs/src/queue.rs`: test `a_new_job_never_gets_the_id_of_a_cleaned_up_newest_job` (seen failing with "new job 1 must not reuse the id of cleaned-up job 1"); the `enqueue` comment no longer describes id reuse.
- `docs/2026-12-25-0924_jobs-without-a-model_rca.md`: the two bullets on id reuse now describe the schema rule and the recovery limit.
- `docs/adr/0001-job-ids-are-never-reused.md`: status accepted.
- After-install check: of 104 job rows before, 18 are unchanged in id, kind and state; 86 failed rows that a newer job had replaced were removed by the worker's start-up sweep; no row changed and none was added.

## Open questions

- None. Option A is the decision; see the Decision section.
