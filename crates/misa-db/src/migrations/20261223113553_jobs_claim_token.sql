-- Each claim gets a number that only goes up, and every write by the worker
-- that claimed the job must name it. `attempts` cannot serve: a retry resets
-- it and a release lowers it, so an old claim could match a new one.
ALTER TABLE jobs ADD COLUMN claim_token INTEGER NOT NULL DEFAULT 0;
