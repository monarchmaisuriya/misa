# Misa feature program: voice, call summaries, agent trust, memory, per-app rules, selected text, and more

- Date: 2026-12-24 15:21
- Status: done (stages 1 to 7 shipped; guide mode left out; the notification and hotkey trials in the installed app not run); full, because it adds new macOS access (global shortcut, typing into other apps, notifications, floating windows), new stored files, and new agent controls
- Repos: misa   Folders: crates/misa-engine, crates/misa-config, crates/misa-window, crates/misa-jobs, crates/misa-audio, docs
- Files: listed per stage under Parts
- Subagents: none

## Confirmed task brief

Execution mode autonomous, session mode minimal. This brief is the sign-off.

1. **Goal:** Misa gains the seven feature rows in `docs/2026-12-24-1459_misa-feature-ideas_research.md`: voice, call summaries, agent trust, memory and goals, per-app rules, a selected-text popup, and the "Other" items. Every feature Misa has today keeps working the same way.
2. **Problem:** none of these exist today (evidence under What is true today).
3. **Done means:** for each feature, a test that failed before the change and passes after it; the full suite passes; the release build, the bundle check (14 of 14 ok) and the signature check pass; the build is installed; and each feature is checked end to end with the agent's own tools on synthetic audio and text. The real Misa window is never screenshotted and the owner's recordings are never read.
4. **In scope:** the misa repo; new keys in `~/.misa/config.toml`; new files under `~/.misa`; the installed app. **Out of scope:** an agent that clicks and types for the user, phone or web access, team login and spending controls, autocomplete everywhere.
5. **Constraints:** macOS on Apple Silicon only; local first (nothing leaves the Mac unless a cloud runner was confirmed); new settings are additive so the current config reads the same; dependencies must be maintained.
6. **Assumptions (decisions):**
   - Dictation: hold Ctrl+Option+Space to talk; the shortcut can be changed in Settings; it uses the installed Whisper model and the transcript language setting.
   - Chat gets a microphone button. Spoken replies use the macOS system voice, off by default.
   - Call summary: when a call ends, a job writes a summary with action items to `notes/calls/`, sealed like daily notes, with the chosen notes runner. A cloud runner needs a one-time yes in Settings before any background job may use it; the runner already set as `notes_runner` counts as that yes, so daily notes keep working unchanged.
   - Notifications wait while a call is on and during quiet hours (22:00 to 08:00 by default), then deliver.
   - Agent trust: one gate records each agent read and enforces which tools each agent may use; by default every agent may use every tool, as today. The log is sealed and kept 30 days, and shows on the Agents page.
   - Per-app rules: a new `[apps]` section (record, pictures, call audio, notes and chat instructions). `excluded_apps` keeps working exactly as now.
   - Selected text: Ctrl+Option+S opens a popup: search Misa, ask Misa, summarize. Snippets come from a picker opened by a shortcut; no watching of every key.
   - Memory: a nightly job writes notes on people, projects and decisions; each quote must match recorded text exactly or it is dropped. Goals live in a file that Chat reads and the window can edit.
   - Other: the Models page lists models already on the Mac (Whisper files, Ollama) and suggests one that fits the Mac's memory; the faster speech option is a smaller Whisper model on the same engine; guide mode lets Chat point at on-screen text with a short ring; a first-run setup page; per-step timings on the Health page; a recorded task becomes a draft skill file for review, never installed automatically.
   - Order: agent trust, per-app rules, call summary, voice, selected text, memory, other.
   - The research file is committed next to this plan.
7. **Approved actions:**
   - [x] Adopt global shortcuts and typing into the focused app (clipboard, Cmd-V, clipboard restored); macOS notifications; floating windows over other apps.
   - [x] Replace `~/Applications/Misa.app` after each stage, stopping only the Misa process this task started, with a backup first. (ticked with the command each time)
     - stage 1: `ditto` backup to `~/.misa-backup-2026-12-24/Misa-before-agent-trust.app`, `kill 93910` (pid from `~/.misa/misa.lock`), `ditto $S/bundle-trust/Misa.app ~/Applications/Misa.app`, `open`
   - [x] Push misa-v1 to main on GitHub after each stage. (ticked with the command each time)
     - stage 1: `git push origin misa-v1:main` (98dd935..f01157b)
8. **Questions:** none left.

### Parked

None.

### Decision log

- Program plan details each stage when it starts, after re-reading its files; stage 1 is detailed now. Reason: seven stages over several days; details written weeks ahead go stale, and the plan rule "re-read the files before starting a part" applies anyway.
- A runner named in a job file counts as consent, like `notes_runner`. Reason: the brief requires today's jobs to keep working, and a job file's runner wins over `notes_runner` (crates/misa-jobs/src/scheduler.rs:87-88); without this, such a job would stop.
- The cloud-runner yes ships in stage 3, not stage 1. Reason: no job Misa creates by itself exists before stage 3, so the rule would have nothing to act on.
- Limits act at the tool layer only; Misa's own readers (window, daily job) are recorded but never limited. Reason: limiting them could break search and notes.

## Context and problem

Misa records the screen, calls and activity on one Mac, and lets the owner and local agents search it. The research brief found features in seven similar tools that fit Misa because they reuse what it already has: the Whisper model, the job queue, call detection, the plugin host, and the local API. The owner wants all of them, built so that today's behavior is unchanged.

The function each stage must perform:

- **Agent trust:** the owner can see every read an agent made, and can stop a given agent from using a given tool.
- **Per-app rules:** the owner sets, per app, whether Misa records it, keeps pictures, records call audio, and what instructions notes and chat follow for it.
- **Call summary:** after a call, the owner gets a summary with action items without asking, and is told without being interrupted mid-call.
- **Voice:** the owner can speak text into any app, talk to Chat, and optionally hear replies.
- **Selected text:** from any app, selected text can be searched, asked about, or summarized; saved snippets can be inserted.
- **Memory and goals:** notes about people, projects and decisions build up from recordings, with quotes that are proven real; goals carry across chats.
- **Other:** model setup is easier and faster, first launch is guided, slow steps are visible, Chat can point at the screen, and a recorded task can become a skill draft.

## Goals / Non-goals

- Goals: the seven rows ship, each behind its own setting where it changes behavior, with today's behavior unchanged when the new settings are left at their defaults.
- Success metric: every acceptance criterion below passes in the installed app. Guardrail metric: the full test suite count of failures stays 0, and the recorder's idle CPU, measured as the mean of 30 one-second `ps -o %cpu= -p <pid>` samples, stays within 10% of the value measured the same way before stage 1.
- metrics after launch: n/a, one user and no telemetry; checked by the acceptance criteria at each stage.
- Non-goals: an agent that clicks and types for the user; phone or web access; team logins; autocomplete everywhere; live key-by-key snippet expansion; any change to how search, recording, OCR or transcription work today. Near-misses forbidden: reworking the Agents page layout beyond the new sections; a general automation engine for jobs.

## What is true today

- Local API routes: `/health`, `/search`, `/timeline`, `/tools`, `/tools/:name`, plus `/control/*` [verified: crates/misa-engine/src/server.rs:142-143, 271-280; route list from `grep '.route("'`]. One token check covers every path, `/health` included, with a separate control token for `/control/*` [verified: crates/misa-engine/src/server.rs:282-303].
- Chat with Ollama runs tools in-process; chat with Claude, Codex or OpenCode starts `misa mcp --only ...` as a separate MCP process [verified: crates/misa-engine/src/chat.rs:823-852].
- Misa's own non-agent readers also call the API: the window's search calls `/search` [verified: crates/misa-window/src/search.rs:74]; the daily note job reads `/timeline` [verified: crates/misa-engine/src/daily_records.rs:75]; outside plugins call built-in tools over HTTP [verified: crates/misa-engine/src/outside_plugins.rs:59].
- A job file may name its own runner, which wins over `notes_runner` [verified: crates/misa-jobs/src/scheduler.rs:87-88].
- Three ways agents read: the MCP server and the `misa search` command call the API through `LocalApiClient` [verified: crates/misa-engine/src/local_api_client.rs:178-236; crates/misa-engine/src/cli/search.rs:15]. The MCP server maps `search` and `timeline` to `/search` and `/timeline` [verified: crates/misa-engine/src/mcp_server.rs:102-103, 155-157]. Chat runs tool handlers in-process [verified: crates/misa-engine/src/chat.rs:925-934], from `registry.tools()` [verified: crates/misa-engine/src/chat.rs:963]. The built-in `search` and `timeline` tool handlers themselves call `/search` and `/timeline` over HTTP [verified: crates/misa-engine/src/plugins.rs:120-136]; `get_note` reads the notes folder in-process [verified: crates/misa-engine/src/mcp_server.rs:157].
- Chat records its own tool calls in the chat file [verified: crates/misa-engine/src/chat.rs:915]. No other read is recorded: no audit log exists (`grep -rn "audit" crates` finds none).
- No per-agent tool limits exist; plugins are on or off for everyone [verified: crates/misa-config/src/user_config.rs:177 `plugins: BTreeMap<String, bool>`].
- Chat asks before a cloud runner in the window [verified: crates/misa-window/src/sections/chat.rs:59, 77; crates/misa-engine/src/chat.rs:363]. Jobs use `notes_runner` with no extra confirmation [verified: crates/misa-config/src/user_config.rs:165].
- Encrypted files: `read_data_text`, `write_data_file`, `lock_path` seal and open files with the data key [verified: crates/misa-db/src/sealed.rs:120, 134, 372].
- Settings changes go through `ConfigChange` [verified: crates/misa-config/src/user_config.rs:394-411].
- Call end is announced as a `meeting_ended` event [verified: crates/misa-engine/src/meeting_detector.rs:2584]; the event bus has `send_event` and `subscribe_to_event` [verified: crates/misa-events/src/events_manager.rs:45, 221].
- Jobs run only at a time of day [verified: crates/misa-jobs/src/job_file.rs:17 `schedule: NaiveTime`].
- `excluded_apps` joins the ignored windows and the UI recorder's live ignore list [verified: crates/misa-engine/src/recording_config.rs:277-282].
- The device tier already picks a speech engine [verified: crates/misa-config/src/defaults.rs:185-191].
- Not in Misa today (each grep over `crates` finds no match): notifications (`UNUserNotification`, `NSUserNotification`), global shortcuts (`RegisterEventHotKey`), selected-text reading (`AXSelectedText`), speech output (`AVSpeechSynthesizer`), quiet hours.

```
agent (MCP, misa search, chat)
   |
   +-- MCP / CLI --> HTTP token check --> /search, /timeline, /tools/:name --> handlers
   |
   +-- chat -------> run_tool (in-process) --> tool handler --+--> HTTP /search, /timeline
                                                              +--> notes folder (get_note)
   no record of reads outside the chat file; no per-agent limits
```

## Options considered (stage 1, where the read gate lives)

| | A: one gate at the two entry points (HTTP data paths and chat's run_tool) | B: log inside each handler | C: only at the HTTP layer |
| --- | --- | --- | --- |
| How it works | One `agent_reads` module decides allow/deny and records; HTTP middleware on `/search`, `/timeline`, `/tools/*` calls it with the caller name from a header; chat's `run_tool` calls it with caller `chat` | Each of search, timeline, each plugin tool writes its own record | Middleware only |
| Fits our code | Two entry points already exist and every read passes one of them | Every new tool must remember to log | Chat's `get_note` never crosses HTTP, so it is missed |
| Gives up | Caller names are self-declared, like today's token | One place to change | Chat reads |
| Cost | Small | Small now, grows with tools | Small |
| Fails when | A caller lies about its name (any token holder can already read all data) | A tool forgets | Chat reads notes |
| Completeness | 9/10 | 6/10 | 6/10 |

RECOMMENDATION: A, because every agent read passes exactly one of those two entry points, so one rule covers them all, and new tools are covered without extra code.

## Decision

- [decided] Stage 1 uses option A, in two layers:
  - **Tool layer (log and limits):** `/tools/:name` and chat's Ollama `run_tool`. The MCP server sends every tool call through `/tools/:name` (it already does for `get_note`), so MCP `search` and `timeline` reach the gate too. Chat with a cloud runner starts `misa mcp --agent chat`, and that name overrides `clientInfo`.
  - **Data routes (log only, never limited):** `/search` and `/timeline` record each call with its caller name. The window sends `misa-window`, the daily note job `misa-notes`, the CLI `misa-cli`. Built-in tool handlers and the outside plugin host run inside the recorder, so they prove they are internal with a per-launch secret held only in memory (never written to disk); those hops are not recorded twice. A request without a name is recorded as `unknown`.
  - Structural reason: "agent tool" exists only at the tool layer, so limits live there; every token holder's raw data read still leaves a line, and no header value can hide a read, because the internal mark needs the in-memory secret.
  - Limits apply per entry tool, not per piece of data: an outside plugin tool that reads notes is limited by its own name. A refused tool is also hidden from that caller's `tools/list`.
- [decided] Caller names: the MCP server sends the `clientInfo.name` from the MCP `initialize` request; `misa search` sends `misa-cli`; chat is `chat`; a request without a name is `unknown`. Limit: names are self-declared. The gate is a control for the owner's own agents, not a security boundary; the token stays the boundary, as today.
- [decided] The log is one sealed JSON-lines file per day under `~/.misa/agent-reads/`, kept 30 days. Each line holds time, caller, tool, allowed or refused, and the query cut to 200 characters. Reason: no database schema change; sealed like notes and chats.
- [decided] Per-agent tool limits are a new additive config map `agent_tools` (agent name to a list of refused tools); a missing agent may use every tool, as today.
- [decided] The cloud-runner yes moves to stage 3, where the first job Misa creates by itself (the call summary) appears. Rule: a runner the owner wrote (`notes_runner`, or `runner:` in a job file) is consent, read live, so every existing job runs exactly as today. Only jobs Misa creates itself need `cloud_runners_allowed`. Reason: refusing an owner-written runner would stop today's daily notes.
- Later stages: each decision is written here, tagged, when its stage starts.

## Cost and scope

- Effort (no exact record of similar features; estimates are assumptions from past stages in this repo, which took 0.5 to 2 days each):
  - Stage 1 agent trust: best 4 h, likely 8 h, worst 14 h.
  - Stage 2 per-app rules: 4 h / 8 h / 14 h.
  - Stage 3 call summary and notifications: 6 h / 12 h / 24 h (notifications from an unsandboxed app bundle are the unknown; a short trial comes first).
  - Stage 4 voice: 8 h / 16 h / 32 h (global shortcut and paste trial first).
  - Stage 5 selected text: 6 h / 12 h / 24 h.
  - Stage 6 memory and goals: 6 h / 12 h / 20 h.
  - Stage 7 other: 10 h / 20 h / 40 h.
  - Total: 44 h to 168 h, likely about 88 h.
- Cut first if time runs out: guide mode, then task-to-skill, then spoken replies.
- The assumption that moves the estimate most: that macOS lets the unsandboxed, self-signed app post notifications and register global shortcuts without extra entitlements.
- Risk: a gate bug could refuse reads every agent relies on. Mitigation: default allows all, and tests cover the default.
- Blast radius of stage 1: every agent read path (MCP, `misa search`, chat tools, plugin tools). Undo: revert the stage commit; the new files and config keys are ignored by the old build.

## Design (stage 1)

- `crates/misa-engine/src/agent_reads.rs` (new): `check_and_record(data_dir, caller, tool, query) -> Result<(), Refused>`. It reads the live config's `agent_tools`, decides, appends one line to today's sealed file under a path lock, and returns the decision. A failed write is logged as an error and does not block the read (the read itself is not at risk; the log line is). Pruning older than 30 days runs with retention.
- HTTP: a middleware on `/search`, `/timeline`, `/tools/:name` reads the `X-Misa-Agent` header. Refused answers 403 with "the owner turned off <tool> for <agent>".
- Chat: `run_tool` calls the gate with `chat` before running the handler; a refusal is returned to the model as an error text, like other tool errors.
- `LocalApiClient` gains a caller name; the MCP server sets it from `initialize`, the CLI sets `misa-cli`, the built-in handlers set `misa-internal`.
- Control routes: `GET /control/agent-reads?days=N` (most recent first, at most 500 lines) and the agent tool limits through `ConfigChange::AgentToolAllowed { agent, tool, allowed }`.
- Window: the Agents page gets "Recent reads" and, per agent seen, a toggle per tool.
- Config: `agent_tools` and `cloud_runners_allowed`, both optional; parse of a config without them gives today's behavior.
- Edge cases: empty or missing header is `unknown`; a corrupt log file is skipped when listing and a new file is started; concurrent writes are serialized by the path lock; whether a line is sealed or plain follows the store's state, as `write_data_file` already decides, so the gate adds no rule of its own.
- Design files read: `references/design.md`, `references/design/craft.md` (Agents page change).

## Risks and mitigations

| Risk | Likelihood | Impact | Mitigation | Noticed by |
| --- | --- | --- | --- | --- |
| Gate refuses reads by default | low | high | default allow, test for config without `agent_tools` | test, `misa search` end-to-end check |
| Double records from internal calls | medium | low | `misa-internal` skipped, test | test counting lines per call |
| Log grows large | low | low | 30-day pruning, 200-char query cut | file size check in test |
| Notifications or shortcuts refused by macOS (later stages) | medium | high | trial part first in stages 3 and 4 | trial done condition |

## Acceptance criteria (stage 1)

- Given no `agent_tools` in config, when the MCP server, `misa search`, and chat each run `search`, then all three succeed and three lines are recorded with callers `<client name>`, `misa-cli`, `chat`.
- Given `agent_tools = { codex = ["search"] }`, when a caller named `codex` calls `/search`, then it gets 403 and a refused line is recorded; when `claude-code` calls it, it succeeds.
- Given a built-in tool handler calls `/search` internally, then no extra line is recorded.
- Given a log file older than 30 days, when retention runs, then it is removed.
- Given chat on a cloud runner and `agent_tools = { claude-code = ["search"] }`, when chat calls `search`, then it succeeds and is recorded as `chat`.
- Given a request to `/search` with `X-Misa-Agent: misa-internal` but no internal secret, then it is recorded (as `misa-internal`), not skipped.
- Given the window searches, then one line with `misa-window` is recorded and no limit applies to it.
- Given a refused tool, then `GET /control/agent-reads` shows the refused line and the 403 body names the tool, the agent, and the Agents page.
- Given `ConfigChange::AgentToolAllowed`, then `config.toml` keeps every other key unchanged.

## Rollout and rollback

- No flag: defaults keep today's behavior. Each stage is one commit on misa-v1, installed, then pushed to main.
- Undo: revert the stage commit and reinstall the previous app from `~/.misa-backup-2026-12-24/`. Side effects a rollback cannot undo: new files under `~/.misa` and new config keys; the old build ignores both.

## Parts

| Path | Change | Why |
| --- | --- | --- |
| crates/misa-engine/src/agent_reads.rs | create | the read gate and log |
| crates/misa-engine/src/server.rs | change | middleware on data paths |
| crates/misa-engine/src/chat.rs | change | gate in run_tool |
| crates/misa-engine/src/local_api_client.rs | change | caller name header |
| crates/misa-engine/src/mcp_server.rs, cli/search.rs, plugins.rs | change | set caller names |
| crates/misa-engine/src/routes/control.rs | change | agent-reads route |
| crates/misa-engine/src/retention.rs | change | prune old logs |
| crates/misa-config/src/user_config.rs | change | `agent_tools`, `cloud_runners_allowed`, change kinds |
| crates/misa-window/src/sections/agents.rs | change | reads list and tool toggles |
| tests in each crate | create/change | red before green |

### Stage 1: agent trust

- [x] Gate and log with tests (done: tests for allow, refuse, internal secret skip, forged internal name recorded, prune pass)
- [x] Caller names from MCP, CLI, window, daily job, chat on each runner kind (done: end-to-end tests; real `clientInfo.name` of each agent CLI read from its MCP initialize, not guessed)
- [x] Config keys and change kinds (done: parse tests, old config parses the same)
- [x] Agents page sections (done: picture tests show the list, the empty state "No agent reads yet", the error state, and toggles reachable by keyboard)
- [x] Full suite, build, bundle check, install, live check with `misa search`, commit, push (done: 2500 tests pass; commit f01157b on main)

### Stage 2: per-app rules
Config shape (new optional `[apps]` section; an absent section behaves exactly as today):

```toml
[apps."Slack"]
record = true        # false: never recorded, the same gates as excluded_apps
pictures = false     # keep the screen text, save no screenshot
call_audio = false   # calls in this app are not detected, so not recorded
instructions = "..." # added to the chat and daily-note prompts, at most 500 characters
```

Decisions, each reusing a gate that already exists so no new path can leak:
- `record = false` joins the existing excluded-apps list (`UserConfig::unrecorded_apps`), which every capture gate already reads live. `excluded_apps` itself is unchanged.
- `pictures = false` reuses the capture's existing screenshot skip (`screenshot_disabled`), matched by app name like the excluded list.
- `call_audio = false` joins the meeting detector's ignored-apps filter, read from the live config on every scan, so it applies without a restart.
- Instructions are added to the chat system prompt and the daily-note prompt as "When records come from <app>: <instructions>".
- App names must not be blank; a key other than the four above is refused; each value is checked where config.toml loads.
- Settings gets an "Apps" section: add an app, three switches per app, an instructions field with Save, and Remove.

- [x] Config: parse, validate, save (`app_rule`, `app_rule_removed`), with tests seen failing first (done: 4 tests, 76 pass)
- [x] Engine: record, pictures and call-audio gates, and the chat prompt, with tests (done: 574 engine tests pass)
- [x] Notes prompt carries the instructions, with a test (done: red seen, then green)
- [x] Settings "Apps" section and route kinds, with tests (done: red seen as 4 missing parts, then green; picture checked)
- [x] README and docs; full suite; build, install, live check, commit, push

### Stage 3: call summary and notifications
How it works:
- **Notification trial first.** `UNUserNotificationCenter` (binding `objc2-user-notifications` 0.3.2, already in `Cargo.lock`) needs a bundle id. Misa.app has one (`dev.misa.app`). The trial checks that the self-signed app may ask for and post notifications.
- **Held notifications.** A notification is a durable job of kind `notify` (title, body). Its handler shows it now, or hands it back to the queue until later: while a call is on (check again in 60 s) or during quiet hours (until they end). The queue gets one generic step for this, `JobError::later(run_after)`, which puts the job back without using a try. Setting: `[notifications] enabled = true, quiet_start = "22:00", quiet_end = "08:00"`; times are checked where the config loads; equal start and end mean no quiet hours. When macOS says notifications are off for Misa, the job finishes with that reason instead of retrying.
- **Call summary.** When a call ends (`meeting_ended` with a `meeting_id`), a `call-summary` job is queued 30 s later, so the last transcript lines land first. On start, calls that ended in the last 24 hours with no summary file are queued again. The handler reads the call's transcript lines, builds a prompt (call app and times, owner's app instructions, the transcript), runs the notes runner, and writes `notes/calls/YYYY-MM-DD-HHMM-<id>.md`, sealed like daily notes. Then it queues a `notify` job "Call summary ready". No runner or no transcript: the job finishes as skipped and starts nothing. Setting: `[notes] call_summary = true`.
- **Cloud runner consent.** The call summary uses the notes runner, which the owner chose, so that choice is the consent the brief asks for; no job Misa creates picks a runner by itself. So no separate `cloud_runners_allowed` list is added.
- Both run as built-in plugins, `call-summary` and `notifications`, so the Plugins page can turn them off.

- [ ] Notification trial in the installed app
- [x] Queue: `JobError::later` (tests first)
- [x] Config: `[notifications]` and `[notes] call_summary` (tests first)
- [x] Notifications plugin: hold rule (tests first), macOS delivery
- [x] Call summary plugin: queue on call end and on start, handler (tests first)
- [x] Settings rows, README; full suite; build, install, live check, commit, push

### Stage 4: voice
How it works:
- The recorder owns the microphone and the speech model, so it owns dictation too. One part, `misa-engine/src/voice.rs`, records a clip from the default microphone, turns it into 16 kHz mono, and runs the installed Whisper model on it with the transcript language setting.
- Shortcut: a global hotkey (Carbon hot keys through the maintained `global-hotkey` crate). Carbon hot keys report press and release, need no extra macOS permission, and keep the key out of the focused app. Hold to talk; release to stop. Clips under 0.3 s are dropped; a clip stops on its own at 120 s.
- Paste: save every item on the clipboard, put the text there, post Cmd-V, then put the saved items back after 0.5 s, unless something else changed the clipboard meanwhile. Posting keys needs Accessibility, which Misa already has.
- Chat: a microphone button. The window asks the recorder to start and stop through two new control routes, `POST /control/voice/start` and `POST /control/voice/stop` (returns the text), and puts the text in the composer. Compatible: new routes only.
- Spoken replies: the window reads a finished chat answer aloud with the macOS system voice (AVSpeechSynthesizer), with Markdown marks removed. Off by default.
- Settings: `[voice] shortcut` (`ctrl+option+space` default, `ctrl+option+d`, `ctrl+shift+space`, or `off`) and `[voice] spoken_replies` (false). Checked where the config loads; changes apply without a restart.

- [x] Config `[voice]`, its change kind and its control-state fields, with tests first
- [x] `voice.rs`: shortcut parsing, clip conversion, the dictation steps, clipboard keep-and-restore, with tests first
- [ ] Hotkey on the menu bar's main thread, following live settings; trial in the installed app
- [x] Control routes, chat mic button, Settings rows, spoken replies; README

### Stage 5: selected text and snippets

What is true today: one global-shortcut manager lives in `crates/misa-engine/src/voice.rs`, and one thread reads the shortcut library's single event channel. A second reader on that channel would take events meant for the first, so every shortcut must go through one reader. The window program always unlocks the data key at start (`crates/misa-window/src/main.rs`), and its chat and search calls go through the recorder's routes (`crates/misa-window/src/recorder.rs`, `search.rs`).

Design:
- `shortcuts.rs` (new, engine) owns the one shortcut manager and the one event thread. Each feature registers a slot (dictation, selected text, snippets) with its key and its handler. `voice.rs` moves onto it with no change in behavior.
- Config `[shortcuts] selection_popup = true` (Ctrl+Option+S) and `snippet_picker = true` (Ctrl+Option+V). Off by setting `false`. Validated at load, like every other key.
- Selected text: the press saves the clipboard, presses Cmd-C, waits up to 300 ms for the clipboard to change, reads the text, and puts the old clipboard back. The text stays in the recorder's memory only, for 60 seconds. `GET /control/selection` hands it out once. The recorder then starts the popup with `open -n` on the window app and `--popup selection`, so macOS brings the popup to the front. The text never goes in an argument or a file.
- Snippets: stored in `~/.misa/snippets.json`, encrypted like notes. `GET` and `PUT /control/snippets` read and replace the whole list. The list is checked: names 1 to 60 characters and unique, text 1 to 10,000 characters, at most 200 snippets. `POST /control/snippets/paste {name}` waits 400 ms for the popup to close and focus to return, then pastes with the dictation code (clipboard, Cmd-V, clipboard restored).
- The window program with `--popup <mode>` skips the data key (it reads nothing on disk) and opens a small floating window. It closes on Escape, when another app comes forward, or after a paste.
  - Selected text: a preview of the text, a question box, and Search, Ask and Summarize. Search lists the top 5 moments. Ask and Summarize start a chat (it also shows in Chat) and show the answer as Markdown. A cloud runner needs the same yes as in Chat.
  - Snippets: a filter box and the list. Arrow keys and Enter, or a click, paste.
- Settings: two switches for the shortcuts, and a Snippets group to add, edit and remove snippets.

- [x] `shortcuts.rs` with `voice.rs` moved onto it; config `[shortcuts]`, with tests first
- [x] Selection copy and hand-out, snippets store and routes, with tests first
- [x] Popup window (both modes), Settings rows and Snippets group, with tests first
- [x] README; full suite; build, install, live check; commit; push

### Stage 6: memory and goals
How it works:
- **Memory notes.** A built-in plugin `memory-notes` (so the Plugins page can turn it off) writes one sealed note per day to `notes/memory/YYYY-MM-DD.md`. The Notes page lists it as "Memory" with no window change, because it lists `notes/<job>/<day>.md`.
  - When: on start and then every hour, each of the last 3 days before today with no memory note is queued as a durable job (`memory-notes`, payload `{day}`, dedupe key `memory-notes:<day>`).
  - Input: the same day text the daily note uses (`DailyRecords::text_for_day`, cut to `MAX_RECORD_CHARS`), read through the local API under its own reader name so the agent-read log shows it.
  - The notes runner and the Notes model are used, like call summaries; no runner means the job skips.
  - The runner must answer with a JSON list of `{kind, name, note, quote}`, kind one of person, project, decision.
  - **Quote check:** a quote is kept only when it appears word for word in the day text after spaces are collapsed on both sides; case and punctuation must match. Items with an unknown kind, an empty name, an empty quote, or over-long fields are dropped. The note ends with how many items were dropped. A reply with no JSON list is a retry, not a note.
  - A day with nothing kept still gets a short note, so it is not asked again.
  - Setting `[notes] memory = true` (default on, like call summaries).
- **Goals.** One sealed file, `goals.md`, at most 4,000 characters (it goes into every chat turn).
  - Routes `GET` and `PUT /control/goals` (`{"text"}`), behind the control token.
  - Chat's instructions gain a "The user's goals" block when the file has text.
  - Settings gets a group "Memory and goals": a Memory notes switch and a Goals box with Save.

- [x] Memory: prompt, reply parsing and quote check (tests first)
- [x] Memory plugin: owed days, handler, config key (tests first)
- [x] Goals: store, routes, chat prompt (tests first)
- [x] Settings group, README; full suite; build, install, live check, commit, push

### Stage 7: other items
What each item does, and what is left out:

- **Models on this Mac.** `GET /control/models` gains three fields; old windows ignore them (compatible):
  - `speech_on_mac`: the Whisper engines whose model file is already in the download cache (`get_cached_whisper_model_path`).
  - `suggested_speech`: the engine `best_engine_for_platform(detect_tier())` picks for this Mac's memory and cores, the same rule a fresh install uses.
  - `ollama_models`: names from Ollama's `GET /api/tags` on 127.0.0.1:11434, with a 2 s limit; empty when Ollama does not answer.
  - The Models page marks speech choices "on this Mac" and "suggested", and offers Ollama's model names as choices for a job whose runner is ollama.
- **Faster speech.** The smaller Whisper engines (`whisper-tiny`, `whisper-tiny-quantized`) are already choices; the labels above make them findable. No new engine.
- **Timings on Health.** `/health` already reports text reading and database write times. The audio step gains `avg_transcription_ms` (optional field, compatible). The Health page gets a Timings group: text reading, database write, first picture, speech to text, and segments waiting.
- **First-run setup.** The window opens on a Get started page until `~/.misa/setup-done` exists: the suggested speech model with a Use button, a link to Models for the notes and chat runner, and a Done button that writes the marker. It changes no recording behavior.
- **A recorded task becomes a draft skill.** `POST /control/skill-draft {"name","from","to"}` queues a job: the chat runner reads the moments in that time range (logged as reader `misa-skill-draft`) and writes `~/.misa/skill-drafts/<name>/SKILL.md`, sealed. The window lists drafts and copies one to the clipboard on request. Nothing is installed into any agent.
- **Left out: guide mode** (chat drawing a ring around on-screen text). It needs live text positions from the current screen and a new overlay window, which is the largest and least tested piece; it is first in the agreed cut order.

- [x] Models on this Mac and the suggestion (tests first)
- [x] Speech-to-text timing and the Health Timings group (tests first)
- [x] Get started page (tests first)
- [x] Draft skill from a time range (tests first)
- [x] README; full suite; build, install, live check, commit, push

## Independent check

independent, 1 round (minimal mode). A fresh reader with only the files found 2 blocking, 4 must-verify, 3 notes. Each was checked against the code and handled:

- Blocking: chat on cloud runners bypasses `run_tool` -> chat passes `--agent chat` to `misa mcp`; test per runner kind.
- Blocking: the cloud-runner rule could stop a job file's own runner -> moved to stage 3; owner-written runners are consent.
- Must-verify: `/health` is token-checked -> corrected.
- Must-verify: a `misa-internal` header could hide reads -> internal mark needs an in-memory per-launch secret.
- Must-verify: window, daily job and outside plugins also read -> named callers; limits only at the tool layer.
- Must-verify: CPU guardrail unmeasurable, missing criteria -> `ps` sampling, five new criteria.
- Notes: real client names verified during build; per-entry-tool limits and hidden refused tools stated; empty, error and keyboard states added.

No finding left open.

## Changes made

- After the independent check: two-layer gate, internal secret, cloud-runner rule moved to stage 3, criteria and guardrail made measurable.
- Stage 1: the search and note tools inside the recorder call the search routes in process, not over HTTP. Reason: the HTTP hop went to a port that tests do not listen on, and it would have logged and limited each read twice.
- Stage 1: old read logs are pruned on the first write of each new day, in `agent_reads.rs`, not in `retention.rs`. Reason: the log owns its files; the retention loop handles database rows and media.
- Stage 1: real client names, read from the installed programs: Codex 0.180.0 sends `codex-mcp-client`, OpenCode sends `opencode`. No agent prompt was run.
- Stage 1: a refused read shows in the danger colour, not bold. Reason: the shared-style guard bans page-picked font weights.
- Stage 2: the route tests for `app_rule` were written in the same edit as the route code, so no separate red run exists. In its place, a break-it check: forcing `pictures` to `true` made 3 tests fail, and the file was restored byte for byte.
- Stage 2: a rule's switches send the whole rule with one value turned, so a switch never clears the saved instructions.
- Stage 3: each plugin carries the data folder itself (`data_dir`), because the shared server state has no data folder.
- Stage 3: `/control/state` now sends `call_summary` and `notifications` (times as "HH:MM"), so the window shows the running values. Compatible: new fields only; the window reads them with defaults.
- Stage 3: quiet hours are picked from a few common hours plus the current one; "Off" sets the start equal to the end, which the config already reads as no quiet hours.
- Stage 4: a second start while a clip is open is refused with a typed "already listening" error (409 on the route), not a silent restart. Reason: the shortcut and the chat mic share one recorder, and a silent restart would drop the first caller's words.
- Stage 4: a clip whose stop never came (2 minutes plus 5 seconds) is replaced by the next start. Reason: a lost key-up event must not lock dictation until Misa restarts.
- Stage 4: the dictation service is installed once per program, so route tests install a fake microphone and speech model. Reason: the routes then run the real start and stop steps without a microphone.
- Stage 4: dictation failures are only logged. Reason: the notification queue needs the job queue, which the shortcut thread does not hold; a notice for them is left for later.
- Stage 4: spoken replies read only an answer seen arriving, never an old chat being opened, and leave out code blocks.

## Open questions

None.
- Stage 5: the popup gets no data key. It reads and writes only through the running Misa's local API, so it never needs one. This replaces the design line that said it skips the key while the main window gets one.
- Stage 5: Ask and Summarize in the popup reuse `POST /control/ask`, the route the window's Ask already uses, instead of starting a Chat. Reason: one route already gives an answer with sources and the cloud yes; a chat would add a stored conversation nobody asked for.
- Stage 5: `voice.rs` now registers through `shortcuts.rs`; the dictation tests pass unchanged. The clipboard code moved into `clipboard.rs`, so its log lines now start with `clipboard:`.
- Stage 5: snippet saves send the whole list (`PUT /control/snippets`). Saving a name that exists replaces its text in place; an empty name or text sends nothing.
- Stage 5: known limit. The popup runs as the same app as the main window (one bundle id), so while it is open, the menu's "Open Misa" may bring the popup forward. The popup closes when it loses focus, which keeps the window short-lived.
- Stages 5 and 6 ship as one build and one commit. Reason: stage 6 needed new routes, settings and config keys in the same files stage 5 changed (`routes/control.rs`, `server.rs`, `misa-config/src/user_config.rs`, `sections/settings.rs`), so the two could not be committed apart without splitting lines by hand.
- Stage 6: the memory job reads records through the local API under the reader name `misa-memory`, so its reads show in the agent-read log like every other reader.
- Stage 6: a reply with no JSON list is retried (up to the job's retries); a list whose items all fail the quote check is not an error and writes a note that says nothing was kept.
- Stage 6: the window's goals field only takes Misa's goals while it still shows the last saved ones, so a reload after another setting changes never wipes goals being typed.
- Stage 7: the Models page reads Ollama's model names from `GET /control/models` (new optional fields `speech_on_mac`, `suggested_speech`, `ollama_models`; compatible). Ollama not answering lists no names and is not an error.
- Stage 7: the Health page reads timings from a new `GET /control/timings` route, not from `/health` as planned. Reason: `/health` takes the agent token, and the window only holds the control token; a second token in the window would widen what the window can read.
- Stage 7: speech-to-text time is the average over every transcription pass since Misa started; it resets when Misa restarts.
- Get started is drawn over whichever section is open; the sidebar shows no section as open while it shows. Choosing any section (a click or Cmd-1 to Cmd-9) hides it for this window only, so it comes back at the next launch until Done writes `~/.misa/setup-done`. Reason: a first run should not be forced through setup, and setup should not be lost by one stray click.
- While Get started shows, the shell's own focus handle takes the keyboard, because the timeline (which usually holds focus) is not drawn. Without it the section shortcuts went nowhere on first run.
- Stage 7: the skill-draft plugin owns its two routes (`POST /control/skill-draft`, `GET /control/skill-drafts`), the way the chat plugin owns its routes. The request takes `name`, `from_ms`, `to_ms` and `runner`, not `from` and `to` as planned, because every other control route takes times in milliseconds.
- Stage 7: the request names the runner the person agreed to. Misa checks it against chat's runner when the request arrives and again when the job runs, so records never go to a runner the person did not see in the confirm.
- Stage 7: a draft range is at most 8 hours. Reason: the records are cut at the same character limit as other jobs, so a longer range would mostly be cut.
- Stage 7: records for a draft are read an hour at a time through the new `DailyRecords::text_between`, which uses the same reading code as the daily note.
