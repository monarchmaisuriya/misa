# Writing help and text actions: how to add them to Misa

- Date: 2026-12-25 13:44
- Status: checked
- Mode: explore options
- Repos: this repository (Misa, version 0.4.15 in `Cargo.toml:9`)
- Problem: Misa should gain every feature of two macOS writing tools, here called the inline writing helper and the selected-text action bar. Every feature must be changeable in Misa's window.
- Constraints: macOS only. Nothing leaves the Mac unless the reader allows it. No code is copied from either tool (their licences are GPL-3.0 and AGPL-3.0; Misa's is MITNC-1.0); behavior is rebuilt from their public feature lists. Existing features keep working unchanged.
- Answered when: one approach is chosen for where the text code runs, which model writes suggestions, and how add-on actions run.
- Decision it feeds: the build plan for release 0.5.0.

## Options: where the writing code runs and which model writes suggestions

- **Bottom line:** Option A. Run one writing service inside Misa's menu-bar program, and get suggestions from Ollama, the local model server Misa already uses. Confidence: medium. The parts are proven one by one in Misa's code and in vendor documents, but typing speed with a local model was not measured.
- **Where we are:** framing done; 9 sources read; next step is the plan.
- **Need from M:** nothing. The work runs in autonomous mode and takes the recommended option.

### The problem, framed

- **What:** suggestions while typing in any app, fixes for typos, snippets typed by a short trigger, emoji by name, actions on selected text, a search palette of actions, add-on actions, and settings for all of it.
- **Why:** Misa already reads the screen and has local models, but it only helps with text when a popup is opened by a shortcut.
- **Who:** the one person using this Mac.
- **When:** now, as release 0.5.0.
- **Where:** the menu-bar program (`crates/misa-engine`), which already holds the Accessibility permission, plus the window (`crates/misa-window`).
- **Which:** the two tools' public feature lists (Sources 1 and 2).
- **How:** see Options.
- **How much:** about 6,000 new lines (a rough count: about 2,500 for the tested logic, 2,000 for the macOS parts and routes, 1,500 for the window). No money. One new settings file. No change to stored recordings.

### What must be true

- A program can read the focused text field of another app, its cursor position and the cursor's place on screen through the Accessibility API. [verified: Misa's own reader uses `AXBoundsForRange`, `AXSecureTextField`, `AXTextField` and `AXTextArea` in `crates/misa-a11y/src/tree/macos.rs:749-764` and `crates/misa-a11y/src/tree/macos_lines.rs`; the library offers `focused_ui_element`, `attr_value`, `set_attr`, `selected_text_range`, `bounds_for_range` in cidre at revision `8481f3f`, files `ax/ui_element.rs:70,111,144` and `ax/attribute_constants.rs:167,782`]
- A program can take a key before the front app gets it. An event tap is created as "a passive listener or an active filter". [verified: Source 3] Misa today only listens (`run_event_tap` in `crates/misa-a11y/src/platform/macos.rs:731`).
- Which permission an active tap needs is not written in Apple's page. Misa's listening tap needs Input Monitoring (`crates/misa-a11y/src/platform/macos.rs:263`), and Misa already checks both grants (`check_input_monitoring` at `crates/misa-a11y/src/platform/macos.rs:347`, Accessibility through the library's trust check). [unverified: start Misa after install and read whether tap creation succeeded; the service must report a failed tap and both grants in the window instead of failing silently]
- An active tap sits in the path of every key, so it must never wait. macOS switches off a tap whose callback is slow; Misa's listening tap switches itself back on when that happens (`crates/misa-a11y/src/platform/macos.rs:948-953`). [verified: that file] The writing tap follows three rules: its callback only reads shared state and sends a message, it never calls a model or the Accessibility API; it switches itself back on after a timeout and counts the event; and it passes every key through unchanged when the service is off, paused, or the field is a password field.
- Ollama's generate call accepts `raw` ("returns the raw response from the model without any prompt templating") and `suffix` ("for fill-in-the-middle models, text that appears after the user prompt"). [verified: Source 4; installed `ollama version is 0.40.25`]
- macOS checks spelling without a model through `NSSpellChecker` (`checkSpellingOfString_startingAt`, `guessesForWordRange…`, `correctionForWordRange…`). [verified: Source 5; method names read in `objc2-app-kit-0.3.2/src/generated/NSSpellChecker.rs:134-364`]
- Shortcuts can be parsed from text such as `Ctrl+Option+S`. [verified: `impl FromStr for HotKey` in `global-hotkey-0.11.0/src/hotkey.rs:179`]
- Apple Shortcuts run from a command: `shortcuts run <name> --input-path <path> --output-path <path>`. [verified: `shortcuts run --help` on this Mac, macOS 27.2.1]
- How fast a local model answers while typing is unknown. [unverified: type in a scratch document after install and read the time in Misa's statistics]

### What Misa has today

| Feature group | Today | Evidence |
| --- | --- | --- |
| Selected-text popup (search Misa, ask, summarise) | Has, opened by a fixed shortcut | `crates/misa-engine/src/popups.rs:1-78` |
| Snippets picked from a list | Has; no triggers, no placeholders | `crates/misa-engine/src/snippets.rs` |
| Shortcuts | Three fixed key combinations | `crates/misa-engine/src/shortcuts.rs` |
| Rules per app | Recording rules and instructions only | `crates/misa-config/src/user_config.rs:355` |
| Suggestions at the cursor, typo fixes, emoji by name, proofreading, rewrite actions, action bar on selection, action palette, add-on actions, statistics | Missing | [verified: `grep -rln suggest crates --include='*.rs'` finds only model suggestions for the Models page, power and screenshot code, and a database test about search-box suggestions; none reads or writes text at the cursor] |

### Options

| | A: service in the menu-bar program, Ollama for text | B: same service, text model built into Misa | C: actions and snippets only |
| --- | --- | --- | --- |
| How it works | One service reads the focused field, takes keys through an active tap, draws a small panel at the cursor, and asks Ollama to continue the text. Actions that need a model use the runner chosen in the window. | As A, but Misa loads a model file itself through the `llama-cpp-2` package (0.1.161) [verified: `cargo search llama-cpp-2`]. | Extends today's popup with actions, a palette and snippet triggers. Nothing appears while typing. |
| Fit with Misa's code | Uses the permission, the runners and the plugin switch Misa has. No new heavy package. | Adds a C++ build to every compile and a third way to run models. Misa already runs one model inside itself: a small search model through the `ort` package (`crates/misa-meaning/Cargo.toml`), which turns text into numbers and cannot write text. It cannot be reused for suggestions. | Smallest change. |
| What it gives up | Needs Ollama running for suggestions. No model download inside Misa. | Slower builds, larger app, two model systems to keep working. | About half of the asked features. |
| Cost and risk | Large (about 6,000 lines). Typing speed unmeasured. | Larger than A, plus a native build that can break on a compiler update. | Medium. |
| Blast radius and undo | New code behind one plugin switch that is off until turned on; a settings file of its own. Removing it deletes one file. | Same, plus a build dependency. | Small. |
| When it fails | Ollama stopped or model missing: the window says so and suggestions stay off. | Model file missing or too large for memory. | Does not meet the ask. |
| Evidence | strong for each mechanism (code and vendor pages above); weak for typing speed (not measured) | moderate (package exists; not built here) | strong |
| Completeness | 9/10 | 9/10 | 4/10 |

### Dropped approaches

- A separate helper program for the writing service: it would need its own Accessibility grant. [inferred: macOS grants Accessibility per program identity, and the grant today belongs to the menu-bar program]
- Apple's on-device model for rewrite actions: Misa's runners already do the same job, and no Rust interface to it was looked for. [unverified: search Apple's developer pages for a C interface to the on-device model]
- The Dioxus window for the panel at the cursor: the window program's popups take keyboard focus by design (`crates/misa-window/src/pages/popup.rs` closes a popup when it loses focus), so the app being typed in would lose the cursor. [inferred from that file]

### Not built, and why

- Updating itself and an online add-on store: Misa's only outward calls are a runner the reader chose and one download of a pinned search model from `huggingface.co` (`crates/misa-meaning/src/model_files.rs:47`). A store or updater would add an outward call that runs code it fetched. Add-ons are folders on this Mac.
- Importing another tool's data: its file format could not be checked.
- Downloading text models: Ollama already does this; the window lists what Ollama has.

### Flow of the recommended option

```
key pressed in any app
   |
   v
active key tap (menu-bar program) --- decides: pass the key on, or take it (Tab, Esc, a trigger's last letter)
   |
   v
writing logic (plain Rust, tested): field text + settings + rule for this app
   |            |               |
   v            v               v
suggestion   snippet/emoji    typo fix
(Ollama)     (no model)       (macOS spell checker)
   |            |               |
   +-----> panel at the cursor (never takes focus) -----> insert by typing or pasting
```

### Recommendation

RECOMMENDATION: A because it reuses the permission, runners and plugin switch Misa already has, and adds no further way to run models.

### Confidence and gaps

Medium. Not verified: typing speed with a local model; which permission an active tap needs; how right-to-left text looks in the panel. Each is checked after install. A measured delay above about one second per suggestion would change the call toward a smaller default model, not toward another option.

### Sources

1. Inline writing helper, README, read 2026-12-25 through the GitHub API (`repos/mshll/ghostwriter/readme`); GPL-3.0; last push 2026-12-25.
2. Selected-text action bar, README, read 2026-12-25 through the GitHub API (`repos/ganeshmshetty/openclip/readme`); AGPL-3.0; last push 2026-12-25.
3. Apple, "tapCreate(tap:place:options:eventsOfInterest:callback:userInfo:)", https://developer.apple.com/documentation/coregraphics/cgevent/tapcreate(tap:place:options:eventsofinterest:callback:userinfo:) , no version shown; "A constant that specifies whether the new event tap is a passive listener or an active filter."
4. Ollama, "Generate a response", https://docs.ollama.com/api/generate , no version shown, read 2026-12-25.
5. Apple, "NSSpellChecker", https://developer.apple.com/documentation/appkit/nsspellchecker , no version shown.
6. `emojis` 0.9.1, https://docs.rs/emojis/0.9.1/emojis/ : "`get_by_shortcode()` function to lookup emojis by gemoji shortcode".
7. `nucleo-matcher` 0.3.1, https://docs.rs/nucleo-matcher/0.3.1/nucleo_matcher/ : fuzzy `Pattern::match_list` with scores.
8. `global-hotkey` 0.11.0 source in the local package cache, `src/hotkey.rs`.
9. `shortcuts run --help`, run on this Mac (macOS 27.2.1).

## Method

Read both tools' feature lists. Listed what Misa has by reading its code. For each mechanism the features need, read the vendor page and a second source (the installed library's code or a local command). Compared three ways to host it on the same rows. Time box: 20 minutes of reading. No model was prompted and no third-party code was run.

## Independent check

independent; present as is. A fresh reader, given only this file and the rubric files, returned 2 blocking, 2 must-verify and 1 note finding. Each was checked against the cited code and fixed in this file:

- The claim that Misa makes no outward calls was wrong: it downloads one pinned search model (`crates/misa-meaning/src/model_files.rs:47`). Fixed under "Not built, and why" and in Option B's fit row. The recommendation stands, because that model cannot write text.
- The Accessibility names were cited in the wrong file. Fixed to `crates/misa-a11y/src/tree/macos.rs:749-764`.
- The active tap's risks were not named. Added the three tap rules and the Input Monitoring fact under "What must be true".
- Five claims had no tag. Each now carries a tag or was reworded to what the code shows.
- Note: the listening tap lives in `misa-a11y`, which uses the `cidre` package 0.13 from the registry (`crates/misa-a11y/Cargo.toml:52`), while `misa-engine` pins a newer revision. The plan must pick one. The spell checker feature of `objc2-app-kit` is not switched on yet (`crates/misa-engine/Cargo.toml:172`); the plan adds it.

Not checked by the reader: the vendor pages and the two feature lists.
