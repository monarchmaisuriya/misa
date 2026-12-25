-- A job id is never given out twice. Without AUTOINCREMENT, SQLite gives a new
-- row the largest id present plus one, so deleting the newest job handed its
-- id to the next job, and anything still holding the old id (a chat waiting
-- on its job, a window about to cancel or retry one) pointed at other work.
-- SQLite cannot add AUTOINCREMENT to an existing table, so the table is
-- rebuilt: every row keeps its id and every column its value.

CREATE TABLE jobs_new (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    kind TEXT NOT NULL,
    payload TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('queued', 'running', 'succeeded', 'failed', 'cancelled')),
    attempts INTEGER NOT NULL DEFAULT 0,
    max_attempts INTEGER NOT NULL CHECK (max_attempts >= 1),
    run_after INTEGER NOT NULL,
    lease_until INTEGER,
    dedupe_key TEXT,
    last_error TEXT,
    result TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    finished_at INTEGER,
    claim_token INTEGER NOT NULL DEFAULT 0
);

INSERT INTO jobs_new (id, kind, payload, state, attempts, max_attempts, run_after, lease_until,
                      dedupe_key, last_error, result, created_at, updated_at, finished_at, claim_token)
SELECT id, kind, payload, state, attempts, max_attempts, run_after, lease_until,
       dedupe_key, last_error, result, created_at, updated_at, finished_at, claim_token
FROM jobs;

DROP TABLE jobs;

ALTER TABLE jobs_new RENAME TO jobs;

CREATE UNIQUE INDEX IF NOT EXISTS jobs_dedupe_unfinished
    ON jobs (dedupe_key)
    WHERE dedupe_key IS NOT NULL AND state IN ('queued', 'running');

CREATE INDEX IF NOT EXISTS jobs_ready ON jobs (kind, state, run_after);

CREATE INDEX IF NOT EXISTS jobs_finished ON jobs (finished_at) WHERE finished_at IS NOT NULL;
