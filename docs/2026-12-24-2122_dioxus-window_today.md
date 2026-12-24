# misa-window (GPUI) feature inventory

Source root for every path below: `crates/misa-window/src/`. Lines are from the checkout at `/Users/monarchmaisuriya/Experiment/misa-dioxus`.

Notes on notation:
- "recorder::x" means a function in `recorder.rs`. Every recorder function talks to `http://127.0.0.1:<port>/control/<route>` with `Authorization: Bearer <control-token>` (see part 4).
- Labels are quoted exactly. Where the code holds the Mac Command-key glyph (U+2318) this file writes `[CMD]`, and where it holds other non-ASCII glyphs they are named in words, because this file is plain ASCII.
- "unclear:" marks something the source did not settle.

---

## 1. Startup and windows

### 1.1 Command line (main.rs, not cli.rs)

`cli.rs` does NOT parse arguments; it runs the `misa` program for window actions (see 1.6). Argument parsing is `arguments()` in main.rs:20-50.

Usage string (main.rs:21-22): `usage: misa-timeline [--data-dir <folder>] [--section <name> | --popup <selection|snippets>] [--key-from-input]`

| argument | value | effect | rules | file:line |
| --- | --- | --- | --- | --- |
| `--data-dir` | folder path | Misa's data folder | Optional, once only. Default `misa_core::paths::default_misa_data_dir()` | main.rs:31-32, 48 |
| `--section` | section name | Opens the main window on that section | Once only. Any case. Unknown name: error `no section named "<value>"; <usage>`. Names: see part 2.2. Old names `settings` (opens Recording) and `health` (opens Maintenance) still work | main.rs:33-36; shell.rs:193-200 |
| `--popup` | `selection` or `snippets` | Opens a popup instead of the main window. Needs no data key | Once only. Exact lowercase match only. Unknown: error `no popup named "<value>"; <usage>` | main.rs:37-40; popup.rs:37-43 |
| `--key-from-input` (constant `misa_core::WINDOW_KEY_FROM_INPUT`, misa-core/src/lib.rs:25) | none (flag) | The data key is read from standard input | Once only | main.rs:26-29 |
| `--section` together with `--popup` | | Error: usage string | | main.rs:45-47 |
| any other argument, a repeated argument, or a name with no value | | Error: usage string | Arguments may come in any order | main.rs:30, 41-43 |

### 1.2 How the data key arrives (main.rs:63-88, 97-107)

`unlock_data` returns one of `Unlocked::Key(key)`, `Unlocked::NoKey`, `Unlocked::Reopening`:

1. With `--key-from-input`: reads the key from stdin with `misa_db::read_handed_data_key(input)`. Never asks Misa or the keychain (main.rs:74-76).
2. Otherwise: asks the running Misa to start the window again with the key: `recorder::reopen_with_key(data_dir, section argument or None, this process id)` = `POST /control/window` body `{"section": <lowercase name or null>, "replacing": <pid>}`. If that succeeds this process exits at once (`Unlocked::Reopening`, main.rs:77-78, 104).
3. If Misa does not answer: logs `reading the data key from the keychain: <error>` and reads the login keychain with `misa_secrets::data_key::load(&LoginKeychain::for_this_app()?)`. A key found: use it. None: open the window without a key (`NoKey`). The window never creates a key (main.rs:79-81, 101).
4. `set_key`: `misa_db::set_data_key(key)` (error `a different data key was already in use` if it returns false), then `misa_db::sealed::set_work_dir(data_dir/tmp)` (main.rs:84-88).
5. A popup (`--popup`) skips all of this; it runs before the unlock (main.rs:93-96).

Runtime: a tokio multi-thread runtime with 2 worker threads for background work (main.rs:92).

### 1.3 Windows

| window | when | size | details | file:line |
| --- | --- | --- | --- | --- |
| Main window | default | 1200 x 800, centred; minimum 720 x 480 (`WINDOW_MIN_WIDTH`, `WINDOW_MIN_HEIGHT`, theme.rs:10-11) | Title `Misa Timeline` (`TIMELINE_APP_NAME`, misa-core/src/lib.rs:15). Transparent title bar; traffic lights at (18, 18) (theme.rs:14-15). Root view is `Shell` wrapping `Timeline`. If `--section` given, `shell.show(section)` runs after creation. App is activated once the window opens. If opening fails: logs `could not open the window: <error>` and quits | main.rs:128-157 |
| Popup: selected text | `--popup selection` | 560 x 420, centred, not resizable | Title `Misa Timeline`, normal title bar. Quits when the window closes OR loses focus (popup.rs:161-166) | main.rs:163-187 |
| Popup: snippet picker | `--popup snippets` | same as above | same | main.rs:163-187 |

There is no other window. Tooltips ("Hint", controls.rs:231-238) are small dark labels, not windows.

App-level behaviour of the main window:
- App menu named `Misa Timeline` with one item `Quit Misa Timeline` (action `Quit`, also `cmd-q`) (main.rs:116-121; window.rs:54).
- The app quits when the last window closes (main.rs:122-127).
- Fonts: Geist (body) and Geist Mono are registered from bundled files; if that fails the system font is used and `could not load the window's fonts, using the system font: <error>` is logged (main.rs:113-115; fonts.rs:17-19).
- Icons are served as bundled assets (`Icons`, theme.rs).
- Light and dark looks follow the system appearance (`Theme::of(window)`; `observe_window_appearance` redraws, window.rs:240).
- Typography/metrics constants (theme.rs:8-41): top bar 52 px, sidebar row 32 px, control height 28 px, chip 24 px, list pane 240 px (min 200), main pane min 260, setting label column 200, reading width 640, chat bubble max 520, body text 13 px.

### 1.4 Saved window preferences (window_prefs.rs)

- File `<data_dir>/window.json`, struct `WindowPrefs { sidebar_collapsed: bool }` with `#[serde(default)]` (window_prefs.rs:9-17).
- `WindowPrefs::load`: missing or unreadable file gives defaults (sidebar open); a parse error logs `window.json could not be read, using the defaults: <e>` (window_prefs.rs:20-26).
- `WindowPrefs::save`: writes `<data_dir>/.window.json.<pid>` with mode 0600, syncs, renames over `window.json` (window_prefs.rs:30-38).
- Only the sidebar's collapsed state is saved. Window size, position, open section, list state and playback speed are NOT saved.
- A second marker file `<data_dir>/setup-done` (empty) records that Get started was finished (sections/get_started.rs:14-23).

### 1.5 When the recorder (Misa) is not running

- Startup: the window opens anyway, reading the key from the keychain (1.2 step 3). With no key it opens without one (main.rs:106).
- Shell polls `recorder::state` every 2 s (`STATE_CHECK`, shell.rs:31, 366-374). `Ok(None)` (no `control-token` file, or connection refused) gives `Reading::NotRunning`; any error gives `Reading::Failed` (shell.rs:774-780).
- Footer text `Misa isn't running` with button `Open Misa` (only when the window runs inside `Misa.app`); `Can't reach Misa` with no button on error (shell.rs:86-97, 670).
- `Open Misa` runs `/usr/bin/open <Misa.app>`; failures show `Couldn't open Misa: open ended with <status>` or `Couldn't open Misa: <error>`; outside the app bundle the button is hidden (shell.rs:412-424, 670).
- The Timeline reads the local database itself, so it works while Misa is stopped (lib.rs:1-4). Search and Ask need Misa (see Timeline).
- Each page states its own not-running text; see the page tables.
- Any change sent while Misa is stopped fails with the error text `Misa isn't running` (recorder.rs:373, 381, 572).

### 1.6 cli.rs: running the `misa` program for window actions

| item | value | file:line |
| --- | --- | --- |
| `misa_program()` | Path of `misa` beside this window program. Inside `Misa.app` the window is `Contents/Helpers/<name>.app/Contents/MacOS/misa-timeline` and `misa` is `Contents/MacOS/misa`; in a build folder they sit side by side | cli.rs:28-50 |
| `app_holding(misa)` | `Misa.app` path when `misa` is `<X>.app/Contents/MacOS/misa`; `None` in a build folder | cli.rs:33-37 |
| `run(program, arguments, limit) -> Outcome` | Runs with stdin null, stdout+stderr piped, kill on drop. Arguments are a fixed list, never a shell line | cli.rs:53-91 |
| `Outcome` | `Done { output }` (all lines joined by newline), `Failed { code: Option<i32>, last_lines }`, `TimedOut { last_lines }` | cli.rs:19-25 |
| `TIME_LIMIT` | 10 minutes; the program is killed after it | cli.rs:13 |
| `LAST_LINES` | 40 lines of output kept for a failure or timeout | cli.rs:15 |
| `PIPES_CLOSE` | output still read for 5 s after end or kill | cli.rs:17 |
| not startable | `Failed { code: None, last_lines: "could not start <path>: <error>" }` | cli.rs:63-65 |

---

## 2. Navigation

### 2.1 Layout

- Sidebar on the left (240 px open; collapsed 90 px = 78 + 12, icons only), open section on the right (shell.rs:22-25, 531-578, 751-770).
- Sidebar top bar (52 px): drag to move the window; double-click runs the system title-bar double-click action. Open: the collapse toggle sits at its right end. Collapsed: the toggle moves to its own row below the bar (shell.rs:544-560).
- The sidebar has two modes. Daily mode (open section is one of the 4 daily pages, or Get started is showing): the 4 daily rows, then a `Settings` row above the footer. Settings mode (open section is a settings page): a `Back` row, heading `Preferences`, 4 rows, heading `Tools`, 4 rows; the `Settings` row is hidden (shell.rs:574-576, 610-645).
- Collapsed: rows show only the icon, centred, with a tooltip; the two headings become a short 16 px line, 10 px high (shell.rs:594-602, 618-628).
- The open row has the "open" background and label weight; others are muted (shell.rs:603-605).

### 2.2 Sidebar items

| item (exact label) | group | icon name | shortcut | `--section` argument | hidden when plugin is off | what opening does (reload call) | file:line |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `Timeline` | daily | `clock` | cmd-1 (shown as `[CMD]1`) | `timeline` | never | focus goes to the timeline; no reload | shell.rs:139, 157, 176, 488, 491 |
| `Chat` | daily | `message-square` | cmd-2 (`[CMD]2`) | `chat` | plugin `chat` | `Chat::reload`; focus goes to chat's own focus handle | shell.rs:140, 158, 177, 224, 486, 492 |
| `Calls` | daily | `phone` | cmd-3 (`[CMD]3`) | `calls` | never | `Calls::reload` | shell.rs:141, 159, 178, 481 |
| `Notes` | daily | `notebook-pen` | cmd-4 (`[CMD]4`) | `notes` | plugin `notes` | `Notes::reload` | shell.rs:142, 160, 179, 222, 477-480 |
| `Settings` (row above footer, daily mode only) | | `settings` | cmd-, (`[CMD],`) | none (old argument `settings` opens Recording) | | Opens the settings page opened last (first time: Recording); if that page is hidden, Recording | shell.rs:500-503, 649-664 |
| `Back` (first row, settings mode only) | | `back` | none | | | Returns to the daily page opened last; if hidden, Timeline | shell.rs:506-509, 630-640 |
| heading `Preferences` | | | | | | not pressable | shell.rs:641 |
| `Recording` | Preferences | `circle-dot` | none | `recording` (also `settings`) | never | `Settings::set_page(Recording)` + `Settings::reload` | shell.rs:143, 161, 180, 196, 470-475 |
| `Calls and voice` | Preferences | `mic` | none | `calls-and-voice` | never | `set_page(CallsVoice)` + reload | shell.rs:144, 162, 181 |
| `Notes and memory` | Preferences | `list-checks` | none | `notes-and-memory` | never | `set_page(NotesMemory)` + reload | shell.rs:145, 163, 182 |
| `App` | Preferences | `settings` | none | `app` | never | `set_page(App)` + reload | shell.rs:146, 164, 183 |
| heading `Tools` | | | | | | not pressable | shell.rs:643 |
| `AI models` | Tools | `cpu` | none | `models` | plugin `models` | `Models::reload` | shell.rs:147, 165, 184, 223, 485 |
| `Agents` | Tools | `bot` | none | `agents` | never | `Agents::reload` | shell.rs:148, 166, 185, 484 |
| `Plugins and jobs` | Tools | `puzzle` | none | `plugins` | never | `Plugins::reload` | shell.rs:149, 167, 186, 487 |
| `Maintenance` | Tools | `wrench` | none | `maintenance` (also `health`) | never | `Health::reload` | shell.rs:150, 168, 187, 197, 483 |

Rules:
- Section arguments hold only lowercase letters and hyphens, 1 to 32 characters, because Misa's window route accepts nothing else (shell.rs:172-189, test at 981-987).
- Hidden sections: when `RecorderState.plugins_off` holds the section's plugin id, the row is not drawn, its shortcut does nothing (`show` returns early), and if it is open the window leaves it: a settings page goes to Recording, a daily page goes to Timeline and focus moves to the timeline (shell.rs:392-401, 453-462).
- Opening any section dismisses Get started for this run without marking setup done (shell.rs:464).
- Collapsed tooltips: `<name>  <keys>` for daily rows (for example `Timeline  [CMD]1`), `<name>` for settings rows, `Back`, `Settings  [CMD],` (shell.rs:595-601, 636, 659).

### 2.3 Sidebar toggle

| control | kind | what it does | states | file:line |
| --- | --- | --- | --- | --- |
| `Collapse sidebar` / `Open sidebar` (accessible name; icon `panel-left`) | icon button, 32 px | Toggles collapsed, saves `window.json` via `WindowPrefs::save` (failure logged `could not save window.json: <e>`, state still changes) | Tooltip `<name>  [CMD]\`. Shortcut cmd-\ | shell.rs:511-529 |

### 2.4 Footer (recording state, start/stop)

One row, fixed height 32 px, at the bottom of the sidebar (shell.rs:668-718). Source: `recorder::state` (`GET /control/state`) polled every 2 s; also re-read right after Start/Stop.

| element | kind | content / action | states | file:line |
| --- | --- | --- | --- | --- |
| dot | status indicator (8 px circle) | Filled when Misa runs and `paused` is false; outline otherwise | Hidden when collapsed | shell.rs:669, 684-694 |
| status line | status text, truncated to one line | `footer_text`: a refused action's message until Misa's next changed answer; else `""` (before first answer), `Misa isn't running`, `Can't reach Misa`, or when running: `status` from Misa if present, else `Stopped` when paused, else `Recording` | Hidden when collapsed | shell.rs:81-97, 695-697 |
| `Start` (icon `play`) | button | `recorder::set_recording(data_dir, true)` = `POST /control/recording` `{"on":true}`, then re-reads state | Shown when running and paused. Refusal shows `Couldn't start: <why>` | shell.rs:54, 62, 74, 407-446 |
| `Stop` (icon `square`) | button | `recorder::set_recording(data_dir, false)` = `POST /control/recording` `{"on":false}`, then re-reads state | Shown when running and not paused. Refusal shows `Couldn't stop: <why>` | shell.rs:55, 63, 75, 407-446 |
| `Open Misa` (icon `forward`) | button | `/usr/bin/open <Misa.app>` | Shown when Misa is not running AND the window runs inside Misa.app | shell.rs:56, 64, 73, 412-424, 670 |
| (no button) | | | Before the first answer and when Misa cannot be reached | shell.rs:72 |

Collapsed: only the button's icon shows, with tooltip `<action name>: <status line>` (shell.rs:711-715). The refused message is cleared when a new, different reading arrives or the button is pressed again (shell.rs:391, 408).

Other effects of each changed state reading (shell.rs:376-404): live settings are pushed to the Settings page (`Settings::heard`) and chat (`Chat::set_speak_replies(voice.spoken_replies)`); `ask` state goes to the Timeline (`set_ask_ready`); `chat` state goes to Chat (`set_ready`). So a change made in Misa's menu shows in the window within one 2 s check.

### 2.5 Keyboard shortcuts (all)

Registered by `window::keys()` (window.rs:49-75), which adds text-field keys, shell keys and chat keys. Popups add `popup::keys()`.

| keys | context | action | file:line |
| --- | --- | --- | --- |
| cmd-q | anywhere | Quit the app | window.rs:54; main.rs:116 |
| cmd-1 / cmd-2 / cmd-3 / cmd-4 | Shell | Open Timeline / Chat / Calls / Notes | shell.rs:250-256 |
| cmd-, | Shell | Open Settings (page opened last) | shell.rs:258 |
| cmd-k | Shell | Open Timeline and put the keyboard in its Search field | shell.rs:259, 755-758 |
| cmd-\ | Shell | Collapse or open the sidebar | shell.rs:260 |
| cmd-w | Shell and Timeline | Close the window (app quits when it was the last) | shell.rs:261, 761; window.rs:55 |
| tab / shift-tab | Shell and Timeline | Focus next / previous control | shell.rs:262-263; window.rs:68-69 |
| left / right | Timeline | Previous / next moment | window.rs:56-57 |
| up / down | Timeline | In results: previous / next result. Otherwise previous / next moment | window.rs:58-59, 763-774 |
| space | Timeline, not in a text field, not on a button | Play or pause | window.rs:52, 60 |
| cmd-f | Timeline | Find (see Timeline page) | window.rs:61 |
| cmd-enter | Timeline | Ask the question | window.rs:62 |
| escape | Timeline | Leave: clears the search when results show; filters go back to moments; otherwise closes the side list; focus returns to the timeline | window.rs:63, 776-784 |
| cmd-l | Timeline | Toggle the moments list | window.rs:64, 786-795 |
| cmd-[ / cmd-] | Timeline | Day before / day after | window.rs:65-66 |
| cmd-t | Timeline | Today | window.rs:67 |
| enter / escape / up / down | Popup | Submit / close / previous row / next row | popup.rs:19-27 |
| text-field keys | TextField | see part 6 and the Text field table in part 3.0 | text_field.rs |
| chat keys | Chat | see Chat page | sections/chat.rs |


## 3. Pages

Table columns on every page: control (exact label) | kind | what it does | data source or action | states | source file:line. Paths are under `crates/misa-window/src/`. "recorder::x" means the function in recorder.rs (routes in part 4).

### 3.0 Shared controls, text field, Markdown

Shared sizes (theme.rs): top bar `TOP` 52 px (theme.rs:8); list pane `LIST` 240 px wide, never below `LIST_MIN` 200 px (theme.rs:22, 33; sections.rs:84-89); main part never below `MAIN_MIN` 260 px (theme.rs:25); list row `ROW` 32 px (theme.rs:27); control height `CONTROL` 28 px (theme.rs:29); chip `CHIP` 24 px (theme.rs:31); setting-row label column `LABEL` 200 px (theme.rs:35); reading column `READING` 640 px max (theme.rs:37); chat bubble `BUBBLE` 520 px max (theme.rs:39); body text 13 px, title 18 px semibold, heading 15 px semibold, small 12 px, code = mono 12 px (theme.rs:41-68).

| control | kind | what it does | data source or action | states | source file:line |
| --- | --- | --- | --- | --- | --- |
| `button` / `pressable` | button base | Focusable element with role Button and an aria label; `pressable` adds pointer cursor | n/a | hover and focus styles | controls.rs:9-28 |
| `filled` | button (filled) | Filled with the text colour; hover 0.85 and pressed 0.75 opacity | n/a | n/a | controls.rs:29-35 |
| `action(id, label, glyph, Look, allowed)` | button | Standard labelled button with optional icon; looks `Primary`, `Secondary`, `Danger` | caller adds on_click | `allowed == false`: 0.4 opacity and callers attach no click | controls.rs:52-81 |
| `icon_button` | icon button | Icon-only button with aria label (used as tooltip text) | caller adds on_click | not allowed: 0.4 opacity | controls.rs:84-97 |
| `chip` | chip | Small pill with optional icon and text, height 24 | n/a | n/a | controls.rs:100-128 |
| `notice(.., Tone::Info or Tone::Error)` | status box | Bordered box with icon and text; error tone uses the danger colour border at 0.4 | n/a | n/a | controls.rs:131-153 |
| `failed_line` | status text | One line with a "circle-x" icon in the danger colour | n/a | n/a | controls.rs:156-170 |
| `field_box` | text field frame | Border box that holds a `TextField` | n/a | n/a | controls.rs:173-176 |
| `switch(id, name, on)` | toggle | Role Switch, track 32x18 px, knob 14 px | caller adds on_click | on / off | controls.rs:178-196 |
| `choices` + `choice` | radio group | One-of-many selector; a choice that is not allowed is drawn at 0.5 muted | caller adds on_click | picked / not picked / not allowed | controls.rs:199-230 |
| `page(title, action, body)` | page frame | Title bar (52 px) with the page title and an optional action button at the right, then the body | n/a | n/a | sections.rs:21-49 |
| `says(line)` | status text | A muted line used for loading, empty and error states | n/a | n/a | sections.rs:51-55 |
| `group(id, title)` | group | Titled group of setting rows | n/a | n/a | sections.rs:57-61 |
| `setting_row(label, hint, control)` | row | Label (200 px column) with an optional muted hint under it, control at the right | n/a | n/a | sections.rs:63-82 |
| `list_pane` / `list_row` / `list_heading` | list | Left list pane (240 px, min 200 px, scrolls), a 32 px row with picked state, and a small heading | n/a | picked / not picked | sections.rs:84-109 |
| `date_in_words` (sections) | text | "Today", "Yesterday", else `%a %-d %b %Y` | n/a | n/a | sections.rs:116-123 |
| Text field (one line) | text field | `TextField::new(placeholder)`: placeholder in muted colour when empty; 20 px high; role SearchInput; aria label = placeholder, aria value = text; tab stop; I-beam cursor; emits `Changed` on every edit and on `set_text` when the text differs | n/a | focused shows a 2 px cursor; selection drawn at 0.2 opacity | text_field.rs:28, 125-139, 151-161, 830-866 |
| Text field (several lines) | text field | `TextField::multiline(placeholder)`: wraps to its width, grows to `MOST_ROWS` = 8 rows, then scrolls to keep the cursor row in view; role MultilineTextInput | n/a | same | text_field.rs:31, 142-144, 719-727, 745-753 |
| Text field keys | keyboard | backspace, delete (system bell when nothing to delete), left, right (collapse a selection to its start/end), shift-left, shift-right, cmd-a, cmd-v, cmd-c, cmd-x, home / end (start / end of the cursor's line of text), ctrl-cmd-space (character palette). up / down: move by row in a several-line field (above first row = start, below last row = end); in a one-line field the key is passed to the parent. shift-enter: new line in a several-line field; passed to the parent in a one-line field | n/a | n/a | text_field.rs:33-53, 168-269, 302-332 |
| Text field mouse | mouse | Click places the cursor; shift-click extends the selection; drag selects; a click before new text is drawn lands at the end of the new text | n/a | n/a | text_field.rs:271-300, 349-368 |
| Text field input rules | validation | One-line field drops `\n` and `\r` from every inserted text (keys, input method) and paste replaces `\n` with a space first; several-line field keeps them. Cursor moves by grapheme. Input-method marked text is underlined (1 px). `clear()` empties the field | n/a | n/a | text_field.rs:163-166, 311-316, 481-495, 558-627 |
| Markdown text | display | `markdown(id, text, theme)`: paragraphs, headings (h1 = title size, h2 = heading size, h3-h6 = label; role Heading with level), bullet and numbered lists (nested), code blocks (mono, hover background), inline code, bold, italic, strikethrough, quotes (left border, muted), rules, tables (column alignment from the `---:` row; header muted label), task markers as box glyphs, footnote reference as `[name]`, images as text `[image: url]`, raw HTML shown as text. Line height 1.6. Unclosed fences or lists still render | pulldown_cmark with tables, strikethrough, tasklists | n/a | markdown.rs:67-74, 97-117, 162, 329-419 |
| Markdown link | link | Click opens the URL with the system (`cx.open_url`) only when it starts with `https://`, `http://` or `mailto:` (case ignored); any other link stays plain styled text | n/a | n/a | markdown.rs:423-426, 457-471 |
| `spoken(text)` | function | Text without Markdown marks, one block per line, code blocks left out; used for reading chat answers aloud | n/a | n/a | markdown.rs:306-308 |

### 3.1 Timeline

Layout: top bar, then screen area + optional side panel (308 px, min 200 px), caption line, player bar. Key context "Timeline". All keys are in part 2.5.

| control (exact label) | kind | what it does | data source or action | states | source file:line |
| --- | --- | --- | --- | --- | --- |
| Top bar (empty space) | drag area | Drag moves the window; double-click does the system titlebar double-click action | GPUI window move | n/a | window/draw.rs:74-88 |
| "Day before" (icon `back`, hint "[CMD][") | icon button | Opens the day before | `Timeline::move_day(false)` -> `load` -> `DayReader::moments` (direct database read) | n/a | window/draw.rs:90; window.rs:385-393 |
| Date heading: "Today" / "Yesterday" / `%A, %-d %B %Y` | status text | Names the open day | `date_in_words` | n/a | window/draw.rs:31-37 |
| "Day after" (icon `forward`, hint "[CMD]]") | icon button | Opens the day after | `Timeline::move_day(true)` | shown only when the open day is before today; never goes past today | window/draw.rs:76, 104-110; window.rs:385-393 |
| cmd-t (no visible control) | keyboard | Opens today | `Timeline::load(today)` | n/a | window.rs:67 |
| "Search" (placeholder) with search icon and hint "[CMD]F" | text field (one line), 232 px wide | Typing searches the recordings after a 300 ms pause (`TYPING_ENDS`); emptying it closes the results. cmd-f focuses it | `Timeline::ask` -> `search::search` = GET `/search?q=..&content_type=all&limit=50`, bearer = `token` file, header `x-misa-agent: misa-window`, 40 s limit | hint "[CMD]F" only while empty; border takes the focus colour while typing | window/draw.rs:112-135; window.rs:44, 236, 629-666; search.rs:69-86 |
| "Ask" + "[CMD][RETURN]" (aria "Ask, [CMD][RETURN]. {offer line}") | button | Sends the typed question to the notes runner with up to 20 moments; the answer shows above the result list and its sources replace the results. Also cmd-enter | `Timeline::ask_question` -> `recorder::settings` (reads `notes_runner`) -> `search::ask` = POST `/control/ask` body `{"question","runner"}`, control token, 180 s limit | shown only when the field is not empty; muted when asking is not possible but still clickable (then it shows why); cloud runner: first press shows the confirm text, second press sends (consent once per window per service) | window/draw.rs:136-155; window.rs:121-139, 670-723; search.rs:97-104 |
| Ask offer line: "Start Misa to ask." / {blocked reason from Misa} / "Ask sends raw, unredacted text to {service}." / "Ask sends text to Ollama on this Mac." | status text | Says where an Ask would send text, under the search status in the side panel | `ask_offer(recorder state .ask)`; `cloud_service`: claude -> "Anthropic", codex -> "OpenAI", opencode -> "the service OpenCode is set to use", other -> none | shown while nothing has been asked | window.rs:45, 121-133; search.rs:97-104 |
| "Moments" (icon `list`, hint "[CMD]L") | icon button | Opens or closes the side list of moments | `Timeline::toggle_list` | n/a | window/draw.rs:157-162; window.rs:786-795 |
| (blank screen area) | display | Day still loading | n/a | loading | window/draw.rs:166-172 |
| "Nothing recorded yet. Start Misa from the menu bar." | status text | No recordings database exists | `DayReader::open` returned None | empty | window/draw.rs:174 |
| "This day could not be read." + "Try again" | status text + button | Reload the day | `Timeline::load` | error | window/draw.rs:179-184 |
| "Nothing recorded on this day." + "Go to {date}" | status text + button | Jump to the last earlier day that has recordings | `DayReader::last_before(from)` | button only when an earlier day exists | window/draw.rs:190-196; window.rs:358-370 |
| Screen picture (aria "The screen at this moment") | picture | The screen at the open moment, fitted inside the area, rounded corners. A call moment shows the latest screen picture taken within 5 minutes before it (`PICTURE_HOLDS`) | `picture::read_pictures(reader, ids)`: sealed file via `misa_db::sealed::read_data_file`, or a video frame via ffmpeg; cache in window/pictures.rs (7 ahead, at most 24 pictures or 200 MiB) | previous picture stays until the next is read | window/draw.rs:198-210; window/pictures.rs:9-11; day.rs (PICTURE_HOLDS) |
| "No picture was kept for this moment." | status text | Picture place is NotKept | `DayReader::picture(id)` | n/a | window/draw.rs:212 |
| "This picture was deleted because of its age." | status text | Picture place is DeletedByAge | same | n/a | window/draw.rs:214 |
| "This picture could not be read." | status text | Read or decode failed | same | error | window/draw.rs:216 |
| Call transcript (aria "What was said"), side labels "Microphone" / "Computer" | list | Lines of the open call; microphone lines right-aligned in a bubble, computer lines left; bubble max 520 px; scrolls | `DayReader::call_lines(&clips)` | "This call could not be read."; "No words were heard."; max height 152 px when a picture also shows, else fills the area | window/draw.rs:234-282 |
| Caption: time `%H:%M:%S`, place, window title | status text | One 40 px line: time of the moment (plus position inside a call), app name or "Call", window title truncated | open moment | n/a | window/draw.rs:289-316 |
| "Play" / "Pause" (hint "Space") | button (round, filled) | Plays the day forward: a picture stays 500 ms at 1x (`PICTURE_STAYS`), a silent call stays 2 s, call sound plays through the speakers; ticks every 50 ms (`BEAT`). At the last moment with no call, Play restarts from the first moment | `Timeline::play_or_pause`, `beat`; sound: `DayReader::sound_files` + `sound::Speakers` | player bar hidden when the day is empty; refresh of today is skipped while playing | window/draw.rs:318-336, 709; window.rs:36-41, 489-567 |
| Strip (aria "Time of day") | slider | Marks every moment across the day: screen marks 1x8 px, call marks 3x16 px, the open mark 2 px full height (32 px strip); moments on the same pixel merge. Click or drag scrubs to the nearest moment and stops playing; accessibility increment / decrement step one moment | `Timeline::open(position)`, `Day::nearest` | n/a | window/draw.rs:364-432 |
| "Sound off during a call" | status text | Shown while a call is being recorded or another app uses the microphone; sound is stopped | every 2 s (`CALL_CHECK`): `DayReader::call_in_progress()` and `sound::microphone_in_use()` | failure of the check is logged, see window.rs:608 | window/draw.rs:338-350; window.rs:43, 569-625 |
| "{n}x" speed (aria "Speed {n}"; the code writes the multiplication sign U+00D7) | button | Cycles speed 1, 2, 4 | `Timeline::next_speed` (`SPEEDS`) | sound never plays faster than 2.0 (sound.rs `FASTEST`) | window/draw.rs:352-361; window.rs:47, 479-487 |
| Filter button (aria "Show: {name}"): filter name + count with thousands commas; shows "Show" while choosing | button | Opens the list of filters | `Timeline::set_filter` | n/a | window/draw.rs:523-540 |
| Filter rows (aria "{name}, {moments} moments"): "Everything", "Calls", then each app | list | Shows only that app's moments or only calls; the nearest moment stays open | `Day::filters` (apps by count descending, then name) | "Calls" only when the day has calls | window/draw.rs:540-560; day.rs:102-118 |
| Moments list rows: `%H:%M`, app or "Call", title | list (virtual) | Click opens that moment and stops playing; up / down keys step | `Timeline::open` | time column 40 px, app max 120 px | window/draw.rs:434-460, 562-590 |
| Result rows (56 px): time (`%H:%M` today, else `%-d %b %H:%M`), place, passage | list | Click (or up / down) opens that moment, loading its day when needed and going back to "Everything" when the filter hides it | `Timeline::open_result` | "Searching"; "Start Misa to search."; "Search did not work. Try again."; "Nothing found."; an optional note line from Misa (left-out message + meaning note); heading "Sources" after an answer | window/draw.rs:462-482; window.rs:749-761; search.rs:11-14, 169-185 |
| Reply block: "Asking" / confirm text / question + answer / failure | status text | Confirm text: "Ask sends your question and the raw, unredacted text of up to 20 moments to {service}. Press Ask again to send, or Cancel." Failure text: Misa's refusal words, or "Ask did not work. Try again." | `search::ask` | waiting, confirm, answered, failed | window/draw.rs:485-521; window.rs:46 |
| "Cancel" | button | Drops the pending Ask confirm | `Timeline::cancel_ask` | only in the confirm state | window/draw.rs:512-517; window.rs:737-742 |
| (window becomes active) | behaviour | Re-reads today so new moments appear; keeps the open moment unless it was the last one | `Timeline::refresh` | skipped while playing | window.rs:241-246, 335-349 |

Search result details: only items of type "OCR" (place = app name) and "Audio" (place = "Call") are kept, other kinds are skipped; the passage starts up to 24 characters before the first matching word, is at most 160 characters, on one line (search.rs:11-14, 169-185).

### 3.2 Popups (selected text, snippets)

Both: a small window with one text field; escape closes; losing focus quits; body max width 640 px, scrolls (popup.rs).

| control (exact label) | kind | what it does | data source or action | states | source file:line |
| --- | --- | --- | --- | --- | --- |
| "Ask about the selected text, or leave empty to summarise" | text field (one line) | Optional question about the selected text; enter = Ask | n/a | n/a | popup.rs:148-152 |
| Preview of the selected text | status text | First 280 characters, with an ellipsis when cut | `recorder::take_selection` (GET `/control/selection`, handed out once) + `recorder::state` | "Reading the selected text"; "Misa isn't running. Start Misa, then press the shortcut again."; "No text was selected. Select text in any app, then press Ctrl Option S." | popup.rs:53, 348-356 |
| "Ask" (icon `message-square`) | button (primary) | Asks the runner: question = typed text or "Summarise this text in a few lines.", then a blank line, "The text I selected{ (only its first 4000 characters)}:" and the text between triple quotes (`ASKED_TEXT` = 4000) | `search::ask` = POST `/control/ask` | disabled while working; "Asking"; error "Asking stopped: {e}" or Misa's words; answer drawn as Markdown | popup.rs:48, 72-75, 289, 360-370 |
| Confirm: "This sends the selected text, raw and unredacted, to {service}. Send?" + "Send" / "Cancel" | confirm | Needed every time the popup opens when the runner is a cloud service | `cloud_service(runner)` | n/a | popup.rs:376-390 |
| "Search Misa" (icon `search`) | button | Searches the recordings for the first 200 characters of the text on one line (`SEARCHED_TEXT`); shows at most 5 results (`SEARCH_RESULTS`) as place + passage rows | `search::search` = GET `/search` | disabled while working; "Searching your recordings"; "Misa found nothing like this text in your recordings."; "Search failed: {e}"; "Search stopped: {e}" | popup.rs:51-52, 241-252, 367, 401 |
| "Filter snippets" | text field (one line) | Filters snippets by name or text, case ignored; typing resets the picked row to the first | n/a | n/a | popup.rs:150 |
| Snippet rows: name + first 120 characters (new lines shown as spaces) | list | up / down move the picked row (stop at the ends); enter or click pastes the snippet into the app in front, then the popup quits | `recorder::snippets` (GET `/control/snippets`); `recorder::paste_snippet` (POST `/control/snippets/paste` `{name}`) | "Reading snippets"; the STOPPED line; "Could not read the snippets: {e}"; "Reading the snippets stopped: {e}"; "No snippets yet. Add them in Misa's Settings, under Snippets."; "No snippet matches."; "Could not paste: {e}"; a second submit while pasting is ignored | popup.rs:218-219, 320, 444-467 |

### 3.3 Chat

Layout: page title "Chat"; left list pane of chats; right conversation (reading column 640 px) with the composer under it. Opening the section calls `Chat::reload` (list + open chat) and focuses the composer (chat.rs:118-123, 457-459).

| control (exact label) | kind | what it does | data source or action | states | source file:line |
| --- | --- | --- | --- | --- | --- |
| "New chat" (icon `plus`) | button (primary, page header) | Clears the right side and the composer; the chat itself is made when its first message is sent | `Chat::new_chat` (no request) | n/a | sections/chat.rs:242-249, 754-755 |
| Chat rows: icon `message-square` + title, "Answering" tag | list | Click opens the chat | `recorder::chats` (GET `/control/chats`); click: `recorder::chat` (GET `/control/chats/{id}`) | "Reading chats"; "Misa isn't running. Open Misa to chat."; {error text}; "No chats yet."; "Answering" when `answering` is true; list order is Misa's | sections/chat.rs:157-167, 230-239, 525-545 |
| "Delete chat {title}" (icon `trash`) | icon button per row | Deletes the chat at once; closes it when it is the open one, then re-reads the list | `recorder::delete_chat` (DELETE `/control/chats/{id}`) | no confirm dialog; failure shows under the composer | sections/chat.rs:438-454, 546-548 |
| "1 chat file couldn't be read." / "{n} chat files couldn't be read." | status box (error tone) | Counts chat files Misa could not read | `ChatList.unreadable` | only when > 0 | sections/chat.rs:551-557 |
| Empty conversation: icon, "Ask Misa about your day", "Misa looks through what you saw and heard, then answers." | status text | Shown when no chat is open or the open chat has no message and nothing pending | n/a | empty | sections/chat.rs:562-588 |
| "What did I work on today?" / "Summarise my last call" / "Where did I last see the pricing page?" | buttons (secondary) | Puts the example text into the composer (does not send) | `TextField::set_text` | only in the empty state | sections/chat.rs:29-30, 563-570 |
| User message bubble | display | Right-aligned bubble, max 520 px, plain text | `Chat.messages` role "user" | "Not answered: {error}" line under it when the message has an error | sections/chat.rs:487-505 |
| Answer (icon `bot`) | display | Left-aligned Markdown, max 640 px | `Chat.messages` role "assistant" | n/a | sections/chat.rs:506-522 |
| Tool chips: "Searched: {summary}" (icon `search`), "Looked at: {summary}" (`clock`), "Read note: {summary}" (`notebook-pen`), "Used: {summary}" (`wrench`) | chips | Show what the model looked up, above an answer and while answering | `ChatMessage.tools`, `ChatPending.tools`; tool names "search", "timeline", "get_note", other | n/a | sections/chat.rs:467-479 |
| "Ask again" (icon `refresh-cw`) | button (secondary) | Asks again for the last unanswered question | `recorder::retry_chat` (POST `/control/chats/{id}/retry` `{runner}`) then `recorder::chat` | only when nothing is pending and the last message is from the user and has an error (`can_retry`); needs the same cloud consent | sections/chat.rs:343-374, 483-485, 597-603 |
| "{runner label} is answering" (aria "Misa is answering") | status text | Shown while the chat has a pending answer; the chat is read again every 1 s (`POLL`) until answered, then the list is re-read | `recorder::chat` poll | n/a | sections/chat.rs:27, 211-228, 605-622 |
| "Ask about your day" | text field (several lines) | The composer. enter sends; shift-enter adds a line; grows to 8 rows | key context "ChatComposer": `enter` -> `SendMessage` | n/a | sections/chat.rs:22-24, 105, 679-684 |
| Runner pill: {runner label} | status text | Names the runner that will answer | `AskState.runner` from `recorder::state().chat`, via `models::runner_label` | hidden when Misa is not running | sections/chat.rs:662, 685-687 |
| "Talk" / "Stop listening" (icon `mic`) | toggle button | First click starts listening; second stops and adds the heard words after the typed text (joined with one space) | `recorder::start_voice` (POST `/control/voice/start`); `recorder::stop_voice` (POST `/control/voice/stop`, reply `{text}`) | 0.4 opacity and no click while starting or stopping; border in text colour while on; silence leaves the composer alone; refusal words show under the composer | sections/chat.rs:402-436, 637-659 |
| "Send" (icon `send-horizontal`) | button (filled, 28 px) | Sends the trimmed composer text. New chat: first `recorder::new_chat`, then the message | `recorder::new_chat` (POST `/control/chats`), `recorder::send_message` (POST `/control/chats/{id}/messages` `{text, runner}`), `recorder::chat` | 0.4 opacity, no click when the text is empty or a send is on its way; composer cleared on success only if its text is still the sent text; a refused message keeps the text and shows Misa's words; a refused first message deletes the empty new chat (`recorder::delete_chat`) | sections/chat.rs:253-307, 671-677 |
| "Stop answering" (icon `square`) | button (filled) | Replaces Send while the open chat is answering; stops the answer then re-reads the chat | `recorder::stop_chat` (POST `/control/chats/{id}/stop`) | n/a | sections/chat.rs:387-398, 663-669 |
| Confirm (role Alert): "This sends raw, unredacted text to {service}, and its model can look up any recorded moment through Misa's tools. Send?" + "Cancel" + "Send" (aria "Send to {service}") | confirm | Asked once per window per cloud service before the first send or retry; "Send" continues the send or retry | `Chat::agree_and_send` | n/a | sections/chat.rs:91-95, 311-330, 376-385, 710-734 |
| Refusal line | status text (failed line) | Misa's words for the last refused action, until the next action | `Chat.refused` | "Start Misa to chat." when Misa is stopped; the blocked reason when the runner is blocked | sections/chat.rs:28, 313-322, 735-737 |
| Line under the composer: "Start Misa to chat." / {blocked reason} / "Chat sends raw, unredacted text to {service}, and {service}'s model can look up any recorded moment through Misa's tools." / "Chat sends text to Ollama on this Mac." | status text | Says where the text goes | `AskState` (`recorder::state().chat`) | hidden while the confirm shows | sections/chat.rs:81-88, 738-745 |
| Spoken replies | behaviour | When the setting `voice.spoken_replies` is on, an answer seen arriving is read aloud (Markdown marks and code blocks removed); opening an old chat reads nothing; a new send stops the reading; turning the setting off stops it | `speech::MacVoice` (`Speaker::say`, `stop`), `markdown::spoken` | n/a | sections/chat.rs:131-136, 186-192, 259 |

### 3.4 Calls

Layout: page title "Calls"; left list of calls grouped by day; right the open call. The list is read when the section is built and re-read when the section is opened (`Calls::reload`); the newest call opens first; a reload keeps the open call open (calls.rs:103-151).

| control (exact label) | kind | what it does | data source or action | states | source file:line |
| --- | --- | --- | --- | --- | --- |
| Day headings: "Today" / "Yesterday" / `%a %-d %b %Y` | list heading (role Heading, level 2) | Groups calls by local start date, newest first | `sections::date_in_words` | n/a | sections/calls.rs:216-229 |
| Call rows: start time `%H:%M`, app name (capitalised), title, length | list | Click opens the call and reads what was said | list: `DayReader::open(&data_dir)` then `reader.calls(older_than, 50)` (direct database read, `PAGE` = 50); click: `reader.call_lines(&clips)` | loading = blank body; "No calls yet. Calls show here after Misa records one." (no recordings, or none); "Couldn't read the calls: {error}"; long names truncate inside the row | sections/calls.rs:17, 114-171, 230-242, 418-423 |
| Length text: "<1 min" / "{m} min" / "{h} h {m} min" | status text | Call length; a call with no end is measured up to now | `length(call)` | n/a | sections/calls.rs:405-412 |
| "Show older calls" | list row (button) | Reads the next 50 calls older than the last one shown and adds them | `reader.calls(Some(last), 50)` | shown only when the last read returned exactly 50 calls | sections/calls.rs:107-112, 130, 244-253 |
| Call title (heading) | status text | The call's title, or the capitalised app name when it has none | `RecordedCall.title`, `.app` | n/a | sections/calls.rs:313-320 |
| Call line: "{App} [middle dot] {start} [en dash] {end or "now"} [middle dot] {length}" | status text | Summary line under the title (the code uses U+00B7 and U+2013) | `RecordedCall` | end shows "now" for a call still running | sections/calls.rs:259-262, 321-326 |
| "Export" (aria "Export to video") | button (primary, page header) | Exports the open call to a video and opens it | `cli::run(misa, ["export", "--meeting-id", {id}, "--data-dir", {data_dir}, "--open"], cli::TIME_LIMIT)` (runs the `misa` program, 10 minute limit) | hidden when no call is open; one export at a time: while this call exports the label is "Exporting[ELLIPSIS]" (aria "Exporting this call") and disabled; while another call exports the label stays "Export" (aria "Another call is exporting") and disabled; a second press while running does nothing | sections/calls.rs:174-212 |
| Export status (role Status) | status text | "Exporting to a video. This can take a few minutes." / "Exported. The video opens in your player and stays in the exports folder." / "Failed. {why} Press Export to try again." where why is "misa export ended with exit code {code}." or "misa export could not run." or "misa export ran for 10 minutes and was stopped."; then the last output lines of the program in a code box | `cli::Outcome` | shown only for the call that was exported | sections/calls.rs:344-372 |
| Transcript (aria "What was said"): "You" / "Them" + time `%H:%M` + words | list (document) | Turns of the call. Lines one side said in a row are joined with a space into one turn; blank lines are skipped; the turn's time is its first line's time. Microphone = "You", computer = "Them" | `reader.call_lines(&clips)`, `turns()` | loading = empty; "Couldn't read what was said: {error}"; "Nothing was transcribed in this call."; reading column max 640 px, line height 1.6 | sections/calls.rs:263-296, 329-340, 378-394 |

### 3.5 Notes

Layout: page title "Notes"; left list of notes; right the open note. Notes are files `<data_dir>/notes/<job>/<YYYY-MM-DD>.md`, read directly from disk (not through the recorder). The folder is re-read each time the section opens (pinned by a shell test) and the open note stays open.

| control (exact label) | kind | what it does | data source or action | states | source file:line |
| --- | --- | --- | --- | --- | --- |
| Note rows: day ("Today" / "Yesterday" / `%a %-d %b %Y`) + job name (capitalised, right aligned, muted) | list | Click opens that note | `notes::list(folder)` (reads the folder: only sub-folders, only `.md` files whose name is a `%Y-%m-%d` date; sorted newest day first, then job name) | "Notes appear after 18:00 when a notes runner is chosen." (no folder or no notes); "Couldn't read the notes folder: {error}"; the newest note is open at start | sections/notes.rs:13, 24-46, 77-85, 96-111, 140-142 |
| Note text | Markdown display (role Document) | Shows the open note drawn as Markdown, max 640 px wide, scrolls | `misa_db::sealed::read_data_text(&note.path)` (reads plain or sealed file) | "Couldn't read this note: {error}" | sections/notes.rs:91-94, 113-129 |
| "Open folder" | button (primary, page header) | Opens the notes folder in Finder | `cx.open_with_system(&folder)` | shown only when notes are not sealed (`misa_db::has_data_key()` is false) and the folder exists | sections/notes.rs:65, 72-74, 136-139 |

### 3.6 Get started

Shown over the open section at startup while the file `<data_dir>/setup-done` is missing; it leaves when "Done" is pressed (then never again) or when any section is opened (then it is offered again at the next launch).

| control (exact label) | kind | what it does | data source or action | states | source file:line |
| --- | --- | --- | --- | --- | --- |
| "Get started" | page title | n/a | n/a | n/a | sections/get_started.rs:125-168 |
| "Done" | button (primary, page header) | Writes the marker file `<data_dir>/setup-done` and leaves the page | file write; emits `Leave::Done` | failure: "Couldn't save that setup is done: {error}" | sections/get_started.rs:98-119 |
| Speech line | status text | One of: "Reading Misa's models"; "Start Misa to see the speech model suggested for this Mac."; "Misa's models could not be read: {error}"; "Misa uses {engine} to turn speech into text."; "{engine} is in use, the model suggested for this Mac." | `recorder::models` (GET `/control/models`): `speech_engine`, `suggested_speech` | loading, not running, error | sections/get_started.rs:125-168 |
| "Use {engine} for speech", hint "Suggested for this Mac's memory. It takes effect when Misa starts again." + "Use" | setting row + button | Switches the speech engine to the suggested one, then reloads | `recorder::change(data_dir, "models/speech", {"engine": engine})` (POST `/control/models/speech`) | shown only when the suggested engine is not the one in use | sections/get_started.rs:125-168 |
| "Notes and chat", hint "Choose which agent and model write notes and answer in chat." + "Open Models" (icon `cpu`) | setting row + button | Opens the AI models page (with the settings sidebar) | emits `Leave::OpenModels` | n/a | sections/get_started.rs:125-168 |

### 3.7 Settings: common behaviour (sections/settings.rs)

- Four sub-pages share one view; the page title is the sub-page title: "Recording", "Calls and voice", "Notes and memory", "App" (settings.rs:32-60). Groups per page, in order: Recording = "Capture", "Keep", "Privacy", "Apps"; Calls and voice = "Calls", "Voice", "Notifications"; Notes and memory = "Notes", "Memory and goals", "Selected text and snippets"; App = "Menu bar", "Misa" (settings.rs:52-59).
- Read: `Settings::reload` (each time the section opens and after each accepted change) calls `recorder::settings` (GET `/control/state`, field `settings`). When Misa is not running it reads `config.toml` with `misa_config::load_user_config(&data_dir)` and shows the values read-only (settings.rs:175-198, 420-463). The shell also pushes the settings from its state check through `Settings::heard` (settings.rs:298-303).
- States: "Reading settings" (settings.rs:1185); the error text alone when the read fails (settings.rs:1186); read-only notice (info tone) "Misa isn't running. These are the settings in config.toml; open Misa to change them." (settings.rs:1225). In read-only state every control is drawn but has no click; the Add fields are hidden; snippets and goals show a line instead.
- Write: every control sends `recorder::set_setting(data_dir, kind, value)` = POST `/control/settings` body `{kind, value}` unless the row says otherwise; after success the settings are read again (settings.rs:325-339). No optimistic update.
- Refusal: Misa's error words for a refused change show as a failed line under the row whose `kinds` include that kind, until the next successful read (settings.rs:70, 186-188, 331-337, 1202-1210).
- No confirm dialogs anywhere in Settings (including "Quit Misa" and every Remove).

### 3.8 Settings: Recording

| control (exact label) | kind | what it does | data source or action | states | source file:line |
| --- | --- | --- | --- | --- | --- |
| Group "Capture": "Capture mode", hint "When something changes, or on a fixed beat."; choices "When something changes" / "Continuously" | radio group | Sets the capture mode | kind `capture_mode`, value "changes" or "continuous"; shows `capture_mode` | refusal kinds: capture_mode | sections/settings.rs:682-691 |
| "Continuous beat", hint "Seconds between captures in continuous mode, 1 to 60."; "One second less" (icon `minus`), "{n} s", "One second more" (icon `plus`); aria "Continuous beat in seconds" | stepper (role SpinButton, min 1, max 60) | Changes the seconds between captures by one | kind `continuous_interval_seconds`, value = new number | a step is not allowed (0.4 opacity) when the result would be outside 1..=60 | sections/settings.rs:646-650, 692-701, 937-957 |
| Group "Keep": "Keep media for", hint "Screenshots and call audio."; choices "7 days", "14 days", "30 days", "90 days", "365 days", "Forever" | radio group | How long screenshots and call audio are kept | kind `keep_media_days`, value = days number or "forever" | a current value outside the six choices is added as an extra choice (sorted by days); a choice is not allowed when text would be kept for less time than media (`misa_config::text_covers_media`) | sections/settings.rs:20-27, 590-609, 704 |
| "Keep text for", hint "Screen text, transcripts and notes. At least as long as media."; same six choices | radio group | How long text is kept | kind `keep_text_days`, value = days number or "forever" | same rule: choices shorter than the media time are not allowed | sections/settings.rs:590-609, 704 |
| Group "Privacy": "Search by meaning", hint "Finds moments by what they are about, not only by their words." | toggle | Turns search by meaning on or off | kind `search_by_meaning`, value = new bool | n/a | sections/settings.rs:839-844 |
| "Apps never recorded", hint "Password managers are always left out."; one row per app with "Remove {app}" (icon `trash`) or the tag "Built in" | list | Removes an app from the never-recorded list | kind `excluded_apps_removed`, value = app name; list from `excluded_apps`; built-in ones from `built_in_excluded_apps` | built-in apps have no remove button | sections/settings.rs:667-676, 845-850, 966-984 |
| "Add an app by name" (placeholder) + "Add" (icon `plus`, aria "Add app") | text field (one line) + button | Adds an app to the never-recorded list; the field is cleared | kind `excluded_apps_added`, value = trimmed typed name | empty text does nothing; hidden when read-only; Misa validates the name | sections/settings.rs:155, 341-367, 991-1004 |
| Group "Apps": "Rules per app", hint "Turn off recording, pictures or call audio for one app, and tell Misa how to read its records."; one card per app with the app name | list of cards | Shows each app rule | `settings.apps` (map app -> `{record, pictures, call_audio, instructions}`) | n/a | sections/settings.rs:524-546, 855-860, 1008-1058 |
| "Record" / "Pictures" / "Call audio" (aria "{label} for {app}") | toggles (three per app) | Flips one part of that app's rule | kind `app_rule`, value `{"app","record","pictures","call_audio","instructions"}` (whole rule with one value flipped) | n/a | sections/settings.rs:520-522, 538-541, 1012-1016 |
| "Remove {app}" (icon `trash`) | icon button | Removes the app's rule | kind `app_rule_removed`, value = app name | n/a | sections/settings.rs:542, 1017, 1036 |
| "Instructions for this app's records" (placeholder) + "Save" (aria "Save instructions for {app}") | text field (one line) + button | Saves the trimmed instructions with the rule's switches as they are | kind `app_rule`, whole rule | read-only: shows the saved instructions as text, or "No instructions"; the field is filled with the saved text the first time it is made and is not overwritten by later reads | sections/settings.rs:391-411, 1018-1035 |
| "Add an app by name" (placeholder) + "Add" (icon `plus`, aria "Add app rule") | text field (one line) + button | Adds a rule for the app with record, pictures and call audio all on and empty instructions; clears the field | kind `app_rule` | empty text does nothing; hidden when read-only | sections/settings.rs:156, 360-363, 1065-1077 |

### 3.9 Settings: Calls and voice

| control (exact label) | kind | what it does | data source or action | states | source file:line |
| --- | --- | --- | --- | --- | --- |
| Group "Calls": "Write calls in"; choices "English", {current language, capitalised, when it is neither English nor spoken}, "The language spoken" | radio group | Language transcripts are written in | kind `transcript_language`, value = language name or "spoken" | n/a | sections/settings.rs:652-657, 708-713 |
| "Languages spoken", hint "Used when calls are written in the language spoken. None: Misa finds one language per call."; one row per language (capitalised) with "Remove {name}" (icon `trash`) | list | Removes a language | kind `spoken_languages`, value = the whole list without that name | n/a | sections/settings.rs:659-666, 714-719 |
| "Add a language, such as Hindi" (placeholder) + "Add" (icon `plus`, aria "Add language") | text field (one line) + button | Adds a language; clears the field | kind `spoken_languages`, value = the whole list plus the trimmed typed name | empty text does nothing; Misa checks the name with the config parser and refuses unknown ones | sections/settings.rs:154, 354-358, 991-1004 |
| Group "Voice": "Dictation shortcut", hint "Hold to talk, release to type the words into the app in front. Needs Accessibility."; choices "Ctrl Option Space", "Ctrl Option D", "Ctrl Shift Space", "Off" | radio group | Sets the dictation shortcut | kind `voice`, value = whole voice table `{shortcut, spoken_replies}` with the shortcut changed; choices from `misa_config::VoiceShortcut::ALL` | n/a | sections/settings.rs:467-489, 776-781 |
| "Speak chat replies", hint "Reads each finished Chat answer aloud." | toggle | Turns spoken chat answers on or off | kind `voice`, whole table with `spoken_replies` flipped | refusal for kind voice shows under "Dictation shortcut" only | sections/settings.rs:782-793 |
| Group "Notifications": "Show notifications" (switch aria "Notifications"), hint "Tells you when a call summary is ready. Held during calls and quiet hours." | toggle | Turns notifications on or off | kind `notifications`, value = whole table `{enabled, quiet_start, quiet_end}` with `enabled` flipped | n/a | sections/settings.rs:757-768 |
| "Quiet from"; choices "20:00", "21:00", "22:00", "23:00", {current time when it is not one of these}, "Off" | radio group | Start of quiet hours. "Off" sets the start equal to the end, which means no quiet hours | kind `notifications`, whole table with `quiet_start` changed | when quiet hours are off, "Off" is picked and not pressable and no time is picked | sections/settings.rs:494-517, 769 |
| "Quiet until"; choices "06:00", "07:00", "08:00", "09:00", {current time when it is not one of these} | radio group | End of quiet hours | kind `notifications`, whole table with `quiet_end` changed | no time is picked while quiet hours are off | sections/settings.rs:494-517, 770 |

### 3.10 Settings: Notes and memory

| control (exact label) | kind | what it does | data source or action | states | source file:line |
| --- | --- | --- | --- | --- | --- |
| Group "Notes": "Notes written by", hint "The program that writes the daily note. Off: no notes."; choices "Off", "Ollama", "Claude", "Codex", "OpenCode" | radio group | Sets the notes runner | kind `notes_runner`, value = `NotesRunner::name()`; choices from `misa_config::NotesRunner::ALL` | n/a | sections/settings.rs:576-584, 737-746 |
| "Summary after each call", hint "Writes a summary with action items into Notes, a little after a call ends. Uses the program above." | toggle | Turns call summaries on or off | kind `call_summary`, value = new bool | n/a | sections/settings.rs:747-752 |
| Group "Memory and goals": "Memory notes", hint "Each night, people, projects and decisions from the day, each with a quote from the records." | toggle | Turns memory notes on or off | kind `memory_notes`, value = new bool | n/a | sections/settings.rs:822-827 |
| "Goals", hint "Chat keeps these in mind on every turn. Up to 4,000 characters."; field placeholder "What you are working toward" | text field (several lines) | Edits the goals text | `recorder::goals` (GET `/control/goals`, `{text}`); a reload fills the field only while it still shows the last saved text, so typing is never wiped | "Reading goals" until read; "Open Misa to see and change your goals." when read-only; the 4,000 limit is only stated in the hint: the window does not enforce it (unclear: whether Misa refuses longer text; not visible in this crate) | sections/settings.rs:162, 213-229, 828-833, 1097-1108 |
| "Save goals" (icon `list-checks`) | button (secondary) | Sends the whole typed text | `recorder::set_goals` (PUT `/control/goals` `{text}`) | allowed only when the text differs from the saved text; refusal kind: goals | sections/settings.rs:232-240, 1109-1114 |
| Group "Selected text and snippets": "Selected text popup", hint "Control Option S: search Misa for the selected text, ask about it or summarize it." | toggle | Turns the selected-text popup shortcut on or off | kind `shortcuts`, value = whole table `{selection_popup, snippet_picker}` with one value flipped | refusal kind: shortcuts (shown under this row) | sections/settings.rs:799-804, 884-890 |
| "Snippet picker", hint "Control Option V: pick a saved snippet and paste it into the app in front." | toggle | Turns the snippet picker shortcut on or off | kind `shortcuts`, whole table | n/a | sections/settings.rs:805-810 |
| "Snippets", hint "Pick one to change it. Saving a name that exists replaces its text."; rows: name + first line of the text cut to 80 characters (aria "Change {name}") | list (rows are buttons) | Click puts that snippet's name and text into the two fields below | `recorder::snippets` (GET `/control/snippets`) | "Reading snippets"; "Open Misa to see and change snippets." when read-only; "No snippets yet" | sections/settings.rs:200-209, 243-247, 811-816, 1118-1161 |
| "Remove {name}" (icon `trash`) | icon button per snippet | Removes that snippet | `recorder::set_snippets` (PUT `/control/snippets` `{snippets}`) with the whole list minus that one | no confirm | sections/settings.rs:267-276, 1150-1153 |
| "Snippet name" (placeholder) | text field (one line) | Name of the snippet to add or change | n/a | n/a | sections/settings.rs:159, 1168 |
| "Text to paste" (placeholder) | text field (several lines) | Text of the snippet | n/a | n/a | sections/settings.rs:160, 1169 |
| "Save snippet" (icon `plus`) | button (secondary) | A saved name is changed in place; a new name is added at the end; both fields are cleared; the whole list is sent | `recorder::set_snippets` (PUT `/control/snippets`) | does nothing when the trimmed name is empty or the text is blank; name is trimmed, text is sent as typed; refusal kind: snippets | sections/settings.rs:251-265, 1170-1174 |

### 3.11 Settings: App

| control (exact label) | kind | what it does | data source or action | states | source file:line |
| --- | --- | --- | --- | --- | --- |
| Group "Menu bar": "Icon when recording"; choices "Misa", "Misa, dimmed", "Eye", "Crossed-out eye", "Filled circle", "Empty circle" (the built-in set `MenuBarIcon::BUILT_IN`; unclear: its exact members and order live in misa-config, the six labels are from `icon_label`), then "Own image" (only when the current icon is none of the built-in ones; shown picked, not pressable), then "Choose image..." | radio group + file picker | Picks the menu bar icon shown while recording | built-in: kind `menu_bar_icon_active`, value = icon name. "Choose image...": system file dialog (one file, no folders, prompt "Use as icon") then `recorder::use_icon_image(data_dir, "active", path)` = POST `/control/menu-icon-image` `{state, source_path}` | refusal kind: menu_bar_icon_active | sections/settings.rs:369-387, 564-574, 611-618, 725, 923-932 |
| "Icon when stopped"; same choices | radio group + file picker | Picks the menu bar icon shown while stopped | kind `menu_bar_icon_inactive`; image: `recorder::use_icon_image(data_dir, "inactive", path)` | refusal kind: menu_bar_icon_inactive | sections/settings.rs:726 |
| "Start at login", hint "Open Misa when you log in to this Mac." | toggle | Turns the login item on or off | kind `start_at_login`, value = new bool | n/a | sections/settings.rs:727-732 |
| Group "Misa": "Local API port", hint "Change api_port in config.toml, then restart Misa."; value in mono | status text (read-only) | Shows the port of the local API | `settings.api_port` (from file: `api_port` or `misa_config::DEFAULT_API_PORT`) | never editable in the window | sections/settings.rs:440, 865-870, 1083 |
| "Quit Misa" (row label and button), hint "Stops recording until you open Misa again." | button (secondary) | Quits the running Misa (the recorder), not this window | `recorder::quit` (POST `/control/quit` `{}`) | disabled when read-only; no confirm; refusal kind: quit | sections/settings.rs:413-416, 871-876, 1084-1091 |

Note for 3.11 (resolves the "unclear" on icon choices): the six built-in menu bar icons are `MenuBarIcon::BUILT_IN = [Misa, MisaDimmed, Eye, EyeClosed, CircleFilled, CircleEmpty]` (crates/misa-config/src/user_config.rs:124-131). The visible label of each still comes from `icon_label` in sections/settings.rs.

### 3.12 AI models (page title "AI models")

All paths below are crates/misa-window/src/sections/models.rs. The page is read on open and after each accepted change with `recorder::models` (GET /control/models). No polling. Jobs are listed in the fixed order notes, ask, chat (models.rs:19); a job missing from Misa's answer gets no row (models.rs:307).

| control (visible label, exact text) | kind | what it does | data source or action | states | source file:line |
| --- | --- | --- | --- | --- | --- |
| "AI models" | page title | Names the page | `sections::page` | none | models.rs:298-346 |
| "Reading models" | status text | Shown until the first read answers | `recorder::models` GET /control/models | loading state | models.rs:298 |
| "Misa isn't running. Open Misa to see and change models." | status text | Replaces the whole page when Misa is stopped | `recorder::models` returned Ok(None) | not-running state; no controls shown | models.rs:299-301 |
| (error text from the failed read) | status text | Replaces the whole page when the read failed | `recorder::models` returned Err | error state | models.rs:302 |
| "Agent jobs" | group heading | Groups the three job rows | none | none | models.rs:343 |
| "Daily notes" / "Ask" / "Chat" (one row per job) | row label | Names the job notes / ask / chat | `job_label` | none | models.rs:155-161, 318 |
| "Uses {Runner}, {model}." (model falls back to "its default model"); plus " The daily note's job.md names its runner, which wins over this choice." when `runner_from_job_file` | hint text under the row label | Says the runner and model in use now | `uses`, from `JobModels.runner`, `.model`, `.runner_from_job_file` | none | models.rs:171-178 |
| "Default" and one choice per runner in `runners` (label: "OpenCode" for "opencode", otherwise the name capitalised) | choice group (one picked), per job | Picks the job's runner; always clears the model | `Models::press` -> `recorder::change(route "models")` POST /control/models body `{job, runner: <name or null>, model: null}` | The picked choice sends nothing when pressed again; "Default" is picked when `chosen_runner` is none | models.rs:187-204, 249-260, 312 |
| one choice per name in `ollama_models` | choice group, per job | Picks one pulled Ollama model for the job | `Models::press` -> POST /control/models body `{job, runner: "ollama", model: <name>}` | Shown only when that job's `chosen_runner` is "ollama" and `ollama_models` is not empty; picked when equal to `chosen_model` | models.rs:205-216, 313-315 |
| model field, placeholder "The runner's default model" | text field (one line), per job | Holds the typed model name | Filled from `JobModels.chosen_model`; a read fills the field only while its text still equals what Misa last showed, so typing is never wiped | none | models.rs:63, 77-85, 263 |
| "Save" (accessible label "Save model") | button (primary), per job | Saves the trimmed typed model with the chosen runner; an empty field sends `model: null` (back to the runner's default) | `Models::save_model` -> `recorder::change(route "models")` POST /control/models body `{job, runner: <chosen_runner>, model: <text or null>}` | Disabled when the job has no chosen runner; then the line "Choose a runner first; a model belongs to one runner." shows under the field | models.rs:128-136, 262-276 |
| (Misa's refusal words under the row) | error line | Shows why Misa refused the last change of that row | `refused` map, set in `Models::send` on Err | Stays until the next successful read | models.rs:139-148, 280-288 |
| "Speech" | group heading | Groups the speech row | none | none | models.rs:344 |
| "Speech to text" with hint "Misa uses the new engine after it restarts." | row label + hint | Names the speech engine row | none | none | models.rs:320-326 |
| one choice per engine in `speech_engines`; label is the engine name, plus " (on this Mac)", " (suggested)" or " (on this Mac, suggested)" | choice group (one picked) | Picks the speech engine for Misa's next start | `Models::press` -> `recorder::change(route "models/speech")` POST /control/models/speech body `{engine}` | Picked when equal to `speech_engine`; picked choice sends nothing; refusal shows under the row | models.rs:218-246, 323 |
| "Search" | group heading | Groups the search row | none | none | models.rs:345 |
| "Search by meaning" with hint "Fixed: another model would need every moment indexed again." and the model name in code style | status text (read-only) | Shows `meaning_model` | `ModelsState.meaning_model` | Cannot be changed | models.rs:327-333 |

### 3.13 Agents (page title "Agents")

All paths below are crates/misa-window/src/sections/agents.rs. On each open `Agents::reload` hides the token, reads the read log and refused tools, reads saved drafts, and runs `misa install-skills --list` (agents.rs:194-209). No polling. Limits: read log looks back 7 days (`READ_DAYS`, agents.rs:45), at most 50 reads shown (`SHOWN_READS`, agents.rs:47); CLI runs use `cli::TIME_LIMIT` (10 minutes).

| control (visible label, exact text) | kind | what it does | data source or action | states | source file:line |
| --- | --- | --- | --- | --- | --- |
| "Agents" | page title | Names the page | `sections::page` | none | agents.rs:689 |
| "Install in every agent" (plus icon) | button (primary) in the page header | Installs Misa's skill in every agent, then reads the list again (a shown token stays shown) | `Agents::install` -> `cli::run(misa, ["install-skills"])` | Hidden while an install is running; a second change is ignored while one runs | agents.rs:474-476, 493-506, 662-666 |
| "Reading each agent's skill[ELLIPSIS]" | status text | Shown while the list is read and no skill rows exist yet | `cli::run(misa, ["install-skills", "--list"])` | loading state | agents.rs:669 |
| (failed list: "Failed. ..." line and last lines, named "misa install-skills --list") | error block | Shows why the list command failed or timed out | `health::run_view` over `Outcome::Failed` / `Outcome::TimedOut` | error state | agents.rs:670-672 |
| skill row: agent name ("OpenCode" for "opencode", else capitalised) and "{State}: {path}" (state capitalised; home folder shown as "~") | list row, one per line of the list output | Shows where each agent's skill is and its state | Parsed by `Skill::read` from lines shaped `<agent> <state>: <path>`; other lines are skipped | none | agents.rs:28-33, 528-552, 646-657 |
| "Remove" (trash icon; accessible label "Remove from {Agent}") | button (secondary), per installed skill | First press opens the confirm; the confirm's "Remove" runs the removal for that one agent | `Agents::remove` -> `cli::run(misa, ["install-skills", "--remove", "--agent", <agent>])` | Shown only when state is exactly "installed" and that agent's removal is not running | agents.rs:478-486, 553-560 |
| "Remove the Misa skill from {Agent}?" with "Cancel" and "Remove" | inline confirm (group) under the row | "Cancel" closes it; "Remove" (primary) runs the removal | `Agents::cancel`, `Agents::remove` | Shown only for the agent being asked about | agents.rs:488-491, 565-600 |
| (last install or remove result, named "Install" or "Remove from {agent}") | status block | Shows "{name} is running.", the output, or "Failed. ..." with last lines | `health::run_view` over `change` | running / done / failed / timed out | agents.rs:685 |
| "API token" with "Agents send this to Misa's local API. Anyone who has it can search your recordings." | label + hint | Names the token row | none | none | agents.rs:614-615 |
| token value (16 bullet characters while hidden) | status text, code style, truncated | Shows the agent token once Show is pressed | `local_api::token(data_dir, "token")` (reads the `token` file; the control token is never read here) | Hidden again on every open of the page | agents.rs:194-196, 602-633 |
| "Show" | button (secondary) | Reads and shows the token | `Agents::show_token` -> `local_api::token` | Shown only while hidden; no file: note "Misa writes the token the first time it starts."; read error: the error text as a note | agents.rs:508-515, 634-636, 642 |
| "Copy" | button (secondary) | Copies the token to the clipboard | `Agents::copy_token` -> `cx.write_to_clipboard` | Shown only while the token is shown | agents.rs:522-526, 638 |
| "Hide" | button (secondary) | Hides the token | `Agents::hide_token` | Shown only while the token is shown | agents.rs:517-520, 639 |
| "Recent reads" | group heading | Groups the read log | none | none | agents.rs:427 |
| read row: local time "%b %-d, %H:%M" (raw text if it does not parse), caller, tool, "read" or "refused" (refused in the danger colour), query (truncated) | list, newest order as Misa sends it, first 50 | Shows each agent read from Misa's read log | `recorder::agent_reads(data_dir, 7)` GET /control/agent-reads?days=7 | Loading "Reading the read log[ELLIPSIS]"; stopped "Misa is not running, so its read log can't be shown."; error "Could not read the read log: {error}"; empty "No agent reads yet. Each search, timeline or note an agent reads shows here." | agents.rs:106-112, 212-226, 403-440 |
| "Tools each agent may use" | group heading | Groups the tool switches | none | Shown only when the read log is live | agents.rs:428 |
| one row per agent, with one switch per tool (accessible label "{agent} may use {tool}", tool name beside it) | toggles | Lets the agent use the tool, or stops it; then reads the log and refused tools again | `Agents::allow` -> `recorder::allow_agent_tool` (POST /control/settings `{kind: "agent_tool_allowed", value: {agent, tool, allowed}}`); state from `recorder::settings().agent_tools` (GET /control/state) | Agents: every caller in the log or in the refused list except "misa-window", "misa-notes", "misa-cli", sorted by name. Tools: "search", "timeline", "get_note" first, then any other tool in the log or refused list. Empty: "Switches show for each agent after its first read."; failed switch: alert "Could not change the tool: {error}" | agents.rs:41-43, 89-104, 382-401, 441-470 |
| "Draft a skill" with "Misa sends what it recorded in that time to chat's model, which writes a SKILL.md for the task." | group heading + hint | Names the draft area | none | none | agents.rs:365-366 |
| name field, placeholder "Skill name, such as file-expenses" | text field (one line) | Holds the skill name; trimmed before use; cleared after a draft is queued | `draft_name` | Empty name: alert "Name the skill first, such as file-expenses." and nothing is sent | agents.rs:160, 244-249, 302, 374 |
| "Last 30 minutes" / "Last hour" / "Last 2 hours" | buttons (secondary) | Starts a draft from the last 30 / 60 / 120 minutes; reads chat's runner first | `Agents::draft` -> `recorder::state` (GET /control/state, field `chat`), then `recorder::draft_skill` POST /control/skill-draft `{name, from_ms, to_ms, runner}` with `to_ms` = now and `from_ms` = now minus the minutes | Disabled while "Sending[ELLIPSIS]"; refusals shown as an alert: "Misa is not running.", "This Misa has no chat runner to draft with.", chat's `blocked` reason, or the error text | agents.rs:50, 242-278, 292-307, 320-327 |
| "Send what Misa recorded in the last {N} minutes to {service}?" with "Send to {service}" and "Cancel" | inline confirm | Shown when chat's runner is a cloud service (`search::cloud_service`); "Send to {service}" (primary) sends the draft, "Cancel" drops it | `Agents::send_draft`, `Agents::cancel_draft` | A local runner sends at once with no confirm; pressing a range again resets the confirm | agents.rs:268-274, 281-290, 328-342 |
| "Sending[ELLIPSIS]" / "Drafting {name}. A notification says when it's ready." | status text | Says how the last draft request went | `DraftStatus` | sending / queued | agents.rs:343-347 |
| "Saved drafts" with one row per draft (name) and "Copy" | list with a button (secondary) per row | Copies the draft's text to the clipboard | `recorder::skill_drafts` GET /control/skill-drafts; `Agents::copy_draft` -> `cx.write_to_clipboard` | Loading "Reading saved drafts[ELLIPSIS]"; stopped "Misa is not running, so saved drafts can't be shown."; error "Could not read saved drafts: {error}"; empty "No drafts yet." (no heading then) | agents.rs:228-238, 309-315, 348-360 |

### 3.14 Plugins and jobs (page title "Plugins and jobs")

All paths below are crates/misa-window/src/sections/plugins.rs. Read on open, after each accepted change and after a filter change: `recorder::plugins` then `recorder::jobs` (plugins.rs:106-137). No polling.

| control (visible label, exact text) | kind | what it does | data source or action | states | source file:line |
| --- | --- | --- | --- | --- | --- |
| "Plugins and jobs" | page title | Names the page | `sections::page` | none | plugins.rs:400 |
| "Reading plugins" | status text | Shown until the first read answers | `recorder::plugins` GET /control/plugins, `recorder::jobs` GET /control/jobs | loading state | plugins.rs:357 |
| "Misa isn't running. Open Misa to see and change plugins." | status text | Replaces the page when Misa is stopped | either read returned Ok(None) | not-running state | plugins.rs:358-360 |
| (error text from the failed read) | status text | Replaces the page when a read failed | Err from either read | error state | plugins.rs:361 |
| plugin row: name, then "{state words} [middle dot] {Built in or Outside, sandboxed} [middle dot] v{version}" | list row, one per plugin | Shows each plugin and its state | `Plugin` fields; state words: "On" (active, running), "Starting", "Not started", "Stopped", "Off" (disabled), "Failed: {error}" or "Failed", otherwise the state with "_" as spaces | State line in the danger colour when failed | plugins.rs:201-214, 269-285 |
| "May use: {a, b}" | status text | Lists `requires` | `Plugin.requires` | Shown only when not empty | plugins.rs:286-288 |
| "Restarted {n} times in the last hour" | status text | Shows `restarts_last_hour` | `Plugin.restarts_last_hour` | Shown only when above 0 | plugins.rs:289-291 |
| "Takes effect when Misa restarts." | status text | Says the last switch waits for a restart | `after_restart` set from the `after_restart` reply of `recorder::switch_plugin` | Shown until a later switch of that plugin answers without waiting | plugins.rs:181-188, 292-294 |
| "Its {section name} section is hidden while it's off." | status text | Names the sidebar section an off plugin hides | `section_of` (`Section::plugin()`) | Shown only when the plugin is off and provides a section | plugins.rs:216-219, 295-297 |
| plugin switch (accessible label "{name} on") | toggle | Turns the plugin on or off, then reads again | `Plugins::press` -> `recorder::switch_plugin(id, on)` POST /control/plugins/{id}/enable or /disable | On unless state is "disabled". Refusal: Misa's words on that row until the row is pressed again or leaves the list | plugins.rs:89-91, 166-197, 298-312 |
| locked switch for the plugin with id "control" (accessible label "{name} on, always") | toggle shown on, 40% opacity, no click | Shows that the window's own controls cannot be turned off here | none (no action offered) | Always on, never pressable | plugins.rs:18, 75, 302-306 |
| "Background jobs" | group heading | Groups the job list | none | none | plugins.rs:395 |
| "All" / "Failed" / "Queued" / "Running" (group accessible label "Show jobs") | choice group (one picked) | Filters the job list; a change reads again | `Plugins::filter_by` -> `recorder::jobs(state)` GET /control/jobs or /control/jobs?state=failed, queued or running | "All" picked first; pressing the picked one does nothing | plugins.rs:21-22, 158-163, 365-371, 396 |
| job row: name ("Daily note" for notes.daily, "Chat answer" for chat-turn, otherwise the kind with ".", "-", "_" as spaces and capitalised), then "{State} [middle dot] tried {a} of {b} times [middle dot] {age}" (the middle part is left out when attempts is 0) | list row, one per job | Shows each job; the job id is not shown | `Job` fields; age: "just now" (<60 s), "{n} min ago" (<1 h), "{n} h ago" (<1 day), "{n} days ago" (<7 days), else local date "%-d %b %Y" | none | plugins.rs:222-262, 316-324 |
| (job's last error) | error line | Shows `last_error` | `Job.last_error` | Shown only when present | plugins.rs:325-327 |
| "Cancel" (x icon; accessible label "Cancel job {id}") | button (secondary) | Cancels a queued or running job, then reads again | `Plugins::press` -> `recorder::act_on_job(id, "cancel")` POST /control/jobs/{id}/cancel | Offered only for state queued or running; refusal shows on the row | plugins.rs:77-85, 333-343 |
| "Retry" (refresh icon; accessible label "Retry job {id}") | button (secondary) | Retries a failed or cancelled job, then reads again | `Plugins::press` -> `recorder::act_on_job(id, "retry")` POST /control/jobs/{id}/retry | Offered only for state failed or cancelled and kind not "chat-turn" (a chat reply is retried from its chat); succeeded jobs offer nothing | plugins.rs:77-85, 333-343 |
| "No background jobs yet." / "No {state} jobs." | status text | Empty state of the job list, with or without a filter | none | empty state | plugins.rs:374-380 |

### 3.15 Maintenance (page title "Maintenance"; module `sections/health.rs`)

All paths below are crates/misa-window/src/sections/health.rs. Every row runs the `misa` program through `cli::run` with `cli::TIME_LIMIT` (10 minutes); the window never passes `--force` (health.rs:1-3). On each open `Health::reload` reads `recorder::state` (GET /control/state) to learn whether Misa runs and, when it does, `recorder::timings` (GET /control/timings) (health.rs:198-221). No polling. A row is offered only when (it does not use the default folder, or the window's data folder equals `misa_core::paths::default_misa_data_dir()`) and (it does not need Misa quit, or Misa is known to be quit) (health.rs:223-226). A press is ignored while that row's command is running (health.rs:229).

| control (visible label, exact text) | kind | what it does | data source or action | states | source file:line |
| --- | --- | --- | --- | --- | --- |
| "Maintenance" | page title | Names the page | `sections::page` | none | health.rs:427 |
| "Recorder status" / "Whether Misa is running, and how much it has kept." / button "Show" | row with button (secondary) | Runs the status command and shows its output | `cli::run(misa, ["status", "--data-dir", <dir>])` | While running the button is replaced by "Running[ELLIPSIS]" and the line "Recorder status is running." shows | health.rs:33, 47, 68, 97, 255-290 |
| "Doctor" / "Permissions, the last capture, free disk and folder modes." / button "Run" | row with button (secondary) | Runs the doctor checks | `cli::run(misa, ["doctor", "--data-dir", <dir>])` | same running state | health.rs:34, 48, 69, 98 |
| "Database check" / "A quick integrity check of the database." / button "Check" | row with button (secondary) | Checks the database | `cli::run(misa, ["db", "check"])` | Offered only when the window shows the default data folder | health.rs:35, 49, 70, 99, 121-123 |
| "Backup" / "A copy of the database, saved beside it with today's date and time." / button "Back up" | row with button (secondary) | Writes a new backup file in the data folder | `cli::run(misa, ["backup", "--data-dir", <dir>, "export", "--output", <dir>/backup-YYYY-MM-DD-HHMMSS.sqlite])` (local time) | A new name each press, because the command refuses to write over an earlier backup | health.rs:36, 50, 71, 100-106, 238 |
| "Timings" | group heading | Groups the timing rows | none | Shown only when Misa runs and timings were read or failed | health.rs:421-423 |
| "Text reading" / "Database write" / "First picture" / "Speech to text" / "Segments waiting" | read-only rows, value in code style | Shows each step's average time and the waiting count | `recorder::timings` GET /control/timings | Value "Not measured yet" when missing; under 999.5 ms shown as "{n} ms" with no decimals, otherwise "{n.n} s"; read error: "Misa's timings could not be read: {error}"; an older Misa without timings shows no group | health.rs:344-367 |
| "Repair" | group heading | Groups the repair rows | none | Always shown | health.rs:411, 424 |
| "Repair lock" / "Clears a repair lock left by a repair that was stopped." / button "Clear" | row with button (secondary) | Clears the repair lock | `cli::run(misa, ["db", "unlock"])` | Offered only for the default data folder; no confirm | health.rs:37, 51, 72, 107 |
| "Clean-up preview" / "Lists leftover repair and backup files. Deletes nothing." / button "Preview" | row with button (secondary) | Lists leftover files | `cli::run(misa, ["db", "cleanup"])` | Hidden unless default folder and Misa is quit | health.rs:38, 52, 73, 108, 116-118 |
| "Clean up old data" / "Deletes the leftover files the preview lists. Recordings stay." / button "Clean up" | row with button (danger) | First press opens the confirm; confirming deletes the leftover files | `cli::run(misa, ["db", "cleanup", "--apply"])` | Hidden unless default folder and Misa is quit; needs the confirm | health.rs:39, 53, 61, 74, 109, 128 |
| "Repair database" / "Rebuilds a damaged database from what can still be read." / button "Repair" | row with button (danger) | First press opens the confirm; confirming rebuilds the database | `cli::run(misa, ["db", "recover"])` | Hidden unless default folder and Misa is quit; needs the confirm | health.rs:40, 54, 61, 75, 110, 129 |
| "Delete the leftover files the preview lists?" / "Rebuild the database from what can still be read?" with "Cancel" and the row's button word ("Clean up" / "Repair", danger look) | inline confirm (group) under the row | "Cancel" closes it; the second button runs the command | `Health::cancel`, `Health::press` | One confirm open at a time (`asking`) | health.rs:126-132, 232-237, 250-253, 292-324 |
| run result under each row | status block (role status) | Running: "{name} is running."; done: the output lines in a code panel (nothing when empty); failed: "Failed. Ended with exit code {code}." or "Failed. Couldn't run." or "Failed. Ran for 10 minutes and was stopped.", then the last lines | `run_view` over `cli::Outcome` | Kept per row until the row is run again | health.rs:369-395 |
| repairs note (info notice) | status text | One of: "Database actions work only on {default folder}, and this window shows another folder."; "Checking whether Misa is running[ELLIPSIS]"; "Quit Misa first to preview, clean up or repair the database."; "Couldn't tell whether Misa is running, so clean up and repair stay hidden. {why}" | `Health::repairs_note` | No note when the folder is the default and Misa is quit | health.rs:326-339, 426 |

## 4. recorder.rs API

File: crates/misa-window/src/recorder.rs. Every call goes to `http://127.0.0.1:{port}/control/{route}` with the header `Authorization: Bearer <contents of <data_dir>/control-token>`. The port is `api_port` from the data folder's config (`local_api::port`, local_api.rs:9-14).

Shared transport rules:
- Reads (`read`, recorder.rs:260-273): GET, 5 s timeout. Result `Ok(None)` when the token file is missing or the connection fails (Misa is not running). Other failures are errors.
- Writes (`request`, recorder.rs:371-396): 30 s timeout. No token file or a failed connection gives the error "Misa isn't running" (`NOT_RUNNING`, recorder.rs:572). A non-2xx answer gives the answer's `error` text, or "Misa answered {status}" when there is none.
- The HTTP client is built by `local_api::client(timeout)` (local_api.rs:26-28): no proxy, 3 s connect timeout, and the given total timeout.

| pub fn (signature) | method + route | request body | response type and fields | line |
| --- | --- | --- | --- | --- |
| `state(data_dir: &Path) -> Result<Option<RecorderState>>` | GET /control/state | none | `RecorderState { paused: bool, status: Option<String>, login_item: Option<String>, last_note_failure: Option<String>, settings: Option<SettingsState>, ask: Option<AskState>, chat: Option<AskState> (default), plugins_off: Vec<String> (default) }`; `AskState { runner: String, blocked: Option<String> }` | 38 (structs 10, 31) |
| `settings(data_dir: &Path) -> Result<Option<SettingsState>>` | GET /control/state (takes its `settings` part) | none | `SettingsState { capture_mode: String, keep_media_days: Value (a number of days or "forever"), keep_text_days: Value, transcript_language: String, menu_bar_icon_active: String, menu_bar_icon_inactive: String, start_at_login: bool, notes_runner: String, spoken_languages: Vec<String>, excluded_apps: Vec<String>, built_in_excluded_apps: Vec<String>, continuous_interval_seconds: u32, search_by_meaning: bool, api_port: u16, agent_tools: BTreeMap<String, Vec<String>> (default), apps: BTreeMap<String, AppRuleState> (default), call_summary: bool (default true), notifications: NotificationsState (default), voice: VoiceState (default), shortcuts: ShortcutsState (default), memory_notes: bool (default true) }`; `ShortcutsState { selection_popup: bool, snippet_picker: bool }`; `VoiceState { shortcut: String, spoken_replies: bool }`; `NotificationsState { enabled: bool, quiet_start: String "HH:MM", quiet_end: String "HH:MM" }`; `AppRuleState { record: bool, pictures: bool, call_audio: bool, instructions: String }` | 143 (structs 44, 84, 98, 116, 135) |
| `set_setting(data_dir: &Path, kind: &str, value: serde_json::Value) -> Result<()>` | POST /control/settings | `{kind, value}`. Kinds the window sends: capture_mode, continuous_interval_seconds, keep_media_days, keep_text_days, transcript_language, spoken_languages, menu_bar_icon_active, menu_bar_icon_inactive, start_at_login, notes_runner, call_summary, notifications, voice, shortcuts, memory_notes, search_by_meaning, excluded_apps_added, excluded_apps_removed, app_rule, app_rule_removed, agent_tool_allowed | none | 153 |
| `agent_reads(data_dir: &Path, days: u32) -> Result<Option<Vec<AgentRead>>>` | GET /control/agent-reads?days={days} | none | `{reads: [AgentRead]}`; `AgentRead { at: String (RFC 3339, UTC), caller: String, tool: String, allowed: bool, query: String }` | 170 (struct 159) |
| `allow_agent_tool(data_dir: &Path, agent: &str, tool: &str, allowed: bool) -> Result<()>` | POST /control/settings (through `set_setting`) | `{kind: "agent_tool_allowed", value: {agent, tool, allowed}}` | none | 179 |
| `use_icon_image(data_dir: &Path, state: &str, source_path: &Path) -> Result<()>` | POST /control/menu-icon-image | `{state: "active" or "inactive", source_path}` | none | 184 |
| `quit(data_dir: &Path) -> Result<()>` | POST /control/quit | `{}` | none | 189 |
| `timings(data_dir: &Path) -> Result<Option<Timings>>` | GET /control/timings | none | `Timings { text_reading_ms: Option<f64>, database_write_ms: Option<f64>, first_picture_ms: Option<f64>, speech_to_text_ms: Option<f64>, segments_waiting: u64 }` | 246 (struct 232) |
| `models(data_dir: &Path) -> Result<Option<ModelsState>>` | GET /control/models | none | `ModelsState { jobs: Vec<JobModels>, runners: Vec<String>, speech_engine: String, speech_engines: Vec<String>, meaning_model: String, speech_on_mac: Vec<String> (default), suggested_speech: Option<String> (default), ollama_models: Vec<String> (default) }`; `JobModels { job: String ("notes", "ask" or "chat"), runner: String, model: Option<String>, chosen_runner: Option<String>, chosen_model: Option<String>, runner_from_job_file: bool }` | 251 (structs 195, 210) |
| `set_recording(data_dir: &Path, on: bool) -> Result<()>` | POST /control/recording | `{on}` | none | 276 |
| `reopen_with_key(data_dir: &Path, section: Option<&str>, replacing: u32) -> Result<()>` | POST /control/window | `{section, replacing}` (`replacing` is the process id of the window being replaced) | none | 283 |
| `take_selection(data_dir: &Path) -> Result<Option<String>>` | GET /control/selection | none | `{text: Option<String>}` | 296 |
| `snippets(data_dir: &Path) -> Result<Option<Vec<Snippet>>>` | GET /control/snippets | none | `{snippets: [Snippet]}`; `Snippet { name: String, text: String }` | 305 (struct 289) |
| `set_snippets(data_dir: &Path, snippets: &[Snippet]) -> Result<()>` | PUT /control/snippets | `{snippets}` (the whole list) | none | 315 |
| `goals(data_dir: &Path) -> Result<Option<String>>` | GET /control/goals | none | `{text: String}` | 320 |
| `set_goals(data_dir: &Path, text: &str) -> Result<()>` | PUT /control/goals | `{text}` | none | 330 |
| `skill_drafts(data_dir: &Path) -> Result<Option<Vec<SkillDraft>>>` | GET /control/skill-drafts | none | `{drafts: [SkillDraft]}`; `SkillDraft { name: String, text: String }` | 342 (struct 336) |
| `draft_skill(data_dir: &Path, name: &str, from_ms: i64, to_ms: i64, runner: &str) -> Result<()>` | POST /control/skill-draft | `{name, from_ms, to_ms, runner}` | none | 353 |
| `paste_snippet(data_dir: &Path, name: &str) -> Result<()>` | POST /control/snippets/paste | `{name}` | none | 359 |
| `change(data_dir: &Path, route: &str, body: serde_json::Value) -> Result<()>` | POST /control/{route} | the given body. Used with route "models" (`{job, runner, model}`) and "models/speech" (`{engine}`) | none | 365 |
| `chats(data_dir: &Path) -> Result<Option<ChatList>>` | GET /control/chats | none | `ChatList { chats: Vec<ChatSummary>, unreadable: usize }`; `ChatSummary { id: String, title: String, messages: usize, answering: bool }` | 452 (structs 437, 445) |
| `chat(data_dir: &Path, id: &str) -> Result<Option<Chat>>` | GET /control/chats/{id} | none | `Chat { id: String, title: String, messages: Vec<ChatMessage>, pending: Option<ChatPending> }`; `ChatMessage { id: String, role: String ("user" or "assistant"), text: String, tools: Vec<ToolUse>, error: Option<String> }`; `ToolUse { name: String, summary: String }`; `ChatPending { message_id: String, runner: String, tools: Vec<ToolUse> }` | 457 (structs 400, 408, 421, 428) |
| `new_chat(data_dir: &Path) -> Result<Chat>` | POST /control/chats | none | `Chat` (as above) | 461 |
| `send_message(data_dir: &Path, id: &str, text: &str, runner: &str) -> Result<()>` | POST /control/chats/{id}/messages | `{text, runner}` | none | 466 |
| `retry_chat(data_dir: &Path, id: &str, runner: &str) -> Result<()>` | POST /control/chats/{id}/retry | `{runner}` | none | 472 |
| `stop_chat(data_dir: &Path, id: &str) -> Result<()>` | POST /control/chats/{id}/stop | none | none | 477 |
| `start_voice(data_dir: &Path) -> Result<()>` | POST /control/voice/start | none | none | 482 |
| `stop_voice(data_dir: &Path) -> Result<Option<String>>` | POST /control/voice/stop | none | `{text: Option<String>}` (the heard words; none for silence) | 487 |
| `delete_chat(data_dir: &Path, id: &str) -> Result<()>` | DELETE /control/chats/{id} | none | none | 496 |
| `plugins(data_dir: &Path) -> Result<Option<PluginList>>` | GET /control/plugins | none | `PluginList { plugins: Vec<Plugin> }`; `Plugin { id: String, name: String, version: String, kind: String ("built_in" or "outside"), requires: Vec<String>, state: String (not_started, starting, active, running, stopped, failed, disabled), error: Option<String>, restarts_last_hour: usize }` | 523 (structs 502, 518) |
| `switch_plugin(data_dir: &Path, id: &str, on: bool) -> Result<bool>` | POST /control/plugins/{id}/enable or /control/plugins/{id}/disable | none | `{after_restart: bool (default false)}`; the function returns that flag | 529 |
| `jobs(data_dir: &Path, state: Option<&str>) -> Result<Option<JobList>>` | GET /control/jobs or /control/jobs?state={state} | none | `JobList { jobs: Vec<Job> }`; `Job { id: i64, kind: String, state: String (queued, running, succeeded, failed, cancelled), attempts: i64, max_attempts: i64, last_error: Option<String>, created_at_ms: i64 }` | 560 (structs 542, 554) |
| `act_on_job(data_dir: &Path, id: i64, act: &str) -> Result<()>` | POST /control/jobs/{id}/{act} (`act` is "cancel" or "retry") | none | none | 568 |

All `Timings` fields carry `#[serde(default)]` (recorder.rs:232-244), so an older Misa that leaves them out still reads.

Two more HTTP calls live outside recorder.rs (crates/misa-window/src/search.rs):

| pub fn (signature) | method + route | request | response | line |
| --- | --- | --- | --- | --- |
| `search(data_dir: &Path, question: &str) -> Result<Option<Answer>>` | GET /search?q={question}&content_type=all&limit=50 | Bearer token from the `token` file (the agent token, not the control token); header `x-misa-agent: misa-window`; 40 s timeout | `Answer` holding `Found` items (structs at search.rs:17, 26); Ok(None) when Misa is stopped; a failed search is an error, not an empty list | search.rs:69-86 |
| `ask(data_dir: &Path, question: &str, runner: &str) -> Result<Option<Reply>>` | POST /control/ask | `{question, runner}`; control token; 180 s timeout | `Reply` (struct at search.rs:90); Ok(None) when Misa is stopped | search.rs:111-124 |
| `cloud_service(runner: &str) -> Option<&'static str>` | none | none | The company name when the runner sends text to a cloud service, else None | search.rs:97 |

## 5. Other data access

Everything below is read or done by the window itself, not through recorder.rs. Paths are under crates/misa-window/src/.

| what | function(s) | file:line |
| --- | --- | --- |
| Data key handed in at start; work folder for sealed files | `misa_db::read_handed_data_key`, `misa_db::set_data_key`, `misa_db::sealed::set_work_dir(<data_dir>/tmp)` | main.rs:75, 85-86 |
| Data key from the keychain (only when Misa is not running) | `misa_secrets::data_key::load` | main.rs:101 |
| Config file (API port) | `local_api::port` -> `misa_config::load_user_config(data_dir).api_port` | local_api.rs:9-14 |
| Token files `token` and `control-token` in the data folder | `local_api::token(data_dir, file)` | local_api.rs:17-24 |
| Agent token shown on the Agents page | `local_api::token(&data_dir, "token")` | sections/agents.rs:509 |
| Timeline database reads | `misa_db::DayReader::open(&data_dir)`, `reader.moments(from, until)`, `reader.last_before(from)`, `reader.call_lines(&clips)`, `reader.sound_files(&clips)`, `reader.call_in_progress()` | window.rs:358-370, 411-414, 576 |
| One picture's record | `reader.picture(id)` | picture.rs:27 |
| Reader closed on quit | `close_reader_on_quit` -> `reader.close()` | sections.rs:276-289 |
| Calls page database reads | `DayReader::open`, `reader.calls(older_than, 50)`, `reader.call_lines` | sections/calls.rs:119-124, 164 |
| Sealed picture and sound files | `misa_db::sealed::read_data_file` | picture.rs:74, sound.rs:39 |
| Video frames | ffmpeg found by `misa_core::find_ffmpeg_path`; input through `misa_db::sealed::tool_input` on file descriptor 3; up to 12 pictures per run | picture.rs:91-119 |
| Sound playback | `sound::Speakers` (AVAudioPlayer); fastest rate 2.0 (`FASTEST`) | sound.rs (whole file) |
| Microphone in use by another app | `sound::microphone_in_use` -> `misa_mic::other_apps_on_microphone` | sound.rs:14-16 |
| Spoken replies | `speech::MacVoice` (AVSpeechSynthesizer) behind trait `Speaker { say, stop }` | speech.rs:20-38 |
| Notes list | `notes::list` over `<data_dir>/notes/<job>/<YYYY-MM-DD>.md` | sections/notes.rs:24-46 |
| Note text (sealed or plain) | `misa_db::sealed::read_data_text(&note.path)`; `misa_db::has_data_key()` decides whether the folder button shows | sections/notes.rs:93, 65 |
| Open the notes folder in Finder | `cx.open_with_system(&folder)` | sections/notes.rs:138 |
| Saved window preferences | `window_prefs` load and save of `window.json` in the data folder (mode 0600, written through a temp file) | window_prefs.rs (whole file) |
| "Get started" done marker | `setup-done` file in the data folder | sections/get_started.rs |
| Settings when Misa is stopped (read-only) | `misa_config::load_user_config(&data_dir)` and `from_file` | sections/settings.rs:180, 420-463 |
| Picking a menu bar icon image | system file dialog `cx.prompt_for_paths` | sections/settings.rs:370 |
| Running the `misa` program | `cli::misa_program`, `cli::app_holding`, `cli::run(program, arguments, limit)`; limit `cli::TIME_LIMIT` = 10 minutes; `Outcome::{Done{output}, Failed{code, last_lines}, TimedOut{last_lines}}`, last 40 lines kept | cli.rs:13, 28, 33, 53 |
| `misa` commands the window runs | Calls: `export --meeting-id {id} --data-dir {dir} --open`. Agents: `install-skills --list`, `install-skills`, `install-skills --remove --agent {agent}`. Maintenance: `status --data-dir {dir}`, `doctor --data-dir {dir}`, `db check`, `backup --data-dir {dir} export --output {dir}/backup-YYYY-MM-DD-HHMMSS.sqlite`, `db unlock`, `db cleanup`, `db cleanup --apply`, `db recover` | sections/calls.rs; sections/agents.rs:200, 475, 485; sections/health.rs:94-113 |
| Default data folder (decides which Maintenance rows show) | `misa_core::paths::default_misa_data_dir()` | sections/health.rs:167 |
| Home folder name, to shorten skill paths to "~" | `std::env::var("HOME")` | sections/agents.rs:647-652 |
| Opening the Misa app | `/usr/bin/open` | shell.rs:414 |
| Clipboard writes | `cx.write_to_clipboard` (API token, skill draft text; other pages as listed in their tables) | sections/agents.rs:312, 524 |
| Links in Markdown | `cx.open_url`, only for https, http and mailto | markdown.rs:423-471 |
| Local time formatting | `misa_time` (`Local`, `Utc`, `DateTime`) | sections/agents.rs:108-112, sections/plugins.rs:229-231, sections/health.rs:238 |

## 6. Behaviours pinned by tests

Timing constants the tests lean on: window.rs:37 `BEAT` 50 ms; window.rs:39 `PICTURE_STAYS` 500 ms; window.rs:41 `SILENT_CALL_STAYS` 2 s; window.rs:43 `CALL_CHECK` 2 s; window.rs:44 `TYPING_ENDS` 300 ms (search-as-you-type wait); shell.rs:31 `STATE_CHECK` 2 s (recorder state poll); sections/chat.rs:27 `POLL` 1 s (answering chat re-read).

Startup (main.rs:198-240, cli.rs, window_prefs.rs, recorder.rs tests)
- The data key is read from standard input only; the window asks Misa to reopen it with the key first (section name in lowercase) and uses the keychain only when Misa is absent.
- The `misa` program path differs inside the app and in a build folder; a missing program is named in the error; only the last 40 lines are kept; the time limit kills the run.
- Window preferences round trip; a broken file gives defaults; the file has mode 0600; no temp file is left behind.
- recorder: GET /control/state carries the control token; POST /control/recording bodies; the reopen body; "Misa isn't running" errors on writes; a stopped Misa is Ok(None) on reads.

Shell and navigation (shell.rs:936-1387)
- "Get started" shows until Done and is remembered; opening another section leaves it but it is offered again on the next launch.
- Section argument: old names still work, any letter case, 1 to 32 characters of lowercase letters and hyphens.
- Sidebar has 4 daily items, then Back and 8 settings items; cmd-1 to cmd-4 open the daily pages; cmd-, opens the last settings page; Back returns to the last daily page; fallbacks when the remembered page is hidden.
- Opening Models shows the settings sidebar. Setting changes reach Settings and Ask without reopening.
- Footer lines and actions; a refused message stays until the next answer; cmd-k focuses the question; Stop posts `{"on":false}` and then shows Start.
- Opening Notes re-reads the notes. Clicking rows works when the sidebar is collapsed too.
- A section hidden by an off plugin is not shown, and its shortcut does nothing.
- cmd-\ collapse is saved; the toggle is not drawn under the window buttons.
- At the minimum width 720 the list and the main part fit (240 + 200 + 16 + 260); nothing overflows the right 8 px at 720 x 480 in any section.

Timeline (window/tests.rs, day.rs, window/pictures.rs, picture.rs)
- Every state draws (window/tests.rs:271); the smallest window 720 x 480 still holds everything, with the list open (cmd-l) (323).
- An empty day leads to the last recorded one (332); a Mac without recordings says so (338); a day that cannot be read says so (408).
- Keys move through the day (346); typing in a field does not play or move (365); space on a focused button presses only the button (382).
- Moments recorded since opening are taken in (392); a refresh keeps the open moment unless it was the last one.
- Up and down move through search results (420); a result opens its day and moment (532).
- Each moment shows its picture or why there is none (441).
- Playing shows each picture for the same time: 500 ms at normal speed, half that at twice the speed; pause holds the position (548). A picture still being read gets its full time before play moves on (457).
- A call plays its sound and the day waits for it (567); a call whose sound cannot play does not hold up the day (583); a call plays without sound while another app uses the microphone (592); a playing call goes silent when a call starts and stays silent (605); a failed call check keeps the last answer (620).
- Play at the end starts the day again and stops at the end (635).
- The strip opens the moment nearest to the pointer (650).
- Search says when Misa is stopped (469). A cloud runner needs a yes for its company once (478); pressing Ask again after the warning is the yes (517). Ask names where text goes and why it cannot run (486); Ask says when Misa is stopped, and typing clears the answer (505).
- Speed target, ignored by default (709): on a day of 5,000 screens a list frame takes at most 16 ms and a picture at most 150 ms (95th percentile).
- day.rs: opens on the last moment and stops at both ends; a filter keeps the nearest moment; a found moment reopens "Everything"; a call shows the screen from within 5 minutes (none at 301 s); stepping past a call; nearest moment; pictures read ahead in the direction of travel; day bounds follow daylight saving changes.
- window/pictures.rs: the open picture is read first, then the ones ahead; the previous one stays; the cache holds at most 24 pictures and never drops one in use.
- picture.rs: each video position gives its own picture at rates 0.5, 1 and 0.3333; sealed files are readable; an unreadable video is an error; bitmaps are upright; a zero-size bitmap is an error; pixel order is BGRA.

Search (search.rs tests)
- Order kept; unknown kinds skipped; a note's parts joined; a malformed moment is an error; the passage is cut near the found word.
- The query string is `q=a+%26+b&content_type=all&limit=50` with the bearer token; a failed search is an error, not an empty list.
- Cloud service names per runner; the ask body and refusal words; a stopped Misa is None.

Popups (popup.rs tests)
- Selected text is cut at 4,000 characters with a note; "Summarise" is the default; search words are 200 characters on one line; snippet matching; moving the pick stops at both ends; only two popup modes exist.

Text field (text_field.rs:945-1023)
- A click before new text is drawn lands inside the new text, on a character boundary.
- shift-enter adds a line only in a multi-line field; a one-line field ignores it and passes it to its parent.
- Up and down in a multi-line field stay in the field: above the first row goes to the start, below the last row goes to the end.
- Home and End stay on the cursor's line.
- Paste keeps new lines only in a multi-line field; in a one-line field "a\nb" becomes "a b".
- A multi-line field grows, stops at 8 rows, then scrolls so the last row shows.

Markdown (markdown.rs:483-561)
- Spoken text drops marks and code. No Markdown marker reaches the screen.
- Every block kind is read: nested lists, numbered lists with their start number, quotes, code without a trailing new line, table alignment, rules.
- Bold, italic, code and links cover exactly the right words. Only web and mail links open (not `file:`, `javascript:` or `misa:`).
- Soft line breaks join into one paragraph; blank text gives no blocks; an unfinished answer (an open code fence or list) still reads.

Chat (sections/chat.rs:916-1323)
- The list keeps Misa's order. The first message makes a chat, then sends the trimmed text with the runner; a message in an open chat goes to that chat.
- shift-enter adds a line and enter sends both lines; an empty message sends nothing.
- A cloud runner needs a yes once per window; the warning says the model can look up recorded moments. A blocked runner sends nothing and says why. Without Misa nothing is sent ("Start Misa to chat.").
- A refused message keeps its text and shows Misa's words; a refused first message also deletes the empty chat. Text typed while sending stays.
- An answering chat is re-read until it is answered. A finished answer is read aloud only when spoken replies are on; opening an already answered chat reads nothing.
- Stop posts /control/chats/{id}/stop.
- The microphone puts the heard words after the typed text ("note: hello misa"); silence leaves the composer alone; a refusal shows.
- Deleting the open chat closes it.
- An unanswered question can be asked again (retry with the runner); a cloud retry needs the same yes; an answered chat offers no retry.

Calls (sections/calls.rs:516-665)
- A long app name stays inside the narrowest list. Lines one side said in a row form one turn; blank lines are skipped.
- Newest first; lengths read "1 h 15 min" and "20 min".
- Export runs `misa` once with `export --meeting-id {id} --data-dir {dir} --open`, even when pressed twice; a failed export keeps its exit code and last lines.
- No recordings: the page says what fills the list.

Notes (sections/notes.rs:171-262)
- Newest day first, then job; files that are not dates or not `.md` are skipped. A long job name stays in the list.
- No folder means no notes; the newest note opens; a reload keeps the open note; the folder button shows only for plain (unsealed) notes; an empty folder has its own message.

Settings (sections/settings.rs tests)
- Each control sends its kind and value; typed entries are added through Misa.
- Snippets are saved by name and removed as a whole list. Goals show as saved and are sent whole, only when changed.
- App rules send the whole rule with one switch turned; an added app rule starts with everything on; instructions are saved.
- A refused change shows Misa's words until the next read.
- Keep choices that would keep text for a shorter time than media cannot be pressed.
- The API port is shown but cannot be changed. Every setting kind Misa takes can be sent.
- Quit asks Misa to quit. An icon image goes to its own route.
- Without Misa, settings come from config.toml and cannot be changed.
- The four pages show every group exactly once.

AI models (sections/models.rs:380-617)
- Speech choices say which engines are on this Mac and which one is suggested (380).
- A job on Ollama offers the pulled models, and only that job does (386).
- An older Misa without the newer lists (`speech_on_mac`, `suggested_speech`, `ollama_models`) still reads (398).
- Choosing a runner sends its job and clears the model (511); the runner already chosen sends nothing (522).
- Each field shows the saved model (530). A typed model is saved with the chosen runner, and an empty one goes back to the default (537).
- A read after a save keeps a model that is still being typed (548).
- A model is not sent for a job without a chosen runner (562).
- The speech engine goes to its own route (570).
- A refused change shows Misa's words under its row (577). A runner named in job.md is said in the hint (589).
- Without Misa the section says so and offers nothing (605). Every group draws (613).

Agents (sections/agents.rs:727-1007)
- The list shows each agent; Install runs once for every agent (727).
- Remove runs for one agent, only after the confirm (745).
- The token stays hidden until Show; Copy puts it on the clipboard (760).
- A failing list shows its last lines (777).
- A draft goes to a cloud runner only after a confirm that names its service (880); a local runner is sent without a confirm (904); an empty name is refused before anything is sent (918).
- Saved drafts show, and Copy puts the text on the clipboard (931).
- Recent reads show, and a tool switch sends the change (952); no reads yet says so (987); the read log says when Misa is not running (997).

Plugins and jobs (sections/plugins.rs:411-640)
- A job line says its state, tries and age, without its id (411). Ages read in words (630).
- Plugins are listed with their state, and the newest jobs (530).
- The window-controls plugin offers no switch (541).
- A switch sends enable for an off plugin and disable for an on one (550); a switch that waits for a restart says so (562).
- A failed job offers Retry, a queued one Cancel, a finished one nothing (570); a failed chat reply offers no Retry here (578).
- Retry sends the job, and a refusal shows Misa's words on its row (593).
- A filter asks Misa for only those jobs (606).
- Says when Misa is not running (615). An off plugin names the section it hides (622).

Maintenance (sections/health.rs:450-580)
- Timings read in plain units, and a step not run yet says so (450); an older Misa without timings still reads (472).
- Each row is named by a noun and its button by a verb (483).
- Each button runs its fixed arguments and never `--force` (503).
- Clean up and repair run only after the confirm (523), and are hidden while Misa runs (545).
- A failing command shows its last lines (565).
