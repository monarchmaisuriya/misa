-- Durable background jobs. One row per job; the worker claims a queued row
-- by setting a lease, renews it while the handler runs, and finishes it.
-- Rows hold payloads and short results only, never recorded text.
CREATE TABLE IF NOT EXISTS jobs (
    id INTEGER PRIMARY KEY,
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
    finished_at INTEGER
);

-- At most one unfinished job per dedupe key.
CREATE UNIQUE INDEX IF NOT EXISTS jobs_dedupe_unfinished
    ON jobs (dedupe_key)
    WHERE dedupe_key IS NOT NULL AND state IN ('queued', 'running');

CREATE INDEX IF NOT EXISTS jobs_ready ON jobs (kind, state, run_after);
CREATE INDEX IF NOT EXISTS jobs_finished ON jobs (finished_at) WHERE finished_at IS NOT NULL;
