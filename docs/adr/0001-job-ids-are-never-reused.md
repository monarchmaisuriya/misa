# 0001. Job ids are never reused

- Status: accepted
- Date: 2026-12-25
- Decided by: sign-off on option A (rebuild `jobs` with `AUTOINCREMENT`)
- Supersedes: none
- Related records: none
- Owner: the `misa-db` migrations and the `misa-jobs` queue
- Stakeholders: every part of Misa that holds a job id: chat, the Plugins and jobs page, the control routes for jobs
- Review when: a second table needs the same promise, or the `jobs` table is replaced

## Context

- A job is one row in the SQLite table `jobs`; its id is the row id. [verified: `crates/misa-db/src/migrations/20261223090300_jobs.sql`]
- `jobs.id` is `INTEGER PRIMARY KEY` without `AUTOINCREMENT`. SQLite then gives a new row the largest id present plus one, so deleting the row with the largest id frees that id. [verified: https://www.sqlite.org/autoinc.html section 2; Misa builds SQLCipher 4.20.0 on SQLite 3.54.1, per the crate `sqlcipher-src-420.0.0+sqlcipher-4.20.0-sqlite-3.54.1-libtomcrypt-1.18.2`]
- The 30-day cleanup `delete_finished_before` can delete the row with the largest id. [verified: `crates/misa-jobs/src/queue.rs:528`]
- Chat files and the jobs page hold job ids and act on them later. [verified: `crates/misa-engine/src/chat.rs:91-95`, `crates/misa-engine/src/routes/control.rs:1357`]
- A decision is needed because a reused id makes a button or a chat file act on an unrelated job with no error.

## Assumptions and unknowns

- Ids freed before the change are not remembered; the promise starts when the change ships. Check: none needed, this is a stated limit.
- SQLite keeps the largest id ever used in its own table `sqlite_sequence`. A copy of the database that leaves that table out loses the promise. The encrypt and decrypt path copies it. [verified: `sqlcipher_export` in `sqlcipher-src-420.0.0+sqlcipher-4.20.0-sqlite-3.54.1-libtomcrypt-1.18.2/sqlcipher/sqlcipher.c:114972-114979`] The recovery command for a damaged file does not. [verified: `copy_missing_tables_on` skips `sqlite_%` tables, `crates/misa-db/src/db.rs:566-598`]
- The per-insert cost of `AUTOINCREMENT` does not matter at Misa's job volume (104 rows on the user's database today, by a count from the control route for jobs). Check: the full test suite's timing stays the same.

## Decision drivers

1. Correctness: an id names one job for the life of the database.
2. The promise must not depend on each delete statement remembering it.
3. No change to features or stored job rows.
4. Low cost to build and to undo.

Driver 2 wins over driver 4 where they conflict.

## Options considered

| | A. `AUTOINCREMENT` on `jobs.id` | B. Cleanup never deletes the newest row | Keep as is |
| --- | --- | --- | --- |
| How it works | One migration rebuilds `jobs` and copies every row with its id | One extra condition in `delete_finished_before` | Nothing changes |
| How it serves each driver | 1 yes; 2 yes, SQLite enforces it; 3 yes; 4 medium | 1 yes today; 2 no; 3 yes; 4 best | 1 no |
| What it gives up | A table rebuild on stored data; slightly more work per insert | A rule held by convention; one row kept past 30 days | The promise |
| What it costs | 2 to 6 hours; a one-time rebuild of 104 rows | About 1 hour | None |
| When it fails | The migration fails at start: it rolls back and Misa refuses to start | A later delete omits the condition | The newest row is cleaned up while its id is still held |
| Why chosen or rejected | Chosen: serves driver 2 | Rejected: fails driver 2 | Rejected: fails driver 1 |

## Decision

We will declare `jobs.id` as `INTEGER PRIMARY KEY AUTOINCREMENT`, by one migration that rebuilds the table and keeps every row and index, because SQLite assigns ids and is the only layer that can promise an id is new. The queue's code does not change for this decision. The same commit also changed the queue for a separate fault, recorded under "Failed rows left behind" in `docs/2026-12-25-0924_jobs-without-a-model_rca.md`: queueing a key again deletes that key's failed or cancelled row, retry reports why it was refused, and the worker removes replaced rows at start. Not decided here: whether other tables should get the same promise.

## Consequences

- Good: no delete, present or future, can cause an id to be reused.
- Bad: the user's `jobs` table is rebuilt once at the first start of the new build. Each insert into `jobs` also updates a row in SQLite's `sqlite_sequence` table.
- Limit: after a recovery from a damaged database file, a recovered `jobs` table continues from the largest id still present, so an id deleted before the recovery can be given out again. Reconsider if recovery becomes a routine path.
- Can it be undone: an earlier build runs unchanged on the rebuilt table, so undoing the code is installing that build. Removing `AUTOINCREMENT` from the table would take another rebuild migration. Reconsider if inserts into `jobs` ever become a measured bottleneck.

## Transition

The migration runs inside one transaction at the first start of the new build: create the new table, copy all rows with their ids, drop the old table, rename, recreate the three indexes. If it fails, nothing changes and Misa does not start. Rollback is installing the earlier build. Nothing is retired. Details: `docs/2026-12-25-1145_job-ids-never-reused_plan.md`.

## How we will know it is followed

- A queue test deletes the newest finished job, queues another, and fails if the id repeats.
- A migration test runs the migration on the old table shape and fails if a row, a column value, an index definition, or a `CHECK` rule is lost, or if an id is reused afterwards.
