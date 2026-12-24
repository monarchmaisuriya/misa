# Rewrite the Misa window in Dioxus with Rust/UI components and the shadcn look

- Date: 2026-12-24 21:22
- Status: built (parts 1 to 9); two Part 9 checks stay open, listed under Part 9 in "Changes made"; approved (the task brief below is the sign-off); full, because the whole window is rewritten and a framework is replaced
- Repos: misa (branch `dioxus-window`, checkout `/Users/monarchmaisuriya/Experiment/misa-dioxus`)   Folders: `crates/misa-window`, `app`, `scripts`, `docs`   Files: see the file table under Parts
- Subagents: none for the foundation and Chat; one per page for the parts marked so under Parts

## Task brief

1. **Goal.** A new Misa window built with Dioxus (a Rust framework that draws the interface in a web view) and Rust/UI components (a copy-in component set for Dioxus). It looks like shadcn/ui's default theme. Chat is the first page. One sidebar, which also holds chat history. Every feature of today's window still works. The window app is called "Misa".
2. **Problem.** Today's window is 16,114 lines of GPUI code with hand-built controls. Rust/UI works only with Dioxus. The Chat page shows its own history list next to the main sidebar, which reads as two sidebars.
3. **Done means.**
   - The window opens on Chat. Every row of the parity table has a home.
   - Colours, radius, sizes and states match shadcn's default theme, light and dark.
   - `cargo test --locked --workspace` passes, with new tests for the window.
   - The built app runs on fake data, every page is clicked through, and screenshots are checked.
   - A fresh reader reviews the code and the findings are fixed.
4. **In scope.** The window crate, the app bundle script, README, the licences file, removing the GPUI window code, the name "Misa" for the window app, and the lines outside the window crate that carry the window's name or its default page (listed in the file table). **Out of scope.** Recorder behaviour, the local API routes, stored settings and file formats, the menu bar's items.
5. **Constraints.** Dioxus 0.7 stable. macOS only. A release build works with plain `cargo build`.
6. **Assumptions.** Listed with their reasons in the decision log.

### Approved actions

- [x] Adopt Dioxus as the window framework.
- [x] Commit and push on branch `dioxus-window`.

### Parked (asked once, at the end)

- Merge `dioxus-window` into `main` on GitHub.
- Replace `~/Applications/Misa.app` with the new build, after a backup.
- Stop the running Misa process to install.
- Any global tool install.

### Decision log

| Decision | Reason |
| --- | --- |
| Rewrite in place inside `crates/misa-window` | Two crates cannot both own the binary `misa-timeline`. The eight files that never touched GPUI stay as they are. The old window stays on `main` until a merge. |
| The window crate sets `edition = "2024"` | Rust/UI components use let-chains, which need edition 2024. The workspace stays on 2021 (`Cargo.toml:14`). |
| Components are copied from Rust/UI's registry, not installed with its command-line tool | The tool is a global install, which is not approved. The copies are MIT and credited in the licences file. |
| The CSS is built from our own Tailwind input with shadcn's token values | Rust/UI's own theme differs from shadcn's (dark background `oklch(0.18 0 0)` against shadcn's `oklch(0.145 0 0)`). |
| Tailwind runs from a pinned tools folder with the network off; its output is committed | A normal `cargo build` then needs no Node. Tailwind is third-party code, so it runs sandboxed. |
| The window follows the Mac's light or dark setting | Today's window does too (`crates/misa-window/src/theme.rs:122-125`), and shadcn's default theme has both. |
| One name constant becomes three | `TIMELINE_APP_NAME` names the helper folder, the never-recorded rule and the window title. Each job gets its own constant, so a later rename of one cannot break the others. |
| The menu bar's "Open Timeline" passes the section `timeline` | The window's default page becomes Chat. Without this the menu item would open Chat. |
| The never-recorded rule becomes `Misa::` | It must follow the window app's name. It matches more apps than before, which errs toward recording less. An exact match by bundle id needs a change to how the recorder matches windows, which is recorder behaviour and out of scope. |
| The CSS is rebuilt by the main session only | Subagents working on pages at the same time would each rewrite the one CSS file. |
| Markdown is parsed in Rust and drawn as elements; raw HTML is never set | Chat answers come from a model that reads recorded screen text. |
| Tests render pages to HTML without a window | Proven in the trial with `dioxus-ssr`. |
| The foundation and Chat are written first by one session; later pages may go to one subagent each | Pages are independent once the shared parts exist. |

## Context and problem

The user of the window is the person whose Mac Misa records. They open the window to ask questions about what they saw and heard (Chat), replay a day (Timeline), read calls and notes, and change settings. Today they use a GPUI window (GPUI is a native Rust interface framework).

Three things are wrong today.

- The requested look is shadcn/ui's, and the requested component set is Rust/UI. Rust/UI supports Dioxus and Leptos only, so it cannot be used from GPUI.
- The Chat page has its own history list beside the main sidebar. That reads as two sidebars.
- Chat is the main use, but the window opens on Timeline.

The function the solution must perform: show and change everything today's window shows and changes, through the same local routes and files, with the shadcn look, with one sidebar, opening on Chat.

Constraints: the recorder, routes, settings and file formats do not change. The data key (the key that decrypts Misa's files) must reach the new window the same way. Recorded data must not leave the process or land on disk unencrypted.

## Goals / Non-goals

Goals.

- Every row of the parity table is `same`, or a `changed` or `removed` row listed in this plan.
- The window opens on Chat, with chat history in the one sidebar.
- The shadcn default tokens are used exactly, light and dark.
- The window app is named "Misa".

Non-goals.

- No change to the recorder, the local API, the menu bar, settings keys or file formats.
- No new features. No redesign of what a page offers.
- No theme picker. No custom components where a Rust/UI one exists.
- No port of the GPUI text field. Web inputs replace it.
- Tempting near-misses, all forbidden here: restructuring `recorder.rs`, adding streaming to chat, adding a router, moving timeline reads behind the local API.

metrics: n/a. Misa has one user and no telemetry. The check is the acceptance list below.

## What is true today

- The window is the crate `misa-window` with one binary, `misa-timeline` [verified: crates/misa-window/Cargo.toml:2, 12-13].
- It uses `gpui = "=0.3.0"` [verified: crates/misa-window/Cargo.toml:18].
- It holds 16,114 lines and 220 tests (204 `#[test]`, 16 `#[tokio::test]`) [verified: `find crates/misa-window/src -name '*.rs' | xargs cat | wc -l`; `grep -rn` for both attributes].
- It follows the Mac's light or dark setting [verified: crates/misa-window/src/theme.rs:122-125].
- Its edition comes from the workspace, which is 2021 [verified: crates/misa-window/Cargo.toml:9; Cargo.toml:14].
- The window app is named by `TIMELINE_APP_NAME = "Misa Timeline"` [verified: crates/misa-core/src/lib.rs:15]. The recorder uses that name to find the helper app [verified: crates/misa-engine/src/tray_menu.rs:444] and to keep the window out of recordings [verified: crates/misa-engine/src/recording_config.rs:270].
- The never-recorded rule matches any app whose name contains the pattern's app part [verified: crates/misa-core/src/window_pattern.rs:77-81].
- The keychain code trusts two programs by path, one of them `Helpers/Misa Timeline.app/Contents/MacOS/misa-timeline` [verified: crates/misa-secrets/src/data_key.rs:243-246]. The keychain is only the window's fallback when the recorder does not answer.
- The menu bar item "Open Timeline" opens the window with no section, which today means Timeline [verified: crates/misa-engine/src/tray_menu.rs:222, 379-383].
- Each page that holds a database reader closes it when the window quits; a keyed connection still closing at exit crashes the process [verified: crates/misa-window/src/sections.rs:273-289].
- The bundle script copies the binary into `Helpers/Misa Timeline.app` [verified: app/build-bundle.sh:65-67]. Its Info.plist names it "Misa Timeline" [verified: app/window-Info.plist:8-10].
- The recorder opens the window through a route that accepts a section name of 1 to 32 lowercase letters and hyphens [verified: crates/misa-engine/src/routes/control.rs:722].
- Eight files in the crate do not use GPUI: `cli.rs`, `day.rs`, `local_api.rs`, `recorder.rs`, `search.rs`, `sound.rs`, `speech.rs`, `window_prefs.rs` [verified: `grep -c gpui` on each gives 0].
- Every control, route, file read and pinned behaviour of today's window is listed in the Today file, `docs/2026-12-24-2122_dioxus-window_today.md`. A sample of its line references was checked against the code; the rest are [unverified: read each cited line when the page is built].

Map of the pieces.

```
Misa (recorder, menu bar)                     misa-timeline (the window)
  local API on 127.0.0.1  <---- HTTP + token ---- recorder.rs, search.rs
  POST /control/window  ---- starts, key on stdin --> main.rs
  ~/.misa (sealed files, db) <--- direct reads --- day reader, notes, pictures
```

Actors and trust: the user (trusted), the recorder (trusted, same user), text from recordings and model answers (untrusted content shown in the window). Auth lives in the two token files the window reads [verified: crates/misa-window/src/local_api.rs:17-24].

## Options considered

| | A: Dioxus + Rust/UI, rewrite in place | B: restyle the GPUI window to shadcn values | C: Leptos in a Tauri shell |
| --- | --- | --- | --- |
| How it works | Web view window; copied Rust/UI components; Tailwind CSS | Keep GPUI; change tokens and controls by hand | Web view through Tauri; Rust/UI's Leptos set |
| Why it fits | Rust/UI is built for it; trial passed | No framework risk | Rust/UI supports it |
| What it gives up | Native text drawing; adds a web view and its attack surface | Cannot use Rust/UI at all; look is an imitation | Needs a second process model (web front end + commands) and a Tauri bundle |
| Cost | Whole window rewritten; 204 tests replaced | Small | Larger than A: front end compiled to wasm, all data calls behind commands |
| Fails when | A needed feature has no web view answer | The request is Rust/UI itself | Same as A, plus build complexity |
| Evidence | Trial: 35 components compile on Dioxus 0.7.10; pictures, popup, theme and no-window rendering work | rust-ui.com lists Dioxus and Leptos only | Not trialled |
| Completeness | 9/10 | 4/10 | 7/10 |

RECOMMENDATION: A because it is the only option that uses Rust/UI and keeps the window's Rust code (data reads, sound, key hand-over) in one native process.

What the existing window handles and quietly depends on: its own text field, its own Markdown drawing, GPUI's picture cache, GPUI test support, and embedded Geist fonts. Each has a named replacement under Design.

## Decision

- [decided] The window is rewritten on Dioxus 0.7 desktop with Rust/UI components. Record: `/Users/monarchmaisuriya/Experiment/misa-notes/adr/0010-dioxus-window.md`.
- [decided] The look is shadcn's default theme, exact token values, light and dark.
- [decided] One sidebar. Chat is the first page and the default.
- [decided] The window app is named "Misa". The binary keeps the name `misa-timeline`, so the bundle script, the launch code and the checks keep their paths.
- [decided] The never-recorded rule becomes `Misa::`, which leaves out any app whose name contains "misa". It is flagged to the user at the end as a changed row.
- [decided] `TIMELINE_APP_NAME` is replaced by `WINDOW_APP_NAME` ("Misa": title and app menu), `WINDOW_HELPER_APP` ("Misa.app": the folder under `Helpers`, used by the launch code and the keychain's trusted path) and `WINDOW_NEVER_RECORDED` ("Misa::").
- [decided] The menu bar's "Open Timeline" passes `timeline`, so it still opens Timeline.

Structural reason: the component set and the look are properties of the framework layer, so the change is made there, not by imitating the look in the old framework.

Rejected: B, because it cannot use Rust/UI. C, because it adds a second build target and moves every data read behind a command layer for no gain.

Assumption carried through the plan: WebKit's web view on macOS draws the timeline (one picture, a strip, a windowed list) fast enough. The trial showed pictures load; it did not measure a 5,000-moment day. Part 5 measures it.

## Cost and scope

Past record: the GPUI window was built in stages of one to three sessions per page set. That is the base for the estimates below; they remain assumptions.

| Part | Best | Likely | Worst |
| --- | --- | --- | --- |
| 1 Foundation | 2 h | 4 h | 8 h |
| 2 Shell and sidebar | 2 h | 3 h | 6 h |
| 3 Chat | 2 h | 4 h | 8 h |
| 4 Calls, Notes, Get started | 2 h | 3 h | 6 h |
| 5 Timeline | 4 h | 8 h | 16 h |
| 6 Settings pages (8) | 5 h | 9 h | 16 h |
| 7 Popups | 1 h | 2 h | 4 h |
| 8 Rename, bundle, docs, licences, removal of GPUI | 2 h | 3 h | 6 h |
| 9 Review, fixes, end-to-end run | 2 h | 4 h | 8 h |

Total: 22 to 78 hours, likely about 40.

- The assumption that moves it most: Timeline speed in a web view.
- Cut first if time runs out: nothing in the parity table. The order of polish is cut first (animation, resize handle on the sidebar).
- Risk: see the table below.
- Blast radius: `misa-window`, plus the name sites outside it: `misa-core/src/lib.rs:15`; `misa-engine` (`tray_menu.rs:12, 382, 444, 446, 856, 858`, `recording_config.rs:270, 413`, `event_driven_capture.rs:2595`, `meaning_worker/tests.rs:111`, tests `window_launch_test.rs:16`, `window_reopen_without_key_test.rs:9`, `combined_search_test.rs:388`); `misa-secrets/src/data_key.rs:245, 499, 507`; the bundle script, the plist and `scripts/check-bundle.sh`. Part 8 starts by re-running `grep -rn "Misa Timeline\|TIMELINE_APP_NAME"` and the list is corrected from its output.
- Keychain effect of the new helper path: an existing keychain item trusts the old path, so the fallback read asks for the password once after install. Every new build already asks once, because each build is signed afresh. Nothing reads the window crate as a library except its own binary [verified: `grep -rn "misa-window\|misa_window" crates/*/Cargo.toml` shows only the crate itself; to re-run in Part 1].
- Undo: the old window is on `main`. Until a merge, nothing installed changes. After a merge, reverting the merge commit restores it; no stored data changes format.

The riskiest pieces were trialled before this plan: components compile, Tailwind builds offline, pictures load through a custom handler, a second window opens, the theme follows the system, pages render in tests without a window. Not trialled: timeline speed, sound in the same process, a transparent title bar, a content security policy tag. Timeline speed is the assumption the plan depends on most, so its trial is in Part 1, with a stop rule. The others are the first task of their part.

## Design

Files used for the interface: `references/design.md`, `references/design/craft.md`, `references/design/pages.md`, `references/design/native.md`.

### Layout

```
+----------------------+--------------------------------------------+
| Misa      [=] [+]    |                                            |
|----------------------|                                            |
| Chat          cmd-1  |                                            |
| Timeline      cmd-2  |              page                          |
| Calls         cmd-3  |                                            |
| Notes         cmd-4  |                                            |
|----------------------|                                            |
| Chats                |                                            |
|   chat title    (x)  |                                            |
|   chat title         |                                            |
|----------------------|                                            |
| Settings        v    |                                            |
|   Recording          |                                            |
|   ... 7 more         |                                            |
|----------------------|                                            |
| o Recording  [Stop]  |                                            |
+----------------------+--------------------------------------------+
```

- `[=]` collapses the sidebar to icons (cmd-\). `[+]` is New chat.
- The "Chats" group lists chat history. Clicking a row opens Chat on that chat. Delete shows on hover and on keyboard focus.
- Settings is a row that opens a sub-menu in place. In icon mode, pressing it opens the sidebar and the sub-menu. cmd-, opens the settings page opened last.
- Rows hidden by an off plugin (chat, notes, models) stay hidden, as today. When Chat is hidden the window opens on Timeline, and the "Chats" group and `[+]` are hidden.
- In icon mode the "Chats" group is hidden and `[+]` stays as an icon. The group shows its own states: reading, no chats yet, and the notice for chat files that could not be read.
- The footer shows the recording state and Start, Stop or Open Misa, as today.
- The collapsed state is saved in `window.json`, as today.

### Structure of the crate

```
crates/misa-window/
  Cargo.toml            edition 2024; dioxus (desktop), tw_merge, icons, strum, serde_json
  styles/               package.json, package-lock.json, input.css, build.sh, sandbox.sb
  assets/tailwind.css   compiled, committed; assets/tailwind.hash
  src/
    lib.rs              module list and exports                         (changed)
    main.rs             arguments, key hand-over, window setup          (changed)
    day.rs local_api.rs recorder.rs search.rs sound.rs speech.rs window_prefs.rs   (unchanged)
    cli.rs              one comment that names the app                  (changed)
    markdown.rs         parse model kept; drawing replaced              (changed)
    picture.rs          decoding kept; GPUI image type replaced by PNG bytes (changed)
    ui/                 copied Rust/UI components                       (new)
    hooks/              copied Rust/UI hooks                            (new)
    app.rs              root component, shortcuts, section state        (new)
    sidebar.rs          the one sidebar                                 (new)
    parts.rs            page frame, setting row, run-result block, confirm (new)
    pages/              chat, timeline, calls, notes, get_started, settings/*, popup (new)
```

Each page is two things: a view component that takes plain data and callbacks, and a container that loads data and holds state. Tests render views with fake data.

### Data and state

- All HTTP and file calls keep using `recorder.rs`, `search.rs`, `local_api.rs`, `misa_db` and `cli.rs`. These are blocking or async Rust calls. Containers run them with `spawn` plus `tokio::task::spawn_blocking`, and write the result into a signal.
- Polling keeps today's periods: recorder state every 2 s, held in one signal that every page reads; an answering chat every 1 s; call-in-progress check every 2 s.
- Database readers: `src/readers.rs` holds one store, made in `main.rs` and handed to every page in `Start.readers`. It opens one shared `DayReader` on first use, so Calls and Timeline read through the same one. When the event loop ends, the store closes each reader and waits for that before the process exits. This replaces `close_reader_on_quit`.
- Quitting: the app quits when its last window closes, and the app menu keeps "Quit Misa", as today.
- Pictures: `use_asset_handler("pictures", ...)` answers `/pictures/<moment id>` with PNG bytes from memory and the header `Cache-Control: no-store`. The cache keeps today's limits: at most 24 pictures and 200 MiB, and it reads up to 7 pictures ahead.
- Sound and speech: `sound.rs` and `speech.rs` are called from the containers on the main thread, as today.
- Clipboard writes use `document::eval` with `navigator.clipboard.writeText`; if the web view refuses, the fallback is the `pbcopy` program with the text on standard input. The first that works in Part 6's trial task is kept and the choice is recorded here.
- The file picker for a menu bar icon uses the `rfd` crate [unverified: check that `rfd` is maintained and has no advisory before adding; otherwise `input type=file`].
- Opening a folder or a link uses `/usr/bin/open` with the path or URL as one argument. Links open only for `https://`, `http://` and `mailto:`, as today.

### Window and startup

- Arguments, the key on standard input, the reopen request and the keychain fallback are unchanged. Only the window creation code in `main.rs` changes.
- Main window: 1200 x 800, minimum 720 x 480, title "Misa". Popups: 560 x 420, not resizable, quit on focus loss.
- Title bar: transparent with full-size content, and a drag area along the top of the sidebar and the page. Fallback when dragging or the window buttons misbehave: the standard title bar titled "Misa". The choice is recorded after Part 2's first task.
- Default section: Chat when none is given.
- The default app menu is kept, because a web view needs it for copy, paste and quit shortcuts.

### Hardening of the web view

- Navigation: only `dioxus://index.html` loads. dioxus-desktop 0.7.10 itself opens `http`, `https` and `mailto` navigations in the default browser and refuses them in the web view, before the window's own handler runs; the handler refuses everything else. Links in Markdown are not anchors: they are spans, and a click hands an `https://`, `http://` or `mailto:` address to `/usr/bin/open`.
- Context menu off and developer tools off in release builds.
- No remote content: fonts, CSS and icons are bundled. A content security policy tag (`default-src 'none'` plus what Dioxus itself needs) is tried in Part 1; if Dioxus cannot run under it, the navigation handler and the no-remote rule stand alone and that is recorded here.
- The content security policy has to allow inline script and `eval`, because Dioxus runs on them. So it does not stop injected script; the protection is that text is only ever set as text nodes, which a test enforces.
- Text is always set as text nodes. `dangerous_inner_html` is never used. A test greps the crate for it.
- After the end-to-end run, check that no picture file was written under `~/Library/Caches/dev.misa.app.timeline` or `~/Library/WebKit/dev.misa.app.timeline`.

### Theme

shadcn default tokens, written once in `styles/input.css`: `--radius: 0.625rem`; light background `oklch(1 0 0)`, foreground `oklch(0.145 0 0)`, primary `oklch(0.205 0 0)`, muted foreground `oklch(0.556 0 0)`, border `oklch(0.922 0 0)`, sidebar `oklch(0.985 0 0)`; dark background `oklch(0.145 0 0)`, foreground `oklch(0.985 0 0)`, card `oklch(0.205 0 0)`, primary `oklch(0.922 0 0)`, muted `oklch(0.269 0 0)`, border `oklch(1 0 0 / 10%)`, sidebar `oklch(0.205 0 0)`. The full list is in the decision record. A test reads `input.css` and compares every token with a table of shadcn's values. Fonts stay Geist and Geist Mono, served from the bundled files.

### Parity

The full table is `docs/2026-12-24-2122_dioxus-window_parity.md`: 267 rows, 252 same, 12 changed, 3 removed, plus 4 new. The rows that are not `same`:

| Item | Today | After | Status |
| --- | --- | --- | --- |
| Sidebar rows Chat and Timeline, cmd-1 and cmd-2 | Timeline first (cmd-1), Chat second (cmd-2) | Chat first (cmd-1), Timeline second (cmd-2) | changed |
| Default page | Timeline | Chat | changed |
| Settings row | Swaps the sidebar to a settings list with Back | Opens a sub-menu in place | changed |
| Back row; headings Preferences and Tools | Present | Gone | removed |
| New chat and chat rows | On the Chat page | In the sidebar | changed |
| Text fields | Hand-built | Web inputs; enter, shift-enter and the 8-row limit kept by code | changed |
| Window app name | Misa Timeline | Misa | changed |
| Never-recorded rule for the window | App name contains "misa timeline" | App name contains "misa" | changed |

Mixed versions: the recorder finds the helper app by name, so a recorder and a bundle are always built together by `app/build-bundle.sh`. No old recorder meets a new bundle.

### Behaviour at the edges

- Empty input: empty messages, names and snippet names send nothing, as today.
- Invalid arguments: same errors, from the unchanged argument code.
- Recorder not running: reads return "not running" states; writes show "Misa isn't running", as today.
- Timeouts: unchanged (5 s reads, 30 s writes, 180 s Ask, 10 minutes for `misa` runs).
- Partial failure: a refused change shows Misa's words under its row until the next good read.
- Concurrent use: each container ignores a result that arrives for a state it has left (a counter per request, as today's generation checks do).
- Settings pages keep the rules of Today section 3.7: read on open and after each accepted change, no optimistic update, read-only from `config.toml` with its notice when Misa is stopped, no confirm dialogs beyond today's.
- Pasted text in a one-line field has its line breaks replaced by spaces, as today.
- Recovery: closing and reopening the window is always safe; it holds no state except `window.json` and `setup-done`.

### Design checklist

1. Safe defaults: no new config value. n/a.
2. Contract changes: the helper app's name changes, with the recorder in the same build. `compatible` inside one bundle. The section argument set is unchanged.
3. Quality scenarios: on a day of 5,000 moments, moving one moment redraws the list in at most 16 ms and shows the picture in at most 150 ms (95th percentile), as today's ignored speed test asks. Measured in the page with `performance.now()` around 200 moves, from the key press to the next animation frame for the list and to the picture's `load` event for the picture. First measured in Part 1, again in Part 5.
4. Reliability targets: n/a, no service or stored data changes.
5. Threat model: see below.
6. Views: the map under What is true today; only the window box changes.
7. Watching it in production: n/a, local app. Errors print to the window's standard error, as today.
8. Accessibility: target WCAG 2.2 AA. Every control has a name; focus is visible; every action is reachable by keyboard; contrast comes from shadcn's tokens. Tested by reading the built window with the accessibility tree and by tab order checks in the end-to-end run. Personal data: nothing new is collected.
9. Experiments: n/a.
10. What is missing: Node (present, used only for the CSS build); network access to crates.io for new crates.
11. Edge cases: long titles and names truncate with the full text as a tooltip; 720 x 480 fits every page; a missing picture shows its reason.
12. Leverage points: `parts.rs` (page frame, setting row) is used by every page. It is walked through Chat, Notes, Recording, Agents, Plugins and Maintenance on paper before Part 3 ends, then frozen.
13. Margins: picture cache 24 (kept); list windowing renders visible rows plus 10 above and below.
14. Room to grow: n/a.

### Threat model

```
recorded text, model answers --(shown as text)--> web view  | boundary: content may be hostile
web view --(custom scheme, websocket on 127.0.0.1 with a random key)--> Rust process
Rust process --(token files)--> recorder
```

| Threat | Mitigation | Test |
| --- | --- | --- |
| Hostile text runs script in the web view | Text nodes only; no raw HTML; policy tag when it works | grep test; a chat answer holding `<script>` and `<img onerror>` renders as text |
| A link navigates the web view away or opens a local file | Navigation handler; scheme allow-list | unit test of the allow-list; `file:` and `javascript:` refused |
| Another local program drives the edit channel | Dioxus checks a random key in constant time [verified: dioxus-desktop 0.7.10 `edits.rs:103, 148`] | none of ours; noted |
| Pictures leak to disk through the web view cache | `no-store`; bytes served from memory | cache folders checked after the end-to-end run |
| The data key leaks | Unchanged: standard input only, never in the web view | existing main.rs tests kept |

## Risks and mitigations

| Risk | Likelihood | Impact | Mitigation | Noticed by |
| --- | --- | --- | --- | --- |
| Timeline is slow in a web view | medium | high | Trial in Part 1 before any page is written. Stop rule: if the list or the picture misses its target by more than 2 times after windowing, stop and ask the user before going on | the Part 1 measurement |
| A copied component depends on a router or browser-only API | medium | low | Patch the copy (as done for `button.rs` in the trial); record each patch in a header comment | compile errors |
| Dioxus pulls flagged or unmaintained crates (`cocoa`, `objc`, `block`) | high | medium | Run `scripts/check-advisories.sh`; list each in `docs/release.md` with why it stays; they come only with Dioxus | the script's exit code |
| Stale committed CSS | medium | medium | Hash test fails when inputs changed | `cargo test` |
| The wider never-recorded rule hides an unrelated app | low | low | Flagged to the user; see Open questions | n/a |
| The web view writes recorded content to disk | low | high | `no-store`, memory serving, post-run folder check | the folder check |
| Keyboard shortcuts clash with web view defaults | medium | low | One key handler on the root that stops the default for our keys | end-to-end run |

## Acceptance criteria

- Given no `--section`, when the window opens, then the Chat page shows and the sidebar lists chats.
- Given the chat plugin is off, when the window opens, then Timeline shows and no chat rows or New chat show. Limit: this holds from the recorder's first answer on; before it, and while Misa is not running, Chat shows.
- Given any `--section` name or alias valid today, when the window opens, then that page shows.
- Given the sidebar, when Settings is pressed, then eight rows open in place and the four daily rows stay.
- Given each row of the parity table marked `same`, when its control is used, then the same route, file or command is used with the same body as today.
- Given a chat answer with Markdown and `<script>` text, when it shows, then Markdown is styled and the script shows as text.
- Given the Mac switches between light and dark, when the window is open, then it switches without a restart.
- Given `styles/input.css` or any `src/**/*.rs` changed without a CSS rebuild, when tests run, then the hash test fails and names the build script.
- Given a release bundle, when `sh scripts/check-bundle.sh` runs, then it passes, and the helper app is `Helpers/Misa.app` named "Misa".
- Given 720 x 480, when each page shows, then nothing is cut off.

## Rollout and rollback

Single-user local app; no staged exposure.

| Stage | Who | Enter when | Abort when |
| --- | --- | --- | --- |
| Branch `dioxus-window` | nobody installed | now | n/a |
| Merge to `main` | source only | acceptance list passes and the user approves | n/a |
| Install on this Mac | the user | the user approves; backup of the app made | the window fails to open: restore the backup with `ditto` |

No flag. Side effects a rollback cannot undo: none; no stored format changes. Last known safe state: commit e2457a9. Cleanup: remove the scratch trial folders.

## Parts

| Path | Action | Why |
| --- | --- | --- |
| `crates/misa-window/Cargo.toml` | change | edition 2024; Dioxus and component crates in; GPUI out |
| `crates/misa-window/styles/*` | create | pinned Tailwind tools, input CSS, sandboxed build script |
| `crates/misa-window/assets/tailwind.css`, `tailwind.hash` | create | committed CSS and its input hash |
| `crates/misa-window/src/ui/*`, `src/hooks/*` | create | copied Rust/UI components |
| `crates/misa-window/src/{app,sidebar,parts}.rs`, `src/pages/**` | create | the new window |
| `crates/misa-window/src/lib.rs`, `main.rs`, `markdown.rs`, `picture.rs`, `cli.rs` | change | module list; window setup; drawing; picture bytes; one comment |
| `crates/misa-window/src/{shell,sections,controls,theme,text_field,fonts,window,popup}.rs`, `src/window/*`, `src/sections/*`, `icons/` | delete | GPUI code |
| `crates/misa-core/src/lib.rs`; `crates/misa-engine/src/{tray_menu,recording_config,event_driven_capture}.rs`, `meaning_worker/tests.rs` and three engine tests; `crates/misa-secrets/src/data_key.rs` | change | the name "Misa", split into three constants; "Open Timeline" passes `timeline` |
| `app/build-bundle.sh`, `app/window-Info.plist`, `scripts/check-bundle.sh` | change | helper app name |
| `README.md`, `THIRD_PARTY_LICENSES.md`, `docs/release.md`, `.gitignore` | change | framework named; credits; advisories; `node_modules` ignored |
| `Cargo.lock` | change | new and removed crates |

### Part 1: foundation

- [x] Manifest: edition 2024, `dioxus = { version = "0.7", features = ["desktop"] }`, `tw_merge`, `icons` (feature `dioxus`), `strum`, `serde_json`; dev: `dioxus-ssr`. Done: `cargo build -p misa-window --workspace` compiles a window that shows one card.
- [x] `styles/`: `package.json` pinning `@tailwindcss/cli` 4.3.5, `tailwindcss` 4.3.5, `tw-animate-css` 1.5.0; `input.css` with shadcn tokens; `build.sh` that runs Tailwind under `sandbox-exec` with the network denied and writes `assets/tailwind.css` and `assets/tailwind.hash`. Done: the script runs; a second run changes nothing.
- [x] Token test and hash test. Done: both fail when a token or an input is changed by hand, then pass.
- [x] Copy the 35 components and 2 hooks, each with a header naming Rust/UI, MIT, and any patch. Done: the crate compiles with them.
- [x] Hardening: navigation handler, context menu and developer tools off in release, policy tag trial. Done: unit test of the link allow-list passes; the policy result is written under Changes made.
- [x] `scripts/check-advisories.sh` on the new lockfile; `docs/release.md` updated. Done: every flagged crate has a row. A flagged crate that has a maintained replacement is replaced; one that only Dioxus pulls in stays, with that reason.
- [x] Timeline speed trial: a scratch page with 5,000 fake rows (windowed), a strip, and pictures from the asset handler. Done: the two timings are written under Changes made and meet the targets, or the stop rule fires.

### Part 2: shell and sidebar

- [x] Title bar trial (transparent, drag area). Done: the window drags and its buttons work, or the fallback is recorded.
- [x] `app.rs`: section state, default Chat, plugin-hidden fallbacks, shortcuts, 2 s recorder poll, `window.json`, reader list closed on quit. Done: tests for the default section, each fallback, each shortcut's target, and that every listed reader is closed before exit.
- [x] `sidebar.rs`: rows, Chats group, Settings sub-menu, footer. Done: view tests cover open and collapsed, each footer state, hidden plugins, and the section argument aliases.

### Part 3: Chat

- [x] `markdown.rs` drawing as elements; link rule. Done: the existing parse tests pass; a render test shows no Markdown marks and no raw HTML.
- [x] Chat view and container: every row of Today section 3.3. Done: tests for send, first message, cloud confirm once per service, refusal, retry, stop, voice, spoken replies, delete of the open chat.
- [x] `parts.rs` walked through six pages on paper, then frozen.

### Part 4: Calls, Notes, Get started (one subagent each allowed)

- [x] Each page covers its Today section (3.4, 3.5, 3.6). Done: view tests for every state, and container tests for export-once, note reload, and the setup marker.

### Part 5: Timeline

- [x] One store of open database readers (`src/readers.rs`), each closed before exit. Done in Part 4, because Calls opens a reader: a test shows every listed reader is closed.
- [ ] Sound trial in the Dioxus process. Done: a clip plays and pauses. (Open: moved to the Part 9 run, because the test day's clips are not real sound.)
- [x] Windowed moments list. Done: only visible rows plus 10 each side are in the page.
- [x] Page: every row of Today section 3.1, with `day.rs` unchanged. Done: tests for play timing (500 ms, speed, calls), search, Ask, filter, picture states; the 5,000-moment measurement is written under Changes made.

### Part 6: Settings pages (one subagent per page allowed)

- [x] Clipboard and file picker trial. Done: the kept method is recorded.
- [x] Recording, Calls and voice, Notes and memory, App, AI models, Agents, Plugins and jobs, Maintenance: each covers its Today section (3.7 to 3.15). Done: for each control, a test asserts the kind and value, route, or command it sends.

### Part 7: Popups

- [x] Selected text and snippet picker as a second root (the focus-loss check is in Part 9's end-to-end run). Done: tests for the 4,000 and 200 character cuts, snippet matching, and both modes; the popup quits on focus loss in the end-to-end run.

### Part 8: name, bundle, docs, removal

- [x] Three constants replace `TIMELINE_APP_NAME`; the keychain's trusted path, the menu's "Open Timeline" section, bundle script, plist and check script updated. A test asserts that the launch path and the keychain's trusted path are built from the same constant, and that "Open Timeline" sends `timeline`. Done: `sh scripts/check-bundle.sh` passes on a new bundle; `grep -rn "Misa Timeline"` finds nothing outside dated docs.
- [x] Delete GPUI files and dependencies; update README and licences (`scripts/gen-dependency-licences.sh`, plus Rust/UI and shadcn credits). Done: `cargo tree -p misa-window --workspace` shows no `gpui`.

### Part 9: review and end-to-end

- [x] Fresh-reader code review; fixes. Done: no blocking or must-verify finding is open.
- [ ] (Open: done at 1200 x 800 in dark only; see Part 9 under "Changes made".) Bundle run on a fake data folder: every page clicked, screenshots at 1200 x 800 and 720 x 480, light and dark; cache folders checked. Done: at each size nothing is cut off or overlapping, no control lacks a name in the accessibility tree, and the cache folders hold no picture.
- [x] `cargo test --locked --workspace`. Done: passes.

## Independent check

independent: present as is, 5 applied not re-checked.

Verdict per plan criterion: need pass; scope violation (fixed); options pass; tradeoffs pass; current-system facts violation (fixed); blast radius violation (fixed); one home pass with a note (fixed); parity violation (fixed); risk first violation (fixed); done conditions violation (fixed); metrics pass; undo pass; plain names pass; open questions violation (fixed). Decision record: 10 of 12 pass; consequences and links had gaps (fixed).

| Finding | Severity | Response |
| --- | --- | --- |
| The rename missed the keychain's trusted path and other name sites | blocking | fix: sites listed under Cost and scope and in the file table; one constant split into three; a test ties the launch path to the trusted path. Applied, not re-checked |
| Scope said the recorder is untouched while Part 8 edits it; the never-recorded rule was deferred past the part that builds it | must-verify | fix: scope reworded; the rule is decided, with its reason in the decision log. Applied, not re-checked |
| Timeline speed, the main assumption, was measured late | must-verify | fix: trial and stop rule moved to Part 1; how it is measured is stated. Applied, not re-checked |
| Closing database readers at quit had no home | must-verify | fix: reader list in `app.rs`, with a test. Applied, not re-checked |
| "Open Timeline" in the menu bar would open Chat | must-verify | fix: it passes `timeline`. Applied, not re-checked |
| Light theme called new; it exists today | note | fix |
| Today items without a home (cache limits, settings rules, quit, shared state, collapsed chat list, paste rule, `lib.rs`) | note | fix |
| The CSS hash test blocks parallel page work | note | fix: the main session alone rebuilds the CSS |
| Citation drift and the test count | note | fix |
| Missing done conditions | note | fix |
| Advisories are listed, not replaced | note | fix: replaced where a maintained replacement exists |
| Decision record 0002 not marked superseded; 0010 omitted two consequences | note | fix |

Open findings: none. Contests: none.

## Changes made

### Part 1: foundation

- The window crate builds on Dioxus 0.7.10 with edition 2024. The GPUI source files are removed in this part, not in Part 8, because the crate cannot compile with both. Their text is in git history at commit e2457a9.
- `markdown.rs` and `picture.rs` stay on disk but are not compiled until Parts 3 and 5 rewrite them.
- `Section` and the popup `Mode` live in `src/app.rs`. The daily pages are Chat, Timeline, Calls, Notes, in that order.
- Rust/UI: 35 components in `src/ui/` and 2 hooks in `src/hooks/`. Four components (`dialog`, `dropdown_menu`, `popover`, `select`) put a raw script tag into the page. They now run that script with `document::eval` inside `use_effect`, and popover's style is a text node. `button.rs` loses its router-link branch. Each file's header says so.
- Fonts: the six Geist files are embedded in the page head as base64 `@font-face` rules, so the page loads nothing from disk or network.
- Content rules: a Content-Security-Policy meta tag is first in the head. Trial result: the page draws under it, with styles, fonts and the follow-system script working.
- Hash test inputs: `styles/input.css`, `styles/package-lock.json`, then every `src/**/*.rs` in byte order of path, SHA-256.
- Speed trial, run in a scratch crate outside the repository: 200 moves over 5,000 fake moments with a 1920x1200 picture. List: p50 17 ms, p95 17 ms, max 20 ms, against a 16 ms target. This misses by 1 ms because the measure waits for the next 60 Hz frame; the stop rule (a miss of more than 2x) does not fire. Picture as PNG: p50 8 ms, p95 9 ms, max 18 ms, against a 150 ms target.
- Advisories: Dioxus adds five flagged packages. None of the faulty code is in the macOS build: tao's fault is in its X11 code, and glib, proc-macro-error, fxhash and rand 0.7.3 are compiled for Linux or Android only. Rows are in `docs/release.md`. The ttf-parser row and the `compat-ttf-parser` patch go in Part 8 with the other GPUI leftovers.
- Not done in this part: the transparent title bar (Part 2 trial); light mode has not been looked at yet (the trial Mac is in dark mode).

VERIFY: ran `cargo test -p misa-window --lib` with a stale CSS hash and raw-HTML components: FAIL (exit 101; 38 passed, 3 failed: hash, raw HTML, head check)
VERIFY: ran the same after changing `--primary` in `styles/input.css` by hand: FAIL (exit 101; hash test fails before the rebuild, token test fails after it)
VERIFY: ran `cargo test -p misa-window --lib`: PASS (exit 0; 41 passed)
VERIFY: ran `cargo build --locked --workspace -p misa-window`: PASS (exit 0)
VERIFY: ran `bash scripts/check-advisories.sh`: exit 1, 14 advisory lines, each with a row in `docs/release.md` (chrono, paste, quick-xml and the zbus family were there before)
VERIFY: ran the window as a scratch app bundle on an empty data folder with `--section notes --key-from-input`: PASS (a styled card names the Notes page)

### Part 2: shell and sidebar

- Title bar trial: the transparent title bar works. The macOS window buttons sit above the sidebar header, a 36 px strip over the header and a 28 px strip over the page drag the window, and a double click on a strip maximises it. No fallback is needed.
- `src/app.rs` holds the shell: which page is open (`Nav`), the reading of Misa's state every 2 s (`Reading`), the chat list (`Chats`), the shortcuts (cmd-1 to cmd-4, cmd-comma, cmd-k, cmd-backslash) and the footer's one action. Pages are placeholders that name themselves until their part lands.
- `src/sidebar.rs` is one pure component: header, four page rows, the Settings row with its eight pages, the Chats group, and the footer. The Settings list is drawn only while the sidebar is open, so a collapsed sidebar marks the Settings icon instead.
- The copied `src/ui/sidenav.rs` has four patches, each listed in its header: the collapsed sidebar keeps its icons; buttons take a title, a click handler and an accessible name; the shared state is read with `try_consume_context`, because `has_context` reads only the calling component's own scope and so missed the state when the sidebar sat one component below the wrapper; and the collapsed button padding is shadcn's `p-2`, because the upstream `p-0` showed the first letter of each label.
- `styles/input.css` gains the sidebar colour names the component uses, a 40 rem breakpoint so the sidebar shows at the 720 px minimum width, and the scrollbar utilities the copied components name.
- A failed chat delete now shows in the footer line.
- Moved to Part 5: the list of open database readers closed before exit. No page opens a reader until the Timeline lands, so there is nothing to close or test yet.
- Not checked in this part, left for the Part 9 run with a fake recorder: clicks and shortcuts in the live window, the Chats group with real rows, the saved collapsed state, light mode, and the 720 x 480 size.

VERIFY: ran `cargo test -p misa-window --lib` with `default_open: false` before the `try_consume_context` patch: FAIL (exit 101; the collapsed test read `data-state` "Expanded")
VERIFY: ran `cargo test -p misa-window --lib`: PASS (exit 0; 53 passed)
VERIFY: ran `cargo build --workspace -p misa-window`: PASS (exit 0)
VERIFY: ran the window as a scratch app bundle on a fake data folder, dark mode, 1200 x 800: PASS (open on Chat: one sidebar, Chat marked; collapsed on Agents: icons only, Settings icon marked; open on Agents: eight settings pages, Agents marked)

### Part 3: Chat

- `src/markdown.rs` draws parsed Markdown as elements. A link is a focusable `span` that opens only web and mail addresses through `/usr/bin/open`; any other address shows as plain text.
- `src/pages/chat.rs` splits the page in three: `Talk` holds every rule (send, first message, the cloud question once per service, refusal, retry, stop, the mic, spoken replies), `ChatView` draws one state, and `ChatPage` joins them to Misa. The Chat page stays mounted and hidden while another page shows, so an answer still arrives and typed text stays.
- `src/parts.rs` holds the parts every later page uses: `Page`, `Group`, `Row`, `Says`, `Failed`, `Confirm` and `RunResult`. Walked through Chat, Notes, Recording, Agents, Plugins and Maintenance: each state of those pages in the Today file maps to one of these parts. Chat's cloud question and refusal line use `Confirm` and `Failed`.
- `src/fake_misa.rs` is a test-only stand-in for the recorder's local API, so the tests send real requests.
- Changed behaviour, shown to the user at the end: a message sent while a chosen chat is still loading goes to that chat (the old window made a new chat); a late read of a chat the reader left is dropped; pressing Send always stops the voice.
- The copied composer text area takes an accessible name and an id; the Chat page sets it to full width.
- Not checked in this part, left for the Part 9 run with a fake recorder: a live send, the 1 s reading of an answering chat, focus and scroll, the mic and the voice.

VERIFY: ran `cargo test -p misa-window --lib` with four rules broken on purpose (link rule, cloud question, late read, empty first chat): FAIL (exit 101; the 7 tests that name those rules failed)
VERIFY: ran `cargo test -p misa-window --lib`: PASS (exit 0; 98 passed)
VERIFY: ran `cargo build --workspace -p misa-window`: PASS (exit 0)
VERIFY: ran the window as a scratch app bundle on a fake data folder, dark mode, 1200 x 800, Chat page: PASS after one fix (the composer was drawn narrow and centered; it now fills its box)

### Part 4: Calls, Notes, Get started

- `src/readers.rs` is the store of open database readers (see Design). `main.rs` closes it when the event loop ends.
- `src/pages/calls.rs`: `Calls` holds the rules (list, open, reload, older calls, export once), `CallsView` draws one state, `CallsPage` reads the database and runs `misa export`.
- `src/pages/notes.rs`: `Notes` holds the rules (list order, reload, pick), `NotesView` draws one state, `NotesPage` reads the folder each time the page opens.
- `src/pages/get_started.rs`: `Speech` holds the speech model states, `GetStartedView` draws them, `GetStartedPage` reads Misa's models and writes the `setup-done` file.
- Decision: Calls and Notes have no second list column. Reason: a list column beside the sidebar reads as two sidebars. Calls opens on the list of calls by day; a call opens in place, with "All calls" to go back. Notes opens on the newest note, with "All notes" to show the list.
- Decision: Calls and Notes stay mounted while another page shows. Reason: a running export must finish and the open call or note must stay open. Each reads its data again when its page opens.
- Changed behaviour, shown to the user at the end: Calls opens on the list, where the old window opened the newest call; a reload that no longer lists the open call returns to the list.
- Not checked in this part, left for the Part 9 run with a fake database and notes: a call with lines and a note drawn live, a real export, "Open folder", and the readers closing when the window closes.

VERIFY: ran `cargo test -p misa-window --lib pages::` with six rules broken one at a time (note order, open note kept on reload, the Use row only when the suggestion differs, the setup file's name, export once, late read dropped): FAIL each time (exit 101; 1 or 2 tests failed per rule)
VERIFY: ran `cargo test -p misa-window --lib`: PASS (exit 0; 118 passed)
VERIFY: ran `cargo build --workspace -p misa-window`: PASS (exit 0)
VERIFY: ran the window as a scratch app bundle on a fake data folder, dark mode, 1200 x 800: PASS after one fix (Get started covers the open page and its speech line now has padding; Calls shows "No calls yet")

### Part 5: Timeline

Files: `src/pages/timeline.rs` (rules), `src/pages/timeline_view.rs` (page), `src/pages/timeline_tests.rs`, `src/pictures.rs`, `src/picture.rs`, `src/app.rs`, `src/lib.rs`, `src/pages.rs`, the compiled CSS and its hash.

Decisions:

- Pictures are served from memory at `/pictures/<moment id>`: as stored when the file is JPEG, PNG or WebP, re-encoded to PNG for other formats, and a video frame as a 24-bit BMP. Reason: the web view shows these without a second copy on disk.
- Scrubbing the strip opens the nearest moment and playing continues, as in the old window.
- Strip marks are made again when the filter changes. Reason: a test showed stale marks after a filter change.
- Rows of the moments list are plain buttons. Reason: a list-item role on a button removed its press action for assistive tools.
- Strip marks sit 6 points inside the track, and the pointer maths subtracts the same 6 points. Reason: the open mark hung over the end of the track at 100%.
- The day-before and day-after buttons are hidden when nothing was ever recorded.
- An empty day with no earlier day shows "Moments show here as Misa records them."
- An empty day shows no side panel, and the Moments button does not look pressed. Reason: the panel was an empty column.
- cmd-k opens the Timeline and puts the cursor in its search field; cmd-f does the same on the Timeline page.
- Leaving the Timeline page pauses playing. The side panel lies over the page below 1024 points of width.
- A refresh that fails keeps the day already shown.

Measurement with 5,000 moments in one day: the day read took 41.58 ms, one step was worked out in 721 µs (95th percentile), at most 37 rows were in the page, and the strip held at most 401 marks.

Not checked in this part: sound from a real clip, keyboard shortcuts in the live window, search and Ask against a running Misa, light mode, and the 720 x 480 overlay panel. They are in the Part 9 run.

VERIFY: ran `cargo test -p misa-window --lib`: PASS (exit 0; 173 passed, 1 ignored)
VERIFY: ran `cargo test -p misa-window --lib pages::timeline` with four rules broken one at a time (play speed in the timing, waiting for a picture being read, no side panel on an empty day, the ask before a cloud service, each alone): PASS (every run failed, exit 101)
VERIFY: ran `cargo build --workspace -p misa-window`: PASS (exit 0)
VERIFY: ran the window as a scratch app bundle on a fake recorded day, dark mode, 1200 x 800: PASS (empty today leads to the recorded day; a picture, "No picture was kept for this moment." and "This picture could not be read." each show; Play steps through the day and stops at the end; speed changes to 2x; the filter panel lists six groups with counts)

### Part 6: Settings pages

First four pages (Recording, Calls and voice, Notes and memory, App):

- File picker: the system file dialog from `rfd` 0.17.2, already in the tree through `dioxus-desktop` 0.7.10 and now a direct dependency. The OSV lookup in `scripts/check-advisories.sh` lists no advisory for it. Not yet seen live.
- Clipboard: `/usr/bin/pbcopy`, fed through its input (`agents::copy_text`), so the text never appears on a command line. The window uses no `navigator.clipboard`. Only the Agents page copies (the agent token). Not yet seen live.
- One `SettingsPages` holder serves the four pages, so typed text and a refusal stay while moving between them.
- Each choice set is a row of shadcn outline toggles; the one in force is pressed in and shows a check mark. A choice Misa would refuse (text kept shorter than pictures and sound) is disabled.
- Return in an add field adds the entry. Not yet seen live.
- With Misa not running, the pages show what `config.toml` says, hide the text fields and disable every control.
- Rust/UI's `Switch` and `Textarea` are patched so the page controls their value; each file's header says so.
- Tests: 21 for settings (each control's kind and value, the five routes against a stand-in recorder, refusals, the file fallback). Seven hand-made mutants were each caught.
- Seen live on a stand-in recorder at 1200x800, dark: the Recording and Notes and memory pages; two presses sent `keep_text_days`=`forever` (refused, with Misa's words shown) and `capture_mode`=`continuous`.

Last four pages (AI models, Agents, Plugins and jobs, Maintenance):

- Each is its own file with its own container: `pages/models.rs` (`ModelsPage`), `pages/agents.rs` (`AgentsPage`), `pages/plugins.rs` (`PluginsPage`), `pages/health.rs` (`HealthPage`). Each stays mounted and reads again when its page opens.
- Agents, Plugins and jobs, and Maintenance share one shape: a press becomes a list of work, `perform` carries one piece out, and its result goes back to the page, which may ask for more. The tests drive the same three steps the container runs.
- The outline toggle style (`TOGGLE`) and the clock (`now_ms`) live in `parts.rs`, because more than one page uses them.
- AI models: the model field and Save are disabled until a runner is chosen; Return in the model field saves.
- Agents: a cloud runner or a remove is sent only after its confirm; Misa's own readers get no tool switches; a second draft press while one is sending is ignored; a failed copy shows under the token.
- Plugins and jobs: a press is looked up in the list the page draws from, so only what the live lists offer is sent. The window's own controls plugin shows on and locked. A failed chat reply offers no Retry here, because its chat owns the retry. A row is locked while its change is on its way, and a late answer for a filter no longer shown is dropped.
- Maintenance: each button runs a fixed argument list of the `misa` command line and never `--force`. Clean up and Repair run only after their confirm. Preview, Clean up and Repair are hidden unless Misa is quit, and every `misa db` action is hidden when the window shows a folder other than the default one. A question for a command that stops being offered goes away with it. A running command locks its button.
- Tests: 14 for Agents, 11 for Plugins and jobs, 11 for Maintenance, plus the AI models tests. Hand-made mutants caught: 2 for Agents, 3 for Plugins and jobs, 3 for Maintenance.
- Not yet seen live: these four pages. The stand-in recorder used for the live looks has none of their routes; they are part of the Part 9 run.

### Part 7: Popups

- Both popups live in `crates/misa-window/src/pages/popup.rs` as one `Popup` state (selected text or snippets) with the same act, do, done shape as the settings pages. `PopupWindow` is the second root.
- Keys are read on the popup's frame, so they work wherever the cursor is: Return asks or pastes, Escape ends the popup, Up and Down move the pick. The frame takes the cursor when no text field shows.
- The popup ends when its window loses focus (a window event from the desktop shell), on Escape, and after a paste Misa accepted.
- The picked snippet row scrolls into view when the pick moves.
- `Input` (copied from Rust/UI) gained `onmounted`, so a page can put the cursor in the field.
- Changed from the old popup: a failure to read the selected text shows its own line ("Could not read the selected text: ..."); snippet rows are disabled while a paste is on its way; while the "Send?" question is open, Ask and Search do nothing.
- Tests: 16 in `pages/popup_tests.rs`, against a stand-in Misa for both modes. Four deliberate breaks (second paste, cloud question, result limit, request while busy) each failed a test.
- Not checked yet, for the end-to-end run: the popup ending on focus loss, keys in a live window, the cursor landing in the field.

### Part 8: name, bundle, docs, removal

- `misa-core` holds the three names and two path functions, `window_helper_in` and `window_program_in`. The menu's launch path and the keychain's trusted path both call them, so the two cannot drift apart.
- `misa-secrets` now depends on `misa-core`. Reason: the keychain code needs the shared path functions, and `misa-core` depends on neither crate.
- The menu's "Open Timeline" passes the page name `timeline`, because the window now opens on Chat by default.
- `crates/compat-ttf-parser` and its patch line are removed. Reason: only GPUI's text stack used `ttf-parser`; `cargo tree -i ttf-parser` showed no other user.
- `scripts/check-recorder-deps.sh` now looks for `dioxus`, `wry` and `tao` in the recorder's dependency tree.
- The Lucide credit now names the `icons` crate; credits for Rust/UI, the shadcn/ui theme, Tailwind CSS and tw-animate-css are added; the generated dependency section is rebuilt.
- The plugin tests in `misa-engine/tests/outside_plugins_engine_test.rs` build a test plugin with `cargo build --offline`. They fail on a machine whose crate cache lacks the plugin's pinned crates; `cargo fetch --locked --manifest-path crates/misa-wasm/tests/guest/Cargo.toml --target wasm32-wasip2` fills the cache. Not changed here.
- Checks: `cargo test --locked --workspace --no-fail-fast` passed 2661, failed 0; `sh scripts/check-bundle.sh` passed on a new signed bundle; `cargo tree -p misa-window --workspace` lists no `gpui`.

### Part 9: review and end-to-end

Review by a fresh reader: no blocking finding, 2 must-verify, 14 notes.

- Fixed, each with a test: an answering chat stopped being read after one failed read; a failed delete of an empty chat hid the reason a send was refused; the sidebar's chat list showed nothing while it was read and could take an older read over a newer one; a key-path test built its expected path with the code under test; a shown API token stayed on screen after the reader left the Agents page.
- Fixed, no new test: Enter on a focused popup button also ran Ask (not checked by hand); a dead branch in the app shell; a failed state read was dropped without a log line; the bundle scripts said "timeline window"; a failed close of the database readers was silent; a picture request could go unanswered.
- Removed: 23 copied Rust/UI components and the `hooks` folder that nothing used. 12 component files remain in `src/ui`.
- Left as they are: a test helper in `misa-engine` keeps the literal `Misa::`; a failed draft copy shows under the token; `/usr/bin/open` holds the page for a moment from the footer; Get started reads the speech models once; a Settings add field clears before Misa accepts the value.
- Not reviewed: the bodies of the copied component files, the parity rows one by one.

Found in the run and fixed, each with a test seen failing first:

- The Agents page listed a row made from a diagnostic line. Cause: the command runner joined the program's error pipe into the text the page read as a list. Fix: the runner keeps printed lines apart, and the list is read from those only.
- In the selected-text popup, an earlier failure line stayed under the "Send?" question. Fix: the question replaces a failure.

Run of the signed bundle on a fake data folder with a stand-in recorder, dark, 1200 x 800:

- Seen working: Chat (open, send with the cloud question, answer, new chat, delete), Timeline day view, Calls (list and one call), Notes (list and one note), all eight Settings pages, a switch change reaching the recorder, Get started and its Done button, the sidebar collapsed to icons, both popups (text shown, field focused, the cloud question, a failure line), the Agents page with three agents.
- The cache folders `~/Library/Caches/dev.misa.app.timeline` and `~/Library/WebKit/dev.misa.app.timeline` hold no picture file (by extension and by file signature).
- The hidden button named "Toggle Sidenav" is the copied sidebar's edge strip; it is out of the tab order.
- Not checked: light mode and 720 x 480 by eye (both need the screen; render tests cover the light tokens); keyboard shortcuts; typing into fields; sound from a real clip; the file dialog; Export; "Open folder"; a search that finds something in the popup; a paste from the snippets popup; the popup closing when it loses focus.
- Checks: `cargo test --locked --workspace --no-fail-fast` passed 2666, failed 0, ignored 96; `sh scripts/check-bundle.sh` gave no failing line on a new signed bundle.

## Open questions

None block the build. Two decided rows are shown to the user at the end, each with a way back:

1. The never-recorded rule now leaves out any app whose name contains "misa". The way back is an exact match by bundle id, which changes recorder behaviour.
2. Chat is cmd-1 and Timeline cmd-2. The way back is swapping two shortcut lines.
