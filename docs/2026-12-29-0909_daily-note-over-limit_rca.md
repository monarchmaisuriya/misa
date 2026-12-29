## RCA: daily notes failed on every normal day

- **Bottom line:** the daily note was given more text than its model could read in its time limit. The caller now states how much it can read, and the records are chosen to fit.
- **Where we are:** fixed in 0.8.1 (2ffd769), released and installed.
- **Need from M:** nothing.

- **Impact:** no daily note for 2026-12-28 until it was rerun. Memory notes and skill drafts read only the first 200,000 characters of their period from 0.7.14 to 0.8.0.
- **Timeline:** 0.7.14 released 2026-12-27; failures at 18:00, 18:30 and 19:01 on 2026-12-28; found in the log the same night; 0.8.1 installed 2026-12-29.
- **Symptom -> mechanism -> root cause:** "note needs more than 128 requests" -> full screen text was listed each time anything on screen changed, giving 1.4 to 29 million characters a day -> nothing tied the amount collected to the time available.
- **Trigger:** the first normal working day after 0.7.14.
- **Structural fix:** `RecordSource::day_records` takes the most characters the caller can read. `MAX_SOURCE_CHARS` in `crates/misa-jobs/src/note.rs` is derived from `NOTE_TIMEOUT` and the measured time per section. `fit_day` in `crates/misa-engine/src/daily_records.rs` chooses calls first, then changed screen lines from every hour. `Recurrence test: no` for the amount of text. A much slower model can still run out of time, and then no note is saved.
- **Prevention:** tests cover the longest source against the time limit, calls that exceed the limit, short moments, and every hour being present.
- **Detection gap:** 0.7.14 was tested with synthetic days only. A run on a real day before release would have shown it.
- **Follow-up actions:** read the daily notes and the job log on 2027-01-05. Owner: the agent session doing the suggestion check on 2027-01-11, unless done earlier. Priority: medium.

## In plain terms

- **The problem:** the note tool tried to read every word shown on screen all day and gave up.
- **The fix:** it reads a fair selection from the whole day that fits the time, and says how much it read.
- **Closest software parallel:** a query with no limit, given one that matches its timeout.
