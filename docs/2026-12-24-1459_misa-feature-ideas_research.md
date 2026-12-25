# Features Misa could take from seven similar tools

- Date: 2026-12-24 14:59
- Status: presented
- Mode: find out
- Repos: misa   Folders: README.md, crates/misa-config, crates/misa-engine, crates/misa-a11y
- Question / problem: Which features from Open Skydive, OpenBot, OpenClip, the voice-agent project, Ghostwriter, hi harness and Handy could Misa add, and which fit it?
- Constraints: macOS on Apple silicon only; recorded data stays on the Mac and encrypted; the local API is text only and listens on 127.0.0.1; no existing feature or ability may change.
- Answered when: every feature these tools advertise is listed once, marked new, partly in Misa, or already in Misa, with a rough size and the Misa parts it would touch.
- Decision it feeds: which features to plan next.   For: Misa's owner.   Out of scope: running or testing any of the seven tools; their pricing and business plans.

## Research: Which features from the seven tools could Misa add?

- **Bottom line:** Misa could add 21 features from these tools. Three fit best because they reuse parts Misa already has: push-to-talk dictation using Misa's local Whisper, a summary job that runs when a call ends, and a log of what agents read. Memory notes built from the recordings would add the most, but they are large and mostly new work. Confidence: medium. It rests on each tool's own README or site, and none of the tools was run.
- **Where we are:** one pass over the seven sources plus Misa's README and code; about 20 minutes.
- **Need from M:** pick which features to plan.

### What I found

**What each tool is**

- Open Skydive is a planned macOS agent you guide by voice or text. It has no app yet: "There's no desktop app to install yet" [verified: [opendive.ai](https://opendive.ai), primary, project site].
- OpenBot is a team AI workspace. You bring your own models and agents, and it adds tool permissions, approvals and an audit trail [verified: [open.bot](https://open.bot/), primary, vendor site].
- OpenClip is a macOS popup that offers actions on selected text: transforms, scripts, AI, and a search palette (⌥⌘C). Users add extensions as folders [verified: [openclip README](https://github.com/ganeshmshetty/openclip), primary].
- The voice-agent project is a voice and screen agent. It has push-to-talk, four modes (Dry-run, Background, Drive, Guide), per-app notes, an MCP server, local Whisper and spoken replies [verified: its README (link in THIRD_PARTY_LICENSES.md), primary, v0.3.0 of 17 Dec 2026].
- Ghostwriter is autocomplete that works in every app, run by a local model. It adds snippets, proofreading, rules per app, and a database encrypted with SQLCipher [verified: [ghostwriter README](https://github.com/mshll/ghostwriter), primary].
- hi harness wraps an agent CLI with long-running goals, memory kept between chats, event triggers, and gated notifications [verified: [hi-harness README](https://github.com/hi-harness/hi-harness), primary, v1.2.0].
- Handy is push-to-talk speech-to-text into any text box, run on the Mac [verified: [handy.computer](https://handy.computer/), primary, v0.10.3].

**What Misa already does that these tools sell**

- **MCP server for agents:** `misa mcp` serves search, timeline and get_note. The voice-agent project and OpenBot lead with the same thing [verified: README.md, Commands table].
- **Local speech-to-text:** Misa runs Whisper large-v3-turbo on the Mac. Handy and the voice-agent project (`--stt whisper-local`) sell the same [verified: crates/misa-config/src/recording.rs:51; README.md, "Speech is transcribed on your Mac"].
- **Encryption with the key in the keychain:** Misa encrypts the database with a keychain key. Ghostwriter does the same with SQLCipher [verified: README.md, Privacy and v1 limits].
- **Skipping apps and private windows:** `excluded_apps` exists [verified: crates/misa-config/src/user_config.rs:159]. Misa also skips private browser windows; Ghostwriter skips the same kinds of windows [verified: README.md, "Some windows are skipped"].
- **Choice of runner and model:** Claude, Codex, OpenCode and Ollama, set on the Models page [verified: README.md, Timeline window table].
- **A doctor command:** like that project's `doctor` command [verified: README.md, Commands table].

**What Misa does not have (checked in code)**

- **No macOS notifications.** No `UNUserNotification` or `NSUserNotification` call in any crate [verified: grep over crates/*.rs, 0 files].
- **No global hotkey.** There is no `RegisterEventHotKey` call [verified: grep, 0 files]. One event tap exists, but it is in the activity recorder and the accessibility crate [verified: crates/misa-engine/src/ui_recorder.rs, crates/misa-a11y/src/platform/macos.rs].
- **No selected-text reading** (`AXSelectedText`) and **no audit log** of agent reads [verified: grep, 0 files each]. Chat does save each tool call into its chat file [verified: `note_tool_use`, crates/misa-engine/src/chat.rs:765], but reads made through `misa mcp` or the skill's `misa search` leave no record.

### Side by side

| # | Feature | Seen in | In Misa? | Size | Misa parts it touches |
| --- | --- | --- | --- | --- | --- |
| 1 | Push-to-talk dictation into any text field, using the local Whisper model | Handy, the voice-agent project | new | medium | misa-audio Whisper, new global hotkey, paste through accessibility |
| 2 | Talk to Misa's Chat by voice | the voice-agent project, Open Skydive | new | small after 1 | misa-window Chat page, misa-audio |
| 3 | Spoken replies, off by default, voice made on the Mac | the voice-agent project | new | small | Chat page |
| 4 | Popup on selected text: "search Misa for this", "ask Misa", summarize | OpenClip, Ghostwriter | new | medium | misa-a11y, new popup window, local API |
| 5 | Run a job when a call ends (call summary, action items) | hi harness (edits to linked documents can trigger a follow-up; a narrower trigger) | partly: jobs run on a schedule only | medium | misa-jobs, call detection in misa-engine |
| 6 | macOS notifications for follow-ups, held during calls and quiet hours, never repeated | hi harness | new | medium | new notifier, call state from misa-engine |
| 7 | Goals that last across chats, with their own tasks and progress | hi harness | new | large | misa-engine chat, misa-jobs |
| 8 | Memory notes built from recordings (people, projects, decisions), each quote checked against its source, editable | hi harness | new | large | misa-jobs, notes, search |
| 9 | Log of every agent read: tool, time, query, which program | OpenBot, the voice-agent project | partly: Chat saves its own tool calls | small | local API handlers (the one path `misa mcp`, `misa search` and Chat all use) |
| 10 | Choose which tools each agent or chat may use | OpenBot | partly: plugins turn on and off for everyone | small | plugin host, mcp_server.rs |
| 11 | Ask before data goes to a cloud model | OpenBot, the voice-agent project | partly: Chat asks before a cloud runner | small | runners in misa-jobs |
| 12 | Rules per app: record or not, capture mode, audio | Ghostwriter, the voice-agent project | partly: `excluded_apps` only | small | misa-config, capture loop |
| 13 | Instructions per app for notes and chat | the voice-agent project, Ghostwriter | new | small | misa-config, note and chat prompts |
| 14 | Use a model already downloaded elsewhere (Hugging Face cache, Ollama) instead of downloading again | Ghostwriter, the voice-agent project | new | small | model download in misa-audio and search |
| 15 | Suggest a model to fit the Mac's memory | Ghostwriter | partly: Models page shows choices | small | Models page |
| 16 | A faster speech model to choose (Parakeet) | the voice-agent project | new | medium | misa-audio |
| 17 | Snippets with placeholders | Ghostwriter | new | medium | needs 1 or 4 first |
| 18 | Guide mode: points at the screen to answer "how do I", never clicks | the voice-agent project | new | large | new overlay window |
| 19 | Setup walk-through with permissions and a dry run | the voice-agent project, Ghostwriter | unverified | small | window |
| 20 | Timing log per action, with a replay table | the voice-agent project | new | small | logs |
| 21 | Turn a recorded task into a reusable skill | OpenBot | new | large | skills, recordings |

### What this means for our code

- **Items 1 and 2:** they reuse the speech path that already transcribes calls [verified: crates/misa-audio/src/transcription/stt.rs]. Both need two new parts, a global hotkey and a way to type text into the front app.
- **Items 5 and 6:** they reuse the job queue [verified: crates/misa-jobs] and call detection [verified: crates/misa-engine/src/meeting_detector.rs]. Item 6 adds a notifier, which Misa does not have yet [verified: grep above].
- **Item 9:** agent reads come by three paths: Chat's `run_tool` [verified: crates/misa-engine/src/chat.rs:925], `misa mcp` [verified: crates/misa-engine/src/mcp_server.rs:9], and the skill's `misa search` [verified: crates/misa-engine/src/cli/search.rs:15]. All three call the local API, so one log at the API's search and timeline handlers would cover them [unverified: trace every caller of those handlers before planning].
- **Item 4:** it needs to read the selected text, which Misa does not do today [verified: grep above]. Showing selected text to a model is new data leaving the app, so it needs its own privacy rule.

### Confidence and gaps

| Claim | Tag | Strength | Tier | What would raise it |
| --- | --- | --- | --- | --- |
| Each tool has the features listed | verified from its own docs | moderate: vendor-written | primary | run each tool in a sandbox |
| Sizes (small, medium, large) | inferred from Misa's code layout | weak | n/a | a plan per feature |
| Items 1, 5, 9 reuse existing Misa parts | verified paths above | strong | code | n/a |
| Misa has a setup walk-through (item 19) | unverified | n/a | n/a | open the window on a fresh `~/.misa` |

- Open Skydive has no app, so its features are ideas, not shipped work [verified: opendive.ai FAQ].
- The the voice-agent project, Ghostwriter and hi harness READMEs were long, and only their first 30,000, 7,500 and 6,000 characters were read. Features listed after those points are not covered.

### Answers ruled out

- **An agent that clicks and types for you (the voice-agent project Drive and Background modes, Open Skydive):** this turns Misa from a recorder into a program that acts, which changes what Misa may do. It needs its own decision first.
- **Phone and web access (OpenBot, hi harness):** it conflicts with the local API listening on 127.0.0.1 only [verified: README.md, Privacy and v1 limits].
- **Team governance: SSO, SCIM, spending limits (OpenBot):** Misa has one user.
- **Autocomplete everywhere and proofreading (Ghostwriter):** each needs its own 1 to 6 GB model and runs on every keystroke. It is a separate product, unrelated to recording.
- **Windows and Linux builds (the voice-agent project, hi harness):** the target is macOS only.

### Sources

- Open Skydive, https://opendive.ai, fetched 2026-12-24. "There's no desktop app to install yet."
- OpenBot, https://open.bot/, fetched 2026-12-24. "Decide what your team's AI coworkers can do on their own, what needs approval."
- OpenClip README, https://github.com/ganeshmshetty/openclip, fetched 2026-12-24. "Select text in any app, and OpenClip pops up with contextual actions."
- The voice-agent project README v0.3.0, link in THIRD_PARTY_LICENSES.md, 17 Dec 2026. "Per-app notes are instructions the model follows in one app only."
- Ghostwriter README, https://github.com/mshll/ghostwriter, fetched 2026-12-24. "encrypted with AES-256 (SQLCipher). The key is a random one in your login keychain."
- hi harness README v1.2.0, https://github.com/hi-harness/hi-harness, fetched 2026-12-24. "It can notify you now, defer the reminder, keep the update in the app, or suppress it."
- Handy v0.10.3, https://handy.computer/, fetched 2026-12-24. "Transcribe what you say and put it into a text box."
- Misa README.md and crates/ in this repo at commit 98dd935.

## Method

- **Known going in:** Misa's features, from README.md and code at 98dd935.
- **Unknown going in:** what each tool offers.
- **Searched:** the seven URLs given, fetched as text, plus greps over `crates/` for notification, hotkey, selected-text and audit-log calls.
- **Sources:** each tool's own site or README. The minimum for this session mode is 5 credible sources with 1 primary; 7 primary sources were used. All of them are written by the projects themselves, so the feature claims are self-reported.
- **Time-box:** one pass over the sources.
- **No code was run.**

## Independent check

Result: present as is, 1 applied not re-checked.

- Verdicts: question and decision fit pass; method pass; source quality pass (all sources self-written, stated); coverage pass; claim traceability violation (minor); evidence handling violation; analysis pass; codebase fit violation; uncertainty pass; proportionality pass; reproducibility pass; first-pass reading pass.
- must-verify: item 9 was marked new and said to need two log lines. Chat already saves its tool calls, and the skill's `misa search` bypasses both places. Response: fix. Item 9 is now "partly", with one log at the local API. Applied, not re-checked.
- note: the Whisper model name was cited to the README, which does not name it. Response: fix, cited to recording.rs:51.
- note: item 5's hi harness trigger is narrower than "event triggers". Response: fix, reworded.
- note: memory notes were in the top picks "because they reuse parts" but are large and new. Response: fix, moved out of the top picks.
