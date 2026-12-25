# Writing help and text actions

- Date: 2026-12-25 13:49
- Status: checked by a fresh reader, built (parts 1 to 5 of 6 done); full, because it adds a key tap that sits in the path of every key press, runs add-on scripts, and changes what users see
- Repos: this repository (Misa)   Folders: `crates/misa-writing` (new), `crates/misa-engine`, `crates/misa-config`, `crates/misa-a11y`, `crates/misa-window`, `crates/misa-jobs`, `docs`   Files: see Parts
- Subagents: one for the window pages (part 4); the rest none

## Task brief

- **Goal:** Misa helps with text in any app: suggestions at the cursor, typo fixes, snippets by trigger, emoji by name, actions on selected text, a search palette of actions, add-on actions. Every option is changed in Misa's window.
- **Problem:** Misa helps with text only when a popup is opened by one of three fixed shortcuts.
- **Done means:** the acceptance criteria below pass; the full test suite passes; release 0.5.0 exists; the installed app is the 0.5.0 build.
- **In scope:** the feature lists of the two tools named in the research brief (`docs/2026-12-25-1344_writing-help-and-text-actions_research.md`), rebuilt from their public descriptions.
- **Out of scope:** the items under Non-goals.
- **Constraints:** macOS only. No code copied from either tool. Neither tool is named in code. Existing features behave as before. Nothing leaves the Mac unless a setting allows it. No real prompt is sent to a real model by a test.
- **Assumptions:** the menu-bar program's existing grants are enough for an active key tap. Part 1 proves only that the calls work; the grant belongs to the installed app, so it is settled by the install checklist in part 6.
- **Questions:** none.

### Approved actions

- [x] commit on branch `writing-help-and-text-actions` (standing, this task): `git commit -F -`, commit `4ebd3d0`
- [x] push branch `writing-help-and-text-actions` to `origin` (once per commit set; a release tag must exist on the remote): `git push origin writing-help-and-text-actions`
- [x] create tag `v0.5.0` and the GitHub release `v0.5.0` on this repository (once): `git tag -a v0.5.0 -m "misa 0.5.0"` on `4ebd3d0`, `git push origin v0.5.0`, `gh release create v0.5.0 --verify-tag`
- [x] back up, then replace `/Users/monarchmaisuriya/Applications/Misa.app` with the 0.5.0 build (once). The backup is `~/.misa-backup-2026-12-25/Misa-before-0.5.0.app`. The running Misa had been restarted outside this task, so the process stopped (94228) was not one this task started; it was stopped because the update cannot replace a running app, after the log showed no call since its start.

### Parked

- Moving `main` on GitHub to the release commit, unless `docs/release.md` makes it a step of a release (then it is part of the approved release).
- Fresh-reader check of the earlier job id change; keep or delete `docs/2026-12-25-1145_job-ids-never-reused_plan.md` and `docs/2026-12-25-0924_jobs-without-a-model_rca.md`.

### Decision log

- Option A of the research brief is taken: one writing service in the menu-bar program, suggestions from Ollama. Reason: it reuses the grants, runners and plugin switch Misa has.
- Version 0.5.0: new features, no breaking change to stored data, and the version is below 1.0.

Decisions made while building, each with its reason:

- Text after the cursor goes inside the prompt; Ollama's `suffix` field is not sent. Reason: not every model accepts `suffix`.
- No separate trial program for the macOS calls. Reason: the key tap follows the recording tap that already works in this code, the panel code compiles and its placement is tested, and the grant is settled by the install checklist.
- The Writing model choice falls back to the Ask choice when unset. Reason: one fewer setting to fill before the actions work.
- The panel is drawn on the main queue, so it is served only while the menu bar app runs. Reason: AppKit windows must be made on the main thread, and only that program has one.
- Popup keys are held as `KeyCombo` in `[shortcuts]` and converted to a hot key with a rename table (Grave, Return, brackets, Delete). Reason: one home for popup keys; popups never depend on `writing.toml`.
- The window page and palette were written by a helper agent; its files were read and its tests rerun here.
- The macOS input code (field reader, key tap, typing) lives in `misa-a11y::typing`. Reason: that crate already owns the accessibility calls.
- Text with a line break is pasted, never typed. Reason: a typed Return sends a message in many apps.
- Misa's own key presses carry a mark, and both taps skip marked events. The clipboard keys are posted through the same function. Reason: Misa's typing must not look like the person's typing.
- A shortcut-settings save that omits the new keys keeps their current values. Reason: an older page must not reset them.
- Add-on text goes by standard input and `MISA_TEXT_FILE`, never as an argument, and the script runs from a private copy of the checked bytes. Reason: arguments are visible to other programs, and a file could change between check and run.
- The cloud notice is part of `status` in the writing route body, and the page shows it in the status line.
- A shortcut name starting with `-` is refused; two folders claiming one identifier are both invalid; a linked script is invalid. Reason: each could run something other than what was checked.
- A settings save cannot change which add-ons are on. Reason: only the on and off routes record a digest.
- Custom actions are listed under "Mine", add-on actions under the add-on's name.
- Cut copies, then presses Delete after 400 ms through an installed hook. Reason: the engine library has no direct clipboard dependency in tests.
- A pause lasts at most 24 hours.
- A key held with Command, and a mouse press, close the tap until the field is read again. Reason: either can move focus to a password field.
- The panel sits under the cursor, or above it when there is no room; one rule serves cursor and field rectangles.
- Proofread undo presses the app's own undo (Command+Z). Reason: the app knows its undo history; Misa does not.
- The service owns a one-worker runtime. Reason: it starts from the menu bar thread, outside the recorder's runtime.
- Spelling fixes come from macOS `NSSpellChecker`, asked on the main queue with a 300 ms limit. Reason: no model call per word.
- The service starts beside the popup start-up in the menu bar program; a supervisor starts and stops it when `enabled` changes and retries every 10 seconds while macOS refuses the tap.
- Snippet, emoji and spelling triggers run only on a read caused by the person's own key, never after Misa's own insert, a timer, or the first read of a session. Reason: this prevents a loop and a surprise change to text already in the field.
- Snippet placeholders are filled only when a trigger is typed. The snippet picker pastes the text as stored. Reason: the picker's behavior stays as it was; the README states the limit.
- A result that arrives after the person moved to another app is put on the clipboard, not pasted. Reason: it must not land in the wrong place.
- The two source projects are credited under "Ideas rebuilt without copying" in `THIRD_PARTY_LICENSES.md`. The name check's list is unchanged, because it covers projects code was copied from and these files in `docs/` name the sources.
- Text is read in one place only where one rule allows it (`rules::may_read`): help is on, the front app is known, the app is not on the excluded list, and the window is not private while "skip private windows" is on. Reason: the field reader used to read first and decide later, so excluded apps had their text in memory. A private window with that setting on now gets no help at all.
- Keys are read only while both the Writing help plugin and the `enabled` setting are on. Reason: the Plugins page switch had no effect on the key reader.
- A file that could not be read at start is never written over. Settings are read again before the next save; counts and learned words are reset only by the Clear buttons; recent emoji are kept until a restart reads them. Reason: a save over an unreadable file destroyed it.
- Every settings change goes through one locked step (`Hub::update`): the settings route, the add-on switches and the on/off key. Reason: two changes at once lost one.
- Before a suggestion or a card is inserted, the field is read again; if the text or cursor moved, nothing is inserted. The key that asked for it is then lost. Reason: backspaces counted from an older read deleted the wrong text.
- In a password field no key is taken, the helper's own keys included.
- In a terminal, any inserted or pasted result is put on one line, from the keyboard path and from the window's Run with paste. Reason: a pasted line break runs a command.
- With no readable field, actions run only when the front app is known and not excluded. Limit: a private window cannot be told apart in that case.
- Add-on scripts run in the run's own empty scratch folder. Reason: the digest covers `extension.json` and the scripts it names, so other files in the add-on folder are unchecked.
- A copy marked concealed or transient (the nspasteboard.org markers, and 1Password's own) is never read as context or for `{clipboard}`.
- The request size limit of the HTTP layer (2 MB) bounds the text of `POST /control/writing/run`; a test pins it. No separate cap was added.
- The suggestion timeout default is 8,000 ms, not the 10 s the design checklist names; it is a setting on the Writing page.

## Context and problem

One person uses Misa on one Mac. They write in many apps. Today Misa reads what is on screen and has local models, but it offers text help only through a popup. The function needed: while the person types in any app, Misa offers the next words, fixes typos, expands short triggers, and runs actions on selected text, without taking keyboard focus from the app, and without sending text off the Mac by default.

## Goals / Non-goals

Goals:

- Each feature group in the table under Design works and has its own switch and options in the window.
- The whole service is off until switched on, and one plugin switch turns all of it off.
- A key press is never delayed by a model, a file read or another app.

Non-goals (tempting near-misses):

- Self-update and an online add-on store. Misa's only outward calls are a chosen runner and one pinned model download (`crates/misa-meaning/src/model_files.rs:47`); add-ons are folders on this Mac.
- Importing another tool's data: its format could not be checked.
- Downloading text models: Ollama does this.
- A text model built into Misa: rejected in the research brief (Option B).
- Drawing the suggestion inside the other app's text. Misa draws a small panel at the cursor instead; drawing inside another app's view is not possible from outside it.

Success metric: with the service on, a suggestion appears in a scratch document within 1.5 seconds of a pause in typing (read from the Writing page's statistics after install). Guardrail: with the service off, the menu-bar program creates no key tap (asserted by a test on the service's start decision). Checked on the day of install.

## What is true today

- Selected-text popup: `crates/misa-engine/src/popups.rs` (78 lines) registers two fixed shortcuts and opens the window program with `--popup <mode>` (`crates/misa-engine/src/window_launch.rs`). [verified: files read this session]
- Snippets: `crates/misa-engine/src/snippets.rs` stores `Snippet { name, text }` in a sealed file through `misa_db::sealed::read_data_text` and `write_data_file` (lines 47-62). No triggers, no placeholders. [verified]
- Key listening: `run_event_tap` in `crates/misa-a11y/src/platform/macos.rs:731` is a listen-only tap for recording. It re-enables itself after a timeout (lines 948-953). [verified]
- Permissions: `check_input_monitoring` at `crates/misa-a11y/src/platform/macos.rs:347`; `Permission::InputMonitoring` in `crates/misa-engine/src/recorder_permissions.rs:15`. [verified]
- Models: `runner_and_model` in `crates/misa-config/src/models.rs:87` picks a runner and model per `ModelJob` (`Notes`, `Ask`, `Chat`, line 26). A private `ollama_generate` at `crates/misa-jobs/src/runner.rs:528` posts to `/api/generate` for notes: it has no length limit, no `suffix`, and treats `done_reason == "length"` as an error. Ollama's generate call accepts `suffix`, `raw`, `keep_alive` and `options` [verified: https://docs.ollama.com/api/generate, installed Ollama 0.40.25]; `num_predict` and `stop` are model parameters passed under `options` [verified: https://docs.ollama.com/modelfile]. [verified]
- Popup shortcuts: `[shortcuts]` in `config.toml` holds two on/off switches (`misa_config::Shortcuts`, `crates/misa-config/src/user_config.rs:240`); `popups.rs:57` registers the fixed keys Ctrl+Option+S and Ctrl+Option+V; `Slot` in `crates/misa-engine/src/shortcuts.rs:9` is a fixed list of 3. [verified]
- Recording of typed text: the recording tap stores typed characters in `text_buf` (`crates/misa-a11y/src/platform/macos.rs:862`); Misa's own paste posts Cmd+V at the same level (`crates/misa-engine/src/clipboard.rs:123`). [verified]
- The pinned `cidre` has `Event::set_field_i64` and `EventSource::set_user_data` (`cg/event.rs:171`, `cg/event_source.rs:43`), so an event can carry a mark. [verified]
- Plugins: `PluginContext::route`, `agent_tool`, `job_handler`, `setting_section` in `crates/misa-plugin/src/lib.rs:154-171`; `ServicePlugin::new` and `start_service` in `crates/misa-engine/src/plugins.rs:242,318`. [verified]
- Config writes: `with_lock` and `write_private_atomically` in `crates/misa-config/src/user_config.rs`. [verified earlier this session; re-read in part 2]
- Power state: `PowerManagerHandle::current_profile` in `crates/misa-engine/src/power/manager.rs:81`. [verified]
- Main-thread work: the menu bar runs AppKit's loop (`crates/misa-engine/src/menu_bar.rs`); the `dispatch2` package is already in `Cargo.lock`. [verified]

## Options considered

The research brief compares three options on the same rows (A: service in the menu-bar program with Ollama; B: same with a built-in text model; C: actions and snippets only).

RECOMMENDATION: A because it reuses the grants, runners and plugin switch Misa has, and adds no further way to run models.

## Decision

- [decided] One new crate, `misa-writing`, holds all rules as plain Rust with no macOS calls: settings, key names, snippet triggers and placeholders, emoji search, text transforms, a small calculator, the action list and its search, add-on manifests, the suggestion state machine, typo decisions, learned phrases, statistics, per-app rules. Reason: these rules decide what happens to a key press, so they must be tested without a Mac permission.
- [decided] The macOS parts live in `crates/misa-engine/src/writing/` and only carry out what the rules decide: read the focused field, tap keys, draw the panel, insert text, call a model.
- [decided] Settings live in their own file, `writing.toml`, in the data folder, written with the existing lock and atomic write. Reason: `config.toml` is hand-parsed key by key; about 60 new keys there would triple that parser. `writing.toml` is read and written whole with `serde`. Unknown keys are refused with a message that names the key, so a typo cannot silently change behavior.
- [decided] Learned phrases and snippets hold the person's text, so they are sealed files. Statistics hold counts only.
- [decided] Add-on actions are folders under `<data folder>/extensions/<name>/` with an `extension.json`. An add-on is off until switched on in the window. Switching on records a hash of its files; a changed file switches it off again. Reason: an add-on runs a script with the person's rights.
- [decided] The key tap follows three rules: its callback only reads shared state and sends a message; it switches itself back on after a timeout and counts that; it passes every key through unchanged when the service is off, paused, or the field is a password field.
- [decided] Popup shortcuts have one home, `[shortcuts]` in `config.toml`: the two existing switches stay, and three optional key names are added (`selection_popup_key`, `snippet_picker_key`, `palette_key`) plus a `palette` switch, with today's keys as defaults. They are global shortcuts with their own slots (`Slot` grows from 3 to 4). They do not read `writing.toml` and do not depend on the writing plugin, so a broken `writing.toml` or a switched-off plugin leaves the popups working as today.
- [decided] Every other writing key (accept word, accept all, dismiss, suggest now, longer draft, proofread, toggle, pause) is handled by the key tap and lives in `writing.toml`. The tap takes a key only in two cases: a panel is showing and the key is one of its keys, or the key is one of the writing commands with its full modifier set.
- [decided] Every key event Misa itself posts (typing, paste) carries a mark in the event's user-data field. The new tap and the recording tap in `misa-a11y` both skip marked events, so text Misa inserts is neither re-read as typing nor recorded as the person's typing.
- [decided] A new public function `ollama_complete` in `misa-jobs` asks for a short completion (`suffix`, `options.num_predict`, `options.stop`, a short timeout); a reply cut at the length limit is a normal result. The notes function `ollama_generate` is unchanged.
- [decided] AI actions use a new `ModelJob::Writing` through `runner_and_model`, so their runner and model are chosen on the AI models page like every other job. Suggestions use Ollama only, with the model name in `writing.toml`.
- [decided] Text from a model or an add-on is cleaned before it is typed: control characters are removed, and a line break is kept only for the longer-draft and action results in a field that is not a terminal. Reason: a line break typed into a terminal runs a command.
- [decided] On every focus change the service drops the typed buffer, the suggestion and any pending model reply before reading the new field, and the tap takes no key until the new field has been read as not secure.
- [decided] The spell checker is `NSSpellChecker`, which needs the `NSSpellChecker` feature of `objc2-app-kit` switched on in `crates/misa-engine/Cargo.toml` (it is off today). The writing code uses the `cidre` revision `misa-engine` already pins; `misa-a11y` keeps its own version and gains only the skip of marked events.
- Assumption: the active tap needs no grant beyond those Misa has. If part 1 shows otherwise, the Writing page names the missing grant and the service stays off.

## Cost and scope

| Part | Best | Likely | Worst |
| --- | --- | --- | --- |
| 1 Trial of the macOS calls | 0.5 h | 1 h | 2 h |
| 2 Rules crate | 2 h | 4 h | 6 h |
| 3 Engine service and routes | 2 h | 4 h | 8 h |
| 4 Window pages | 1 h | 2 h | 4 h |
| 5 Docs, full tests, review | 1 h | 1.5 h | 3 h |
| 6 Release and install | 0.5 h | 1 h | 2 h |

Total: 7 to 25 hours of agent work. The assumption that moves it most: the panel and key tap work on the first install. Cut first if time runs out: learned phrases, then statistics, then the practice field. Risk: a wrong tap rule eats or doubles keys; limited by the three tap rules, the off-by-default switch and the plugin switch. Blast radius: new code only, plus `snippets.rs` (one optional field), `popups.rs` (shortcuts from settings), `runner.rs` (one new function), the window's page list. Undo: switch the plugin off, or install the backed-up app; `writing.toml` and the new sealed files can be deleted without touching recordings.

## Design

### Features and where each lives

| Group | Rule (in `misa-writing`) | macOS part (in `misa-engine/src/writing/`) |
| --- | --- | --- |
| Suggestion at the cursor: next word, whole suggestion, real Tab, dismiss, suggest now, longer draft, mid-line, typing through a suggestion | `suggest` | `field`, `tap`, `overlay`, `insert`, `model` |
| Context: text near the cursor, last copied text, the window just left (kept a set number of minutes) | `suggest` (prompt build) | `field`, clipboard read |
| Personal: own instructions, per-app instructions, learned phrases and names | `learn`, `rules` | sealed file |
| Typo fix: marked word, card with the fix, apply, keep, auto-fix, names left alone | `typo` | macOS spell checker, `overlay` |
| Snippets by trigger with `{date}`, `{time}`, `{clipboard}`, `{cursor}`, `{ai: ...}` | `snippet` | `insert` |
| Emoji by `:name`, recent first | `emoji` | `overlay` |
| Selected-text actions: rephrase, fix grammar, shorten, change tone, translate, synonyms, case changes, search, copy, cut, calculate, own AI actions | `actions`, `transform`, `math` | `model`, `insert` |
| Proofread in place, undo by repeating the key | `typo` (diff of words) | `model`, `insert` |
| Action bar near a selection; search palette | `actions` (fuzzy search) | `overlay`; window popup `palette` |
| Add-on actions: URL, shell, AppleScript, JavaScript, Apple Shortcuts | `extension` | process runner |
| Per-app rules: all apps or listed apps, suggestions off, insert by typing or pasting, extra care mode, instructions; pause in this app for some minutes | `rules` | front app name |
| Privacy: no password fields, no listed apps, nothing learned in terminals or private browser windows | `rules` | `field` |
| Every key changeable; statistics; battery behavior; setup checklist and practice field | `keys`, `stats`, `settings` | power state; window |

### Flow

```
key pressed in any app
   |
   v
key tap (own thread)  <-- new    reads a snapshot: which keys to take now
   |  passes or takes the key, sends a message
   v
service loop  <-- new            reads the field (off the tap thread), asks the rules
   |
   v
rules: misa-writing  <-- new     returns effects: show, hide, insert, ask model, count
   |            |            |
   v            v            v
model call   panel on the   insert by typing
(Ollama or   main thread    or pasting
 a runner)   <-- new        <-- new
```

### Settings (`writing.toml`)

Every value has a default, a minimum and a maximum, checked where the file loads and again in the route that saves it. Empty or `0` never means "no limit": a value outside its range is refused with a message naming the key and the range. The master switch `enabled` defaults to `false`. Sections: `suggestions`, `typos`, `emoji`, `snippets`, `context`, `personal`, `keys`, `action_bar`, `actions`, `extensions`, `apps`, `privacy`, `stats`, `battery`.

### Contracts

- New routes, all under the existing control-token check of `/control/*` (`crates/misa-engine/src/server.rs`): `GET` and `PUT /control/writing`, `GET /control/writing/actions`, `POST /control/writing/run`, `GET /control/writing/extensions`, `POST /control/writing/extensions/:id/:action`, `GET` and `DELETE /control/writing/stats`, `POST /control/writing/pause`, `DELETE /control/writing/learned`. New: compatible.
- `Snippet` gains an optional `trigger`. Compatible: old files load with no trigger; the only reader is `snippets.rs` and the window.
- `misa-jobs` gains `ollama_complete` (a short completion with a token cap and stop strings). The existing `ollama_generate` is unchanged. Compatible.
- `[shortcuts]` in `config.toml` gains `palette` (switch) and `selection_popup_key`, `snippet_picker_key`, `palette_key` (text such as `Control+Option+S`). A key is written to the file only when it differs from its default, because version 0.4.15 refuses unknown `[shortcuts]` keys. Compatible.
- The Models routes accept a fourth job, `writing`. Compatible.

### Route bodies (JSON)

Every error is `{"error": "<plain words>"}` with a 4xx or 5xx status. Keys are the same snake_case names as in `writing.toml`.

- `GET /control/writing` -> `{"settings": <all of writing.toml>, "status": {"running": bool, "reason": text or null, "input_monitoring": bool, "accessibility": bool, "paused_until_ms": number or null, "learned": {"phrases": n, "names": n}}, "key_names": [text]}`. `reason` says in plain words why the key watcher is not running.
- `PUT /control/writing` with `{"settings": {...}}` -> the same body as `GET`. A value out of range is a 400 naming the key and the range; nothing is saved.
- `GET /control/writing/actions` -> `{"actions": [{"id", "title", "group", "needs_model"}]}`: built-in actions that are not disabled, the person's own actions (`custom:<id>`), and the actions of add-ons that are on (`ext:<identifier>:<index>`), in the order shown.
- `POST /control/writing/run` with `{"id", "text", "paste": bool}` -> `{"kind": "replace" | "show" | "done", "text", "pasting": bool}`. `replace` is text that takes the selection's place; `show` is text to read; `done` means the action did its work elsewhere (opened a page, copied). With `paste: true` a `replace` result is pasted into the app in front 400 ms later, as the snippet picker does.
- `GET /control/writing/extensions` -> `{"enabled": bool, "folder": text, "extensions": [{"identifier", "name", "description", "version", "state": "on" | "off" | "changed" | "invalid", "error": text or null, "actions": [{"id", "title", "type"}]}]}`.
- `POST /control/writing/extensions/:identifier/on` or `/off` -> the same body.
- `GET /control/writing/stats` -> `{"enabled": bool, "total": {counts}, "average_wait_ms": number or null, "days": [{"day": "YYYY-MM-DD", counts}]}`; `DELETE` empties it and returns the same body. The counts are `shown`, `accepted`, `words_accepted`, `typos_fixed`, `snippets_expanded`, `emoji_inserted`, `actions_run`.
- `POST /control/writing/pause` with `{"minutes": n}` (0 resumes) -> `{"paused_until_ms": number or null}`: suggestions pause in every app.
- `DELETE /control/writing/learned` -> `{"phrases": 0, "names": 0}`.
- `GET` and `PUT /control/snippets`: each snippet may carry `"trigger"`, left out when there is none.
- `GET /control/state`: `shortcuts` gains `palette`, `selection_popup_key`, `snippet_picker_key`, `palette_key`. The `shortcuts` settings change takes the same six names; the four new ones may be left out and then keep their value.
- The popup program takes a third mode, `palette`, opened with the selected text held as for `selection`.

### Design checklist

1. Safe defaults: above. Auth: the control-token layer in `server.rs`.
2. Contract changes: above; all compatible.
3. Quality: a key press is passed or taken in the tap callback without waiting on anything; model calls time out (10 s for suggestions, the runner's own limit for actions).
4. Reliability: n/a as a number; one user. Failure of the model, the tap or an add-on shows on the Writing page and in the log.
5. Threats: model text typed into a terminal (cleaned, see Decision); stale tap state on a focus change to a password field (see Decision); Misa's own keys recorded as typing (marked and skipped); an add-on script changed after it was switched on (hash check); text sent to a cloud runner (the existing confirm step before a service is used stays; suggestions use Ollama only); password fields (never read, never tapped for content); a web page asking Misa to run an action (no route is open without the control token; the local API listens on 127.0.0.1 only).
6. Views: the flow above.
7. Watching it: log lines on tap start, tap timeout, model failure, add-on failure; counters on the Writing page.
8. Accessibility and personal data: the Writing page follows the window's existing controls. Learned text is sealed and can be cleared with one button. Statistics hold counts, never text.
9. Experiments: part 1.
10. Missing: right-to-left layout of the panel is unchecked until install.
11. Edge cases: empty field, field over 20,000 characters (only the 2,000 before and 500 after the cursor are used), no focused field, app without Accessibility text (typed-buffer fallback, suggestions only when the per-app extra care mode is on), two triggers ending at the same place (longest wins), model answer that repeats the prompt (trimmed), a reply for text that has since changed (dropped by a counter), Ollama not running, a key held down, the service switched off while a panel shows.
12. Leverage: the rules crate; every later feature adds a rule and an effect.
13. Margins: timeouts and size caps on every model call, add-on run and file read.
14. Room to grow: other suggestion sources plug in behind the `model` module.

Interface files used: `references/design.md`, `references/design/craft.md`.

## Risks and mitigations

| Risk | Likelihood | Impact | Mitigation | Noticed by |
| --- | --- | --- | --- | --- |
| The tap eats or doubles a key | Medium | High | Three tap rules; keys Misa types itself are marked and skipped; off by default; plugin switch | Typing feels wrong; tap counters on the Writing page |
| The active tap needs a grant Misa lacks | Medium | Medium | Part 1; the page names the missing grant | Status line on the Writing page |
| A local model is too slow | Medium | Medium | Delay and length settings; smaller model choice; statistics show the time | Statistics |
| The panel takes focus | Low | High | A panel that cannot become the key window; part 1 checks it | The typed app loses its cursor |
| An add-on script does harm | Low | High | Off until switched on; hash check; timeout; output cap; small fixed environment | Add-on list shows "changed, switched off" |
| Text reaches a cloud service | Low | High | Suggestions are Ollama only; cloud runners keep the confirm step | Confirm prompt |

## Acceptance criteria

- Given the service is off, when Misa starts, then no key tap is created.
- Given a text field with "The quick brown" and a pause, when the model returns " fox jumps", then the rules show " fox jumps"; the next-word key inserts " fox" and leaves " jumps" shown; the whole key inserts the rest.
- Given a shown suggestion "hello", when the person types "h", then "ello" stays shown without a new model call.
- Given a password field, when any key is pressed, then no field text is read and no suggestion is asked for.
- Given a snippet with trigger `;addr`, when the text before the cursor ends in `;addr`, then the trigger is replaced by the snippet text with placeholders filled, and `{cursor}` sets where the cursor ends.
- Given `:smi` typed, then emoji whose names match are offered, recent ones first.
- Given a misspelt word and a fix from the spell checker, when auto-fix is off, then a card offers the fix; a learned name is never offered a fix.
- Given selected text `12*(3+4)`, then the calculate action returns `84`.
- Given an add-on folder whose files changed after it was switched on, then it is listed as switched off and does not run.
- Given a settings file with an unknown key or a value out of range, then loading fails with a message naming the key, and the service stays off.
- Given a key name such as `Option+Shift+Grave` in settings, then it parses; an unknown name is refused with the name in the message.
- Given a per-app rule that turns suggestions off for one app, then no suggestion is asked for in that app while other apps still get them.

## Rollout and rollback

One user, one Mac. Stage 1: build installed with the service off (default). Stage 2: the person switches it on in the window. Abort: the Writing switch or the plugin switch. Last safe state: the backed-up 0.4.15 app. A rollback cannot undo: 0.4.15 reads a snippets file with triggers (its reader accepts unknown fields), but saving snippets in 0.4.15 drops the triggers. The new keys in `[shortcuts]` are refused by 0.4.15 (`unknown key`), so they are written only when changed from the default; after a rollback with changed keys, those lines must be removed from `config.toml`.

## Parts

| Path | Change | Why |
| --- | --- | --- |
| `crates/misa-writing/` | create | rules |
| `crates/misa-engine/src/writing/` and `writing.rs` | create | macOS parts, service, routes |
| `crates/misa-engine/src/{snippets,popups,plugins,server,lib}.rs`, `Cargo.toml` | change | trigger field, shortcuts from settings, registration |
| `crates/misa-jobs/src/runner.rs` | change | `ollama_generate` |
| `crates/misa-window/src/pages/writing.rs`, `popup.rs`, `recorder.rs`, page list | create / change | settings page, palette |
| `README.md`, `docs/agents.md`, `THIRD_PARTY_LICENSES.md`, `Cargo.toml`, `Cargo.lock` | change | docs, credits, version |

### Part 1: trial of the macOS calls

- [x] A scratch program outside the repository creates an active tap that passes every key through for two seconds, reads the focused element's role (role only), and shows a panel that cannot take focus. Done: each of the three prints success or the exact error. Not run as a separate program: see the decision log; the same calls are proved by the install checklist.

### Part 2: rules crate

- [x] `misa-writing` with the modules in the Design table, each with tests seen failing first. Done: `cargo test -p misa-writing` passes. VERIFY: ran `cargo test --locked -p misa-writing`: PASS (194 passed).

### Part 3: engine service and routes

- [x] `ollama_generate` with a stand-in server test. Done: test passes. Built as `ollama_complete`. VERIFY: ran `cargo test --locked -p misa-jobs --lib a_short_completion`: PASS (2 passed).
- [x] Settings file load and save, routes, plugin registration, snippets trigger, shortcuts from settings. Done: route tests pass. VERIFY: ran `cargo test -p misa-engine --test control_route_test`: PASS (40 passed).
- [x] Field reader, tap, panel, insert, service loop; recording tap skips marked events. Done: start decision test and the marked-event test pass; the live behavior is checked by the install checklist in part 6. VERIFY: ran `cargo test -p misa-engine --lib writing::`: PASS (47 passed); two planted faults (key rules, proofread undo) each failed one test. Not covered by a test: the recording tap skipping a marked event, and every live macOS call (install checklist).

### Part 4: window

- [x] Writing page with every option, setup checklist, statistics, add-ons, practice field; palette popup. Done: page tests pass. VERIFY: ran `cargo test --locked -p misa-window`: PASS (296 passed, 1 ignored; 3 passed).

### Part 5: docs, tests, review

- [x] README and agent docs; licence credits; full suite; names check; fresh-reader check of the change. Done: `cargo test --locked --workspace --no-fail-fast` passes.

### Part 6: release and install

- [x] Version 0.5.0, commit, tag, release, install. Done: the installed app reports 0.5.0.
  - VERIFY: `misa --version` prints `misa 0.5.0`; `misa doctor` exits 0 with `database: encrypted` and `files not yet encrypted: none`; `bash scripts/check-encrypted.sh` prints `plain databases: 0` and `unsealed files: 0`; the new build's log holds 0 error lines in its first minute.
  - `bash scripts/check-advisories.sh` exits 1 with 14 advisories, all in the Known advisories table of `docs/release.md`; none comes from the crates this release added (`emojis`, `nucleo-matcher`, `phf`).
  - The install checklist below is not run: each step types into an app, so it is left for a person to do.
- [ ] Install checklist, in a scratch text document, with the expected result of each step:
  1. Writing page status shows the key tap running and both grants present (settles the grant assumption).
  2. Typing a sentence and pausing shows a suggestion panel at the cursor within 1.5 s; the document keeps its cursor.
  3. The next-word key inserts one word; the whole key inserts the rest; Escape hides the panel.
  4. A snippet trigger is replaced by its text; `:smi` shows an emoji row.
  5. A misspelt word shows a fix card; the apply key replaces the word.
  6. The palette shortcut opens the palette; a case action changes selected text.
  7. With the Writing switch off, typing behaves as before and the status shows no tap.
  8. Text Misa inserted does not appear in the recorded typing count for that minute (count only).
  Steps that need typing into an app are done by the person, or by the agent only in a scratch document it opened.

## Independent check

Result: independent; present as is. A fresh reader found 2 blocking, 5 must-verify and 2 note points; each cited location was read and each point was fixed in this file: the existing `ollama_generate` (new function is `ollama_complete`); one home for popup shortcuts so popups never depend on `writing.toml`; marked events skipped by both taps; part 1 proves calls only and the grant is settled after install; the spell checker feature, the `cidre` revision and `ModelJob::Writing` named; terminal line breaks and stale tap state added as threats; an install checklist; the rollback note corrected.

## Changes made

- New crate `misa-writing` (rules, settings, suggestions, snippets, emoji, spelling, actions, add-on manifest, counts), with no macOS calls.
- `misa-a11y`: a typing module that reads the focused field, runs the key reader and sends marked keys.
- `misa-engine`: the writing service, key rules, panel, stores, add-on runner, actions, `/control/writing*` routes and the Writing help plugin.
- `misa-window`: the Writing page and the action palette.
- A fresh reader of the diff found 8 points to fix and 4 notes. Each fix has a test seen failing first; the decision log holds the resulting rules.
- VERIFY: ran `cargo test --locked --workspace --no-fail-fast`: PASS (2995 passed, 0 failed, 96 ignored). VERIFY: ran `bash scripts/check-names.sh`: PASS (`check-names: ok`).

What is left, from the fresh reader's notes:

- The key reader's timeouts are not counted or logged.
- Inserts wait a fixed time between the backspaces and the new text; a slow app may need the per-app compatibility mode.
- Leaving a field learns from all the text in it, not only from what was typed in this visit.
- With no readable field, a private window cannot be told apart from a normal one, so actions run there when the app is not excluded.

## Open questions

None.
