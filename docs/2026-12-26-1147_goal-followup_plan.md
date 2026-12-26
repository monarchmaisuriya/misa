# Follow a goal through completion in Misa

- Date: 2026-12-26 11:47
- Status: done (implementation, independent verification and signed package), full because this changes stored personal data and desktop behavior
- Repos: misa. Folders: crates/misa-engine, crates/misa-window, docs and workspace manifests. Files listed in Parts.
- Subagents: goals and integration, memory, follow-up, desktop, independent verification

## Task brief

- Goal: help a Mac user track launch blockers, return to the right conversation, and see a relevant check-in when a chosen file changes or a review comes due.
- Problem: the shared text cannot represent individual completion [verified: crates/misa-engine/src/goals.rs:9-37].
- Done means: synthetic end-to-end workflows, old files readable, independent review, workspace and release checks before publication and install.
- Scope: native goals, chat memory and recall, tasks, progress, schedules, selected local documents and notification controls. No external data flows or live test data.
- Constraints: build from v0.7.10, use existing encryption and runner consent. No monitoring by default.
- Assumptions: one saved conversation per goal. Only explicitly shared ordinary memory crosses chat boundaries. Deterministic checks keep document contents local and avoid model charges.
- Approved actions checklist
  - [x] Once, git switch -c goal-followup v0.7.10 (clean d26affe3f97005894d4a004b7a8d8c1d8fd33db2)
  - [x] Public package names and versions only, bash scripts/check-advisories.sh (14 known advisories, same as v0.7.10)
  - [ ] Once, publish v0.7.11 after checks and separate release clearance
  - [ ] Once, install v0.7.11 after checks and separate release clearance
- Release boundary: only reviewed paths on goal-followup, tag and publish v0.7.11, retain prior application for rollback and check health after installation. No default branch writes. The release record tracks deployment separately from this source snapshot.
- Questions: none for implementation once independent check passes.

## Context and problem

Someone tracking a Friday launch needs to know what remains, why progress changed and whether work is done. They can keep shared instructions and reopen a chat. They need an isolated record that can reject premature completion and remember what it already reported. Workflow reference [verified: ../docs/2026-12-26-1139_hi-harness-parity_research.md, Findings, H1-H5]. This is a native subset.

## Goals / Non-goals

After launch check on 2027-01-02 (target date) with a temporary profile. Success metric is two of two independent goals resumed with correct evidence after restart. Guardrail is zero wrong-scope recall or stale banners in delayed-delivery tests. No cross-device relay, new providers, remote channels, autonomous sending, approval inbox, chat branching, companion, model-written memory, background model calls or unrelated changes.

## What is true today

All crate references below use the v0.7.10 tree. E means crates/misa-engine/src, W means crates/misa-window/src. A sealed file uses the recorder's data key.

    Desktop -> local host + control bearer token -> control routes -> shared note
                                                -> Chat -> saved conversation -> selected runner
    Notifications -> queue -> call and quiet-hour checks -> macOS

- Window navigation lists Chat, Timeline, Calls and Notes [verified: W/app.rs:43, W/sidebar.rs:36-39]. Settings saves the existing text [verified: W/pages/settings_tests.rs:514].
- Window requests require local host and control token independent of agent reads [verified: E/server.rs:317-348,434-437]. ControlPlugin registers control_api. The note routes need RecorderControl.data_dir [verified: E/plugins.rs:89-101, E/server.rs:99-104,147-168, E/routes/control.rs:260-289].
- Chat routes list, create, reopen, delete, send, retry and stop. Chat creation writes under the chats lock. Loading uses a filename-safe id. The worker obtains shared goals before calling its runner. There is no stored per-reply context field [verified: E/chat.rs:74-114,136-184,242-250,291-325,396-410,473-481,601-610,663-675,734-741,821-840].
- New writes use the key if installed. Without it the primitive writes plain bytes. The recorder sets the key and the existing seal scan includes chats recursively [verified: crates/misa-db/src/sealed.rs:124-140, E/data_unlock.rs:53-56, E/seal_old_files.rs:16,95-128]. No separate keys.
- Notifications read global settings, meeting state and local time before the permission wait. Existing job deduplication covers unfinished jobs [verified: E/notifications.rs:58-91,185-196, crates/misa-jobs/src/queue.rs:197-236]. A cancellable queue service already runs for notes [verified: E/plugins.rs:77-86]. AppState may have no queue [verified: E/server.rs:93-96].
- Nothing found enforcing goal membership on chat delete or persistent per-event consumption on alert delivery [verified: E/chat.rs:601-610, E/notifications.rs:58-91]. Address both below.

## Options considered

|Aspect|Locked sealed collection|Database schema|Shared note|
|---|---|---|---|
|Mechanism|One atomic review and goal write|New transactional rows|Continue editing text|
|Fit|Uses chat file storage|More query capacity|Existing settings|
|Gives up|Large-scale queries|Simple rollback|Goal isolation|
|Estimated cost and risk|Hours, file contention|Days, migration risk|No cost, wrong outcome|
|Failure|Large collection|Rollback during migration|Independent completion|
|Evidence|E/chat.rs:156-184|docs/adr/0001-job-ids-are-never-reused.md|E/goals.rs:9-37|
|Completeness|9/10|8/10|3/10|

RECOMMENDATION: sealed collection because the review and schedule can advance together without changing the database.

## Decision

[decided] Preserve the shared text and normal Chat. An individual goal owns the only state that authorizes edits, completion and alerts. No model or file can declare completion. [decided] [Sealed goal collection](adr/0002-goal-state.md) avoids schema changes and limits rollback cost. Reject a new database and a shared note for the reasons above. [decided] Prefer a missed banner over duplicate delivery after an ambiguous macOS submission. Keep the review in the window.

## Cost and scope

Engineering hours are assumptions, no comparable measured hours available. Budget one working day per independent part, plus integration. Cut visual polish first. Do not cut isolation tests. Biggest variable is reuse of Mac build artifacts.

|Part|Best|Likely|Worst|
|---|---:|---:|---:|
|Goals and storage|2|4|7|
|Chat and memory|2|3|6|
|Review and alerts|3|4|8|
|Window|3|5|8|
|Integration|2|4|8|

Total 12 to 37 person-hours. Control, Chat, the notification worker and desktop consume this state. Review the first four changes independently against the contracts below, compile the engine together because its modules reference each other. Rollback limits below.

## Design

    User -> Misa (changed) <- selected local document (new, untrusted bytes)
                 | -> macOS alerts (changed, generic)
                 | -> existing runner on explicit chat only (changed context)
    Window (changed) | control token boundary | engine
        -> objectives (new) -> sealed state (new)
        -> Chat (changed) -> memory and recall (new)
        -> control service (changed) -> followup (new) -> queue -> notify (changed)

### Contracts and ownership

All names in this section are new proposals except those identified in What is true today. Use existing local host and control middleware. No agent API. Register GET and POST /control/objectives in control_api. Service runs only with recorder data and queue, under ControlPlugin cancellation. A missing recorder refuses requests. Missing queue disables scheduled work. Keep network and model operations outside the file lock.

- GET returns {goals:[Goal]}. POST returns one Goal. Each Goal has id (server-created lowercase canonical UUID) and chat_id (goal- followed by that UUID), revision (positive integer), title, constraints, criteria, status (active, paused, completed), tasks, updates and followup. Task has id, title, state (todo, doing, blocked, done), evidence. Update has at_ms, kind, text, evidence. All time fields are Unix milliseconds.
- POST action create takes request_id (one canonical lowercase UUID v4 per draft), title (1 to 160 characters), criteria (1 to 1000) and constraints (0 to 2000). Every other action requires id and revision. Validate trimmed strings, unknown actions and states at entry. Reject stale revision with 409. Reuse the saved draft id on retry under the collection lock. An identical replay returns the existing goal and provisions its missing chat. Changed fields return 409. No blind create retry. Disable pending submission and reload on uncertain result.
- edit takes the same fields as create. add_task takes title (1 to 240). task takes task_id, state and evidence (up to 1000, required for done). progress and decision take text (1 to 2000) and optional evidence (up to 1000). complete requires confirmed true, text and evidence within those limits, explicit confirmation against displayed criteria and at least one task, all done with evidence. This checks a human attestation, not the truth of its content. pause freezes changes except resume. completed is final. Display done count and remaining blockers. Record timestamped progress. Keep latest 100 automatic reviews and all user updates.
- objectives::list and for_chat read the sealed collection. objectives::mutate takes a goal id and closure, serializes read-modify-write via misa_config::with_lock on a dedicated lock in the data root [verified: crates/misa-config/src/user_config.rs:895-905]. Bump revision only on change. Never replace corrupt data. Save before chat::ensure_chat, which creates only missing conversations on create or list recovery. Never nest locks. Check canonical chat identity before use. Block linked deletion, inactive send, retry and edits. Check status again before runner dispatch. Already sent requests can finish.
- Goal.prompt supplies only selected title, constraints, criteria and bounded task/progress context. Exclude file paths, hashes and automatic event details. On ordinary chats keep existing shared goals. GET /control/chats/:id/memory returns scope (shared or goal), memory and optional objective_status. POST accepts scope, expected prior text, memory (0 to 4000), confirmed true. Reject missing confirmation, wrong scope, stale, inactive or busy writes. Show shared scope before consent. Empty clears future memory only. Assistant messages add optional recalled {scope,memory,goals} with exactly injected strings for both local and command runners. Legacy replies show unavailable. Chat summaries add optional objective_status. No rewriting historical quotes or daily notes. Treat context as data. Preserve existing cloud confirmation.
- Only canonical goal-UUID chat ids qualify. Require exact stored identity and association on every operation including queued work. Missing goal means unavailable and read-only, never shared. Keep legacy id rules unchanged [verified: E/chat.rs:136-137,187-199]. New side files chats/objectives.json, chats/memory.txt and chats/memory-<goal id>.txt do not match the old chat filter. Inactive goal memory is read-only.
- POST action followup requires settings {next_review_ms,repeat_minutes,watch_path,alerts} inside Goal.followup, plus read-only watch_error alongside settings. Defaults null (no due time, repeat or watch) and false. Require repeat 1 to 525600 minutes with due date or reject. No zero or empty path. followup::configure sets a baseline. followup::on_edit invalidates pending alerts after other actions and resets baseline on resume.
- followup::run checks startup and every 60 seconds while running. Merge missed intervals and simultaneous file events. Generate an actionable review from remaining tasks, blockers, progress and trigger evidence. Advance due time and hash with review under the same lock. No initial file alert. One absolute, explicitly selected local regular file per active goal, maximum 2 MiB. Reject symlink traversal, nonlocal volume and cloud placeholders before content read. Hash bounded bytes only. Record a missing source once, continue schedules. Never store, send, prompt or log file content. Use platform checks [verified: MacOSX.sdk/usr/include/sys/fcntl.h:159, stat.h:359, mount.h:222].
- Persist deduplication token, expiry 24 hours from due/change, enqueue status and review. Queue only a goal id and an opaque alert token. Never persist a title or body for goal jobs. Recheck token, current work, pause, opt-ins, expiry, global settings and call/quiet holds at delivery including permission delays. Claim once before system submission. Construct generic text only after a successful final claim. No retry after ambiguous delivery. Review remains if notifications disabled or denied.

### Compatibility and recovery

|Item|Today|After|Status|Why|Evidence|
|---|---|---|---|---|---|
|Ordinary Chat and global note|Shared note|Same plus optional approved text|compatible addition|Old chats reopen|E/chat.rs:785-840|
|Individual goals|No field in shared text|Separate files|new|No text conversion|E/goals.rs:9-37|
|Alerts|Queued title and body|Mandatory token for identifier-only goal jobs|compatible addition|Old workers reject goal jobs, ordinary jobs unchanged|E/notifications.rs:58-91|

Expand on first save only. No dual writes, backfill, reader switch or contraction because old records retain their meaning. Never run mixed writers. A database backup alone excludes these files [verified: E/cli/backup.rs:14-47]. Stop writers before preserving the complete encrypted chats folder and secure the key recovery code separately. Restore the whole folder with the same key. Recovery validates the first sealed file when no encrypted database exists [verified: E/cli/mod.rs:1223-1231, E/data_unlock.rs:30-36]. No key changes. Mac recorder loads key before recording [verified: E/bin/misa-engine.rs:470-476]. Use keyed tests, never live profiles.

### Operational and interface checklist

- Security boundaries: reject agent tokens and hostile hosts. Reject stale revisions, replayed tokens and malformed ids. Timestamp changes and preserve evidence for disputed updates. Minimize leaks with sealed files, generic banners and scoped prompts. Bound reads and fields to prevent resource exhaustion. Reject untrusted file types and never execute content. Exercise each rejection below.
- Goal engine owns transitions once. Chat owns context and consent. Followup owns the review decision. Notifications authorize final delivery. Remove the feature by disconnecting service, page, routes and prompt additions together. Preserve data and the old route test [verified: crates/misa-engine/tests/control_route_test.rs:778-790].
- Doing a task, following orchestrator references/design/craft.md and design/pages.md. Append Goals after Notes, Cmd+5. List then detail with status, evidence beside tasks, pause/resume, completion form, review settings, file picker, alerts and Open conversation. Keep shared settings. Use existing typography, theme, spacing and buttons. No imagery or repeated cards. Reload on open and explicit refresh. Preserve stale drafts and show errors. Show loading, first action when empty, saved state, inactive reasons and finality before completion. Chat shows consent and recalled context per answer. Test keyboard, focus, contrast, zoom and labels toward WCAG 2.2 AA, narrow and wide in both themes.
- User text and recall retained locally with saved chats until removed, including old snapshots after memory edits. Only deliberate Chat use shares prompt context with selected runner. No new telemetry. Inspect review history, watch_error and job status. Any stale banner or wrong context stops rollout.
- Assume 20 goals and one small document per goal. Target list under one second and review within two polls on a healthy, awake Mac. Worst normal scan 40 MiB. Assume small text documents, reject larger files. Retain 100 automatic entries to bound repeated reviews. Reconsider indexing if list target missed. Target 99 of 100 synthetic load requests within budget. Pause release if missed. Aim for restart recovery within two minutes, potential last write loss on power failure, no guaranteed disk recovery. Experiments n/a, no split audience.
- Edge cases in parts: cheap field checks prevent invalid save. Locking and version checks cost moderate effort to prevent lost updates. Partial creation repairs on reload. External runner timeouts retain Chat retry. Missing file is visible. Polling may miss changes reverted between samples. Need Mac build tools, temporary keyed fixtures, existing queue and local preview from engineering. No new dependency.

## Risks and mitigations

|Risk|Likelihood|Impact|Mitigation|Signal|
|---|---|---|---|---|
|Deleted link or incomplete restore|Low|Wrong context|Reserve ids, refuse missing links and deletion|Unavailable summary|
|Duplicate or late alert|Medium|Unwanted interruption|Persistent token and final claim|Delayed test count|
|Mac crash after claim|Low|Lost banner|Keep review|Review without banner|
|Corrupt store|Low|Goals unreadable|Refuse rewrite, restore complete folder|Load error|
|File replacement|Medium|Unwanted access|Recheck file each poll|Watch error|

## Acceptance criteria

- Given old data, when upgrading and reopening, then chat and shared text survive. Given two goals, when reopening, then only their own conversations and memory appear.
- Given open tasks or missing evidence, when finishing, then reject. Given all done with evidence, when confirming, then freeze the goal. Given pause, when a check is due, then suppress it until resumed.
- Given approved shared memory, when editing it after a reply, then new ordinary replies see edits and the old reply keeps the prior snapshot.
- Given disabled monitoring, when a file changes, then no read. Given one selected file, when its bytes change, then one review persists across restart within two healthy polls.
- Given delayed notification, when expired, superseded, paused, completed or disabled, then zero submissions. Otherwise submit at most once after holds clear.
- Given a restored keyed folder, when reopened, then recover records and reject the wrong key. Given 20 goals, when listing 100 times, then at least 99 complete under one second.

## Rollout and rollback

|Stage|Exposure and action|Duration and exit|Abort|
|---|---|---|---|
|Fixture|Engineering, cargo test --workspace --locked|Until suite and preview pass|One unexpected failure|
|Local candidate|Release operator, cargo build --release --locked and bundle checks per docs/release.md:70-99|Until independent checks pass|One mismatch|
|Publication and install|Release operator only after clearance, v0.7.11 per docs/release.md|Check first launch then day seven|One leak, duplicate or loss|

No temporary flag. Per-goal watch and alerts stay opt-in. Stop new builds before returning to v0.7.10. Keep a complete encrypted copy before downgrade. Old readers skip reserved ids, but ordinary writes can lose new snapshots. Leave affected chats untouched and ship a corrected reader before writing again. Delivered banners and already submitted prompts cannot be recalled. No automatic cleanup of saved data.

## Parts

Paths relative to crates/misa-engine/src (E), crates/misa-window/src (W) and crates/misa-engine/tests (T).

|Path|Operation|Reason|
|---|---|---|
|E/objectives.rs, E/objectives/tests.rs, T/objectives_store_test.rs|create|Goal collection and gates|
|E/lib.rs, E/server.rs, E/plugins.rs, T/control_route_test.rs|change|Modules, control, service and tests|
|E/chat.rs, E/chat/tests.rs, T/chat_route_test.rs, T/sealed_notes_chats_test.rs|change|Context, scope and restore checks|
|E/chat/memory.rs|create|Approved memory|
|E/followup.rs, E/followup/tests.rs|create|File and timer checks|
|E/notifications.rs|change|Delivery guard|
|W/app.rs, W/sidebar.rs, W/pages.rs, W/recorder.rs, W/pages/chat.rs|change|Navigation, UI and tests|
|W/pages/goals.rs|create|Goal workflow|
|crates/misa-window/assets/tailwind.css and tailwind.hash|change|Built styles|
|Cargo.toml, crates/misa-window/Cargo.toml, Cargo.lock, README.md, docs/release.md|change|Version and operating instructions|
|This plan and docs/adr/0002-goal-state.md|create|Record contract and rollback|

### Goals and integration points
- [x] Pin failing control tests for authorized creation and concurrent stale updates, agent denial, invalid inputs, completion, recovery and corruption. Pass with the store, router and service wired. Verify list budget and record field limits.
### Chat and memory
- [x] Fail then pass ordinary and isolated chat tests including retry, missing link, unconfirmed save and old snapshots. Show keyed recovery and downgrade filters with synthetic files. Document memory scope.
### Review and alerts
- [x] Fail then pass deterministic schedule, selected-file mutation, no-read default, symlink and size checks, restart and stale delivery tests. Confirm no document contents in state or queue. Test that the v0.7.10 decoder rejects goal jobs without title and body and ordinary jobs still work. Document limits.
### Desktop
- [x] Fail then pass navigation, stale draft, opt-in, memory and inactive controls with synthetic recorder. Verify browser and available native preview. Record unchecked states.
### Integration
- [x] Run workspace checks, review diff and release docs, confirm synthetic end-to-end results and independent verdict. Preserve backup instructions and known limitations. Track distribution separately in the release record.

## Independent check

independent, present as is. Passed fidelity, accuracy, scope, ownership, sequencing, completeness, verification, precision, readiness, outcome, quality, cost and readability. Recovery finding fixed in contracts and tests required: queue goal_id and token only. ADR passes all criteria. Backup note accepted, preserve full folder offline. No contests.

## Changes made

- Desktop: goal and memory views, isolated drafts, stable creation ids, explicit local document and alert controls. Desktop tests and build passed. Browser checks covered light mode at 320px and dark detail at 1200px. Native synthetic startup reached goal and chat reads. Forward Tab traversal and Space on alert and context controls passed in the synthetic browser. Native interaction, reverse Tab and the visual focus ring remain unverified.

- Revised creation for lost responses. Require a stable request_id from the desktop using the already locked UUID dependency. A new draft gets a different id even for the same title. Control tests cover restart after partial creation and concurrent retries.

- Goals and integration points: reserved chat prefix, encrypted collection, revision checks, service wiring and completion gates. Create originally returned 404. Added the control route. A damaged chat caused 500 on list and restored zero repeats were accepted. Check only missing chat entries for repair and validate schedule on load. Control startup exercised an overdue check and a changed file together.
- Chat and memory: shared consent and isolated recall, ordinary chats remain available with broken goal metadata. Legacy filter and decoding checked with synthetic data.
- Version and docs: bumped only the workspace package versions, documented complete encrypted folder preservation and recovery instead of relying on database export.

VERIFY: ran cargo test -p misa-engine --locked --lib --test control_route_test --no-fail-fast objectives -- --nocapture: PASS (exit 0, 4 unit and 6 route tests, 20 goals 100 route reads p99 56.980709 ms).

VERIFY: ran cargo test -p misa-engine --locked --test objectives_store_test -- --nocapture: PASS (exit 0, 1 test, 20 restored encrypted goals 100 store reads p99 6.699833 ms).

- Follow-up: schedules, selected file events, pause baselines and generic delivery with a final claim. Synthetic callbacks covered opt-out, expiry, new holds and replay. Native permission prompts were not used.
- Preflight: package list unchanged apart from workspace versions and one reference to existing uuid. Offline generated licence content unchanged. Registry scan matched the previous 14 advisories across 1084 packages. The scan excludes 25 local and 5 git entries. Corrected the build-time paste dependency in release documentation. The first shell wrapper used a reserved name, so the corrected wrapper captured the advisory script result (exit 1, advisories found).

VERIFY: ran cargo test --offline --locked -p misa-engine --lib --test control_route_test --test objectives_store_test --test chat_route_test --no-fail-fast -- objectives goal_memory twenty_keyed --nocapture: PASS (exit 0, 7 goal control tests including create retries, encrypted reads p99 1.034292 ms).

- Final checks: cargo test --workspace --locked passed 3298 tests, 98 ignored. All 26 build inputs matched before and after the reviewed release build. cargo build --release --locked passed. The signed application, window and both helpers passed codesign --verify --deep --strict, both application versions matched 0.7.11 and the command reported misa 0.7.11. Bundled licence files matched source. No live notifications or real data were used.

## Open questions

None. Independent code review passed after fixing lost create responses, draft and microphone isolation, corrupt metadata handling and delayed delivery checks.
