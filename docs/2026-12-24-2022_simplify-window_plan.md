# Plan: a simpler Misa window, with every control kept

- Status: approved under autonomous execution mode (the task brief below is the sign-off). Size: light.
- Repos: `/Users/monarchmaisuriya/Experiment/misa`, branch `misa-v1`.
- Files: `crates/misa-window/src/shell.rs`, `crates/misa-window/src/sections/settings.rs`, `crates/misa-window/src/sections/health.rs`, `crates/misa-window/src/sections/plugins.rs`, `crates/misa-window/src/controls.rs`, `crates/misa-window/src/main.rs` (usage text, and the section name it sends to the running Misa), `README.md`.
- Subagents: one fresh reader for this plan.

## Task brief

- Goal: the window is hard to understand. Make it simple and easy to use. Every feature and every control stays reachable.
- Approved actions: commit on `misa-v1`, push `misa-v1` to `main`, install the build to `~/Applications/Misa.app` after a backup to `~/.misa-backup-2026-12-24/`, stopping only the Misa process this session started.
- Not approved: removing any feature, changing stored settings or file formats, changing the engine's routes.

## Context and problem

The window grew one feature at a time, and each feature added a page or a group at the top level.

| Finding | Severity | Evidence |
| --- | --- | --- |
| The sidebar lists 9 pages at one level. Daily pages (Timeline, Chat, Calls, Notes) sit beside maintenance pages (Health, Agents, Models, Plugins). | P1 | `shell.rs` `Section::ALL` has 9 items |
| Settings is one long page with 12 groups and about 25 rows. | P1 | `settings.rs` `fn layout` |
| Some group titles repeat their only row title: Capture/Capture, Notifications/Notifications. | P2 | `settings.rs` `fn layout` |
| On Health every button repeats its row title ("Run doctor" next to "Run doctor"), and destructive Repair and Clean up use the same style as safe checks. | P1 | `health.rs:238`, `health.rs:261`, `health.rs:297` |
| Plugins shows engineering details first: "Built in · v1", job "#7", "attempt 5 of 5". | P2 | `plugins.rs:259`, `plugins.rs:324`, `plugins.rs:327` |

## Goals and non-goals

- Goals: four daily pages in the sidebar; settings and tools behind one Settings entry; shorter Settings pages; buttons that say what they do; destructive actions look destructive.
- Non-goals: new features, changes to the engine, changes to the Agents page layout (left as it is in this pass), new colours or fonts.

## Decision

The sidebar has two modes.

```
App mode                         Settings mode
+---------------------+          +---------------------+
| Timeline      ⌘1    |          | < Back              |
| Chat          ⌘2    |          | PREFERENCES         |
| Calls         ⌘3    |          |  Recording          |  <-- new (Settings split)
| Notes         ⌘4    |          |  Calls and voice    |  <-- new
|                     |          |  Notes and memory   |  <-- new
|                     |          |  App                |  <-- new
|                     |          | TOOLS               |
|                     |          |  AI models          |  <-- was Models
|                     |          |  Agents             |
|                     |          |  Plugins and jobs   |  <-- was Plugins
| Settings      ⌘,    |          |  Maintenance        |  <-- was Health
| ● Recording  [Stop] |          | ● Recording  [Stop] |
+---------------------+          +---------------------+
```

- `Section` becomes: `Timeline, Chat, Calls, Notes, Recording, CallsVoice, NotesMemory, App, Models, Agents, Plugins, Health`. The first four are daily; the rest are settings pages.
- The four new preference pages are all drawn by the existing `Settings` entity, which shows only the groups of the page it is given. No settings code is copied.
- The Settings groups split like this:

| Page | Groups |
| --- | --- |
| Recording | Capture, Keep, Privacy, Apps |
| Calls and voice | Calls, Voice, Notifications |
| Notes and memory | Notes, Memory and goals, Selected text and snippets |
| App | Menu bar, Misa |

- Keys: ⌘1 Timeline, ⌘2 Chat, ⌘3 Calls, ⌘4 Notes, ⌘, opens Settings on the last settings page opened (Recording the first time). "Back" returns to the last daily page. Escape is not bound here, because pages already use it (Timeline leaves search with it). Tab and Shift-Tab still move through every control, so every page stays reachable by keyboard.
- Each `Section` gets an `argument()` name (lowercase letters and hyphens) separate from its display name. `from_argument` matches `argument()` and the aliases, and `main.rs` sends `argument()` to the running Misa when it reopens, because the engine's window route accepts only lowercase letters and hyphens (`routes/control.rs:722`); sending a display name with spaces would fail and push the window back to the keychain.
- `--section`: new names are `timeline, chat, calls, notes, recording, calls-and-voice, notes-and-memory, app, models, agents, plugins, maintenance`. Old names keep working: `settings` opens Recording, `health` opens Maintenance. Matching ignores case as today.
- A hidden plugin still hides its page (Chat, Notes, AI models). If ⌘, would open a hidden page it opens Recording; if Back would return to a hidden page it opens Timeline.
- The sidebar mode is worked out from the open page (`Section::is_settings`), never stored on its own, so every route that opens a page (including Get started's "Open Models", `shell.rs:252`) shows the right sidebar. The shell keeps one extra field, the last daily page, set whenever a daily page opens.
- Collapsed sidebar in Settings mode: Back is an arrow-left icon with the hint "Back"; the two headings become thin divider lines; pages show as icons with hints, as today.
- The settings list scrolls if it does not fit, and the footer stays pinned, so nothing is clipped at the minimum window height (`WINDOW_MIN_HEIGHT`).
- Page titles follow the new names: each preference page is titled with its own name, and Health is titled "Maintenance".

### Options considered

| | A: two sidebar modes (chosen) | B: one long sidebar with a Settings heading | C: Settings page with its own inner list |
| --- | --- | --- | --- |
| Sidebar items in daily use | 4 plus Settings | 12 | 4 plus Settings |
| New code | Sidebar mode switch | Labels only | A second list inside the page, narrow at the smallest window |
| Fails when | Someone looks for Health in app mode: they find it under Settings | It is still a long flat list | Window at its minimum width (`theme.rs` `WINDOW_MIN_WIDTH`): two lists squeeze the content |

RECOMMENDATION: A, because it gives the shortest daily list without a second list fighting for width.

## Copy fixes

- Settings row labels: "Capture" becomes "Capture mode", "Notifications" becomes "Show notifications".
- Health: rows keep a noun title, buttons say a short verb. Status "Recorder status" / Show; Doctor "Doctor" / Run; Check "Database check" / Check; Backup "Backup" / Back up; Unlock "Repair lock" / Clear (it clears a repair lock, `health.rs:50`, and must not read as unlocking encrypted data); Preview clean up "Clean-up preview" / Preview; Clean up "Clean up old data" / Clean up; Repair "Repair database" / Repair. Page title "Maintenance".
- A new `Look::Danger` button (red text, red border) is used for Clean up and Repair, and for their confirm buttons. Safe actions keep `Secondary`.
- Plugins: the first line shows the name only; "Built in · v1" moves to the muted line under it. Jobs drop "#id" from the title line; the muted line reads "Failed · tried 5 of 5 times · 3 min ago"; a job not yet tried reads "Queued · 3 min ago". Failure reasons stay.

## Control-to-home map (every control kept)

| Control today | New home |
| --- | --- |
| Timeline, Chat, Calls, Notes pages | Same pages, app mode |
| Settings groups Capture, Keep, Privacy, Apps | Settings > Recording |
| Settings groups Calls, Voice, Notifications | Settings > Calls and voice |
| Settings groups Notes, Memory and goals, Selected text and snippets | Settings > Notes and memory |
| Settings groups Menu bar, Misa (port, Quit Misa) | Settings > App |
| Models page | Settings > AI models |
| Agents page | Settings > Agents |
| Plugins page (plugins and jobs) | Settings > Plugins and jobs |
| Health page (checks, timings, repairs) | Settings > Maintenance |
| Footer Start/Stop/Open Misa, collapse button, Get started | Unchanged |
| "Settings file only" notice when Misa is off | Shown on each preference page |

## Design

Design files read: `references/design.md`, `design/craft.md`, `design/critique.md`, `design/pages.md`, `design/native.md`. Checklist: one primary action per page (unchanged); destructive actions distinct by colour and word; labels are verbs on buttons and nouns on rows; works at the minimum width (`WINDOW_MIN_WIDTH`), open and collapsed; keyboard reach kept; no new colours (Danger uses the existing `theme.danger`).

## Risks

- Muscle memory: ⌘5 to ⌘9 no longer open pages. README lists the new keys.
- A test or caller using an old section name: old names `settings` and `health` stay as aliases; `models`, `agents`, `plugins` are unchanged.

## Acceptance criteria

1. App mode lists exactly Timeline, Chat, Calls, Notes and Settings; Settings mode lists Back plus the 8 settings pages.
2. Every one of the 12 old Settings groups appears on exactly one preference page (a test checks the union equals `layout()`).
3. `--section settings` opens Recording, `--section health` opens Maintenance; every new name opens its page.
4. ⌘1 to ⌘4 and ⌘, work; Back returns to the last daily page. ⌘, falls back to Recording and Back to Timeline when their target is hidden.
4a. Every `argument()` passes the window route's check (lowercase letters and hyphens), and the reopen path sends `argument()`.
4b. Get started's "Open Models" lands on AI models with the sidebar in Settings mode.
5. Health buttons show the short verbs; Clean up and Repair use the Danger look.
6. Narrow-window picture tests pass for every page, open and collapsed, at the minimum width; in Settings mode also at the minimum height, with the footer's button fully visible. Tests open pages with the `Show` action, not only shortcuts, because settings pages have no number key.
7. Full suite passes.

Success measure: n/a for a light plan; M's own use is the check.

## Rollout and rollback

Install over `~/Applications/Misa.app` after a backup to `~/.misa-backup-2026-12-24/Misa-before-simple-ui.app`. Rollback: copy the backup back.

## Parts

1. Tests first: sidebar modes, section names and aliases, Settings page split union, Health labels. See them fail.
2. Navigation and Settings split in `shell.rs` and `settings.rs`.
3. Health, Plugins and label copy; `Look::Danger`.
4. README, pictures, full suite, install, commit, push.

## Independent check

One fresh reader, one round. Findings and answers:
- Blocking: reopen sends the display name, which would fail the route for multi-word names. Fixed: separate `argument()` name, criterion 4a.
- Must-verify: Get started sets the page directly. Fixed: mode worked out from the open page, criterion 4b.
- Must-verify: collapsed form and minimum height in Settings mode. Fixed: collapsed form defined, list scrolls, criterion 6 extended.
- Must-verify: tests reach pages only by number keys. Fixed: tests use the `Show` action.
- Note: "Unlock data" misleads. Fixed: "Repair lock" / Clear.
- Note: row count wrong. Fixed: about 25.
- Note: hidden targets for ⌘, and Back. Fixed: fallbacks plus criterion 4.
- Note: page titles and the queued job line. Fixed in Decision and Copy fixes.
- Note: no success measure. Marked n/a.

## Changes made

- The sidebar has two modes. App mode lists Timeline, Chat, Calls and Notes, with a Settings row above the footer. Settings mode lists Back, then Preferences (Recording, Calls and voice, Notes and memory, App) and Tools (AI models, Agents, Plugins and jobs, Maintenance). Cmd+1 to Cmd+4 open the daily pages; Cmd+, opens Settings; Back returns to the last daily page.
- The old single Settings page is split into four pages by group. A test checks that the four pages together show every settings group exactly once; removing "Apps" from Recording made it fail, as expected.
- Collapsed, the two settings headings shrink to a 10px divider line, because at the smallest window size the last tool icon was cut off. Pictures at the smallest size now show all ten icons.
- Page titles match their sidebar names ("AI models", "Plugins and jobs", "Maintenance").
- Maintenance rows are named by nouns and their buttons by verbs; Cleanup and Repair use a red danger look.
- Each job reads as one line: state, tries and age ("Failed · tried 5 of 5 times · 3 min ago"), without its id.
- The old window arguments "settings" and "health" still open Recording and Maintenance, so existing menu items and reopen calls keep working.
- No setting, file format or engine route changed.
- Note: the ignored timing test `a_long_day_scrolls_and_shows_its_pictures_in_time` fails in a debug build by design; it needs a release build.

## Open questions

None.
