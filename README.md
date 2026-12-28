<img src="app/icon.png" alt="Misa icon" width="128" height="128">

# Misa

Misa is a local memory of your screen and your calls, for macOS. It saves the text on your screen and the words spoken in your calls, on your own Mac. Coding agents such as Claude Code, Codex and OpenCode can then search that memory: "what was the error in the terminal an hour ago?", "what did we decide in the 3 pm call?".

Recording stays local. Cloud notes, writing, speech and Desktop Assist can send the inputs you select to external providers. See [Desktop Assist](#desktop-assist) and [Notes jobs](#notes-jobs).

## What Misa records, and when

- **Screen, only while you are active.** Misa takes a screenshot and reads the screen text only when you used the keyboard or mouse in the last 60 seconds. When you step away, it stops, even if the screen keeps changing (a video, a scrolling log).
- **Two capture modes.** `changes` (the default) captures when something changes: you switch apps, click, pause typing, scroll, copy, or the screen changes. `continuous` captures every few seconds while you are active.
- **Automatic audio capture during calls.** Misa records and transcribes your microphone and the sound your Mac plays only while it detects a call (for example Zoom, Teams, Meet, Slack, FaceTime). Outside calls, dictation audio is saved only if you enable dictation history or import a file. On macOS 14.4 and later, while another app uses the microphone, Misa keeps the last 30 seconds of microphone sound in memory, so the first seconds of a call are kept once the call is confirmed. If no call follows, that sound is dropped without being written to disk. macOS shows its orange microphone dot for Misa while it does this.
- **Secrets are redacted.** Before text is saved, Misa replaces passwords, API keys, tokens and similar secrets with a placeholder. When it finds a secret in a screen's text, it does not save that screenshot at all; it keeps only the redacted text.
- **Some windows are skipped.** Password managers (1Password, Bitwarden, Keychain Access, Passwords, Dashlane, LastPass, KeePassXC) are skipped, and so are private browser windows, including one that is only visible beside the window you are using. Misa recognises a private window by the marker the browser puts in its accessibility title. If a browser does not answer, or Misa lacks the Accessibility permission, all of that browser's windows are left out of the screenshot. While a private window is in front, Misa also ignores typing, clicks and copied text, and stores only the browser's name. This was tried with Chrome and Safari on an English Mac; other browsers and languages are matched from a list of known markers. macOS may ask once whether Misa may control your browser; Misa uses that only as a second check for private windows. You can add more apps (see [Configuration](#configuration)).
- **Search by meaning runs on your Mac.** A small model (Granite Embedding 97M Multilingual) turns recorded text into numbers, so that "the chat about pricing" finds a call that said "how much should we charge", in English, in Hindi and across the two. Misa downloads the model once (415 MB) from Hugging Face; the request carries no recorded data. The model runs in a helper process, so Activity Monitor shows a second `misa` while it works. Set `search_by_meaning = false` to turn this off and download nothing (see [Configuration](#configuration)).
- **Call speech is transcribed on your Mac** with the Whisper speech model. Shortcut dictation also runs locally, with optional external text editing described below. Misa downloads the model (about 874 MB) from Hugging Face the first time it needs it. Calls are written in English by default, whatever language is spoken. **The model was not made to translate:** other languages come out as rough English that can lose or change the meaning. To get the words as they were said, choose "The language spoken" for "Write calls in" in Settings > Calls and voice. If you mix languages in a call, also name them with `spoken_languages` (see [Configuration](#configuration)): Misa then picks one of them for every 3 to 6 seconds of speech.

## Requirements

- macOS 13 or newer on Apple Silicon (M1 or later).
- To package the app, use a Swift compiler with the macOS 26 SDK or newer. The streaming recognizers require macOS 26 or later at runtime.
- Rust 1.100.1 or newer, to build. `rust-toolchain.toml` pins 1.100.1, and rustup installs it for you.
- ffmpeg, installed separately: `brew install ffmpeg`. Misa runs it as a separate program and does not ship it. Misa never downloads ffmpeg. It looks next to itself, on PATH, then in `/opt/homebrew/bin` and `/usr/local/bin`; if none has both `ffmpeg` and `ffprobe`, recording of video fails and `misa doctor` says so.
- Network access during the first build: the build downloads ONNX Runtime 1.22.0 (a library that runs the speech models). To build offline, unpack the ONNX Runtime package for `aarch64-apple-darwin` and set `ORT_LIB_LOCATION` to its `lib` folder.

## Build and install

1. Build the binaries:

   ```sh
   cargo build --release
   ```

   They are `target/release/misa` and `target/release/misa-timeline` (the window).

2. Create the signing identity once (see [Signing identity](#signing-identity) below). macOS ties permissions to the app's signature. A stable signature means you grant permissions once, and they survive rebuilds.

3. Build the app bundle:

   ```sh
   app/build-bundle.sh
   ```

   This writes `target/release/Misa.app`, signed with the "misa local signing" identity. Options: `--binary <path>` and `--window-binary <path>` use other binaries, `--out <folder>` writes the bundle elsewhere, and `--adhoc` signs without the identity (macOS then asks for permissions again after each rebuild). Set `MISA_SIGNING_IDENTITY` to use a certificate with another name.

4. Move `Misa.app` to `/Applications` and open it. Misa appears in the menu bar. Opened with no arguments, it runs `misa record --menu-bar`.

The first time `codesign` uses the identity, macOS asks for your login keychain password. Choose **Always Allow**, so later builds do not ask again.

### Signing identity

`app/build-bundle.sh` looks for a code-signing identity named "misa local signing" in your keychain. Create a self-signed one like this. Use `/usr/bin/openssl`, the copy that ships with macOS. A PKCS12 file made by Homebrew's OpenSSL 3 or 4 uses a newer encryption that `security import` cannot read.

```sh
cd "$(mktemp -d)"
/usr/bin/openssl req -x509 -newkey rsa:2048 -nodes -days 3650 \
  -keyout key.pem -out cert.pem -subj "/CN=misa local signing" \
  -addext "keyUsage=critical,digitalSignature" \
  -addext "extendedKeyUsage=critical,codeSigning"
/usr/bin/openssl pkcs12 -export -inkey key.pem -in cert.pem \
  -name "misa local signing" -out misa.p12 -passout pass:misa
security import misa.p12 -k ~/Library/Keychains/login.keychain-db \
  -P misa -T /usr/bin/codesign
rm key.pem misa.p12
```

Then check that the build script can see it:

```sh
security find-identity -p codesigning
```

The list must contain "misa local signing". It shows as not trusted (CSSMERR_TP_NOT_TRUSTED), which is expected for a self-signed certificate. The first `app/build-bundle.sh` run asks for your login password: enter it and choose Always Allow. If codesign then refuses the identity, mark the certificate as trusted for code signing and run the script again:

```sh
security add-trusted-cert -p codeSign -k ~/Library/Keychains/login.keychain-db cert.pem
```

## Permissions

macOS asks for these the first time Misa needs them. You can also grant them in System Settings > Privacy & Security.

| Permission | Why Misa needs it |
| --- | --- |
| Screen Recording | To take screenshots, and to capture the sound your Mac plays during a call. |
| Microphone | To record your side of a call. |
| Accessibility (named "Device Control and Data Access" on macOS 27.2) | To read screen text directly from apps (faster and more exact than reading pixels), to notice that you are active, to press Cmd-V for dictation, and for writing help: to read the text field you type in and to type into it. |
| Input Monitoring | To notice keyboard and mouse use, and for writing help's keys. Without it, Misa thinks you are away and stops capturing the screen 60 seconds after it starts. Allowing Accessibility can be enough: Misa may then work without appearing in the Input Monitoring list. |

Stop in the menu pauses ordinary recording. End a separate Desktop Assist session with Stop on its own bar. Ordinary recording includes screenshots, call audio, clicks, window changes and new calls. The same item then reads Start. Stopping during a call ends that call; if it is still going when you choose Start, Misa detects it again.

After you allow a permission, Misa closes and opens itself again within a few seconds, because a permission works only in a newly started app. While stopped, it waits until you choose Start. If you started Misa from a terminal, the menu asks you to quit and reopen it.

`misa doctor` shows which permissions are missing.

## The window

The menu bar menu shows what Misa is doing, then Stop or Start, then "Open Chat", "Open Timeline", "Open Notes" and "Settings...", then "Quit Misa". "Quit Misa" also asks the Dock window and popups from this installation to close. Closing a window by itself leaves the recorder running. Each of the four opens Misa's window on that page; the app in the Dock is named Misa. Opened any other way, the window starts on Chat. Every setting is changed in the window, under Settings.

The sidebar lists the five pages you use every day, then Settings, then your saved chats. Cmd+1 to Cmd+5 open the pages, and Cmd+\\ collapses the sidebar to icons:

| Page | What it holds |
| --- | --- |
| Chat | Conversations with Misa, saved in `~/.misa/chats/`. The **+** button at the top of the sidebar starts a new chat, and the **Chats** group lists the saved ones |
| Timeline | One day: every screen and call in a list, the picture or the call's words beside it, and a strip of the whole day below. Play shows the screens one after another and plays the sound of a call. Search and Ask are here |
| Calls | Past calls, their words, and export to MP4 |
| Notes | Daily notes, newest first |
| Goals | Individual goals, tasks, progress, conversations and check-ins |

Everything else is under **Settings** (Cmd+,). While a settings page is open, the sidebar lists the settings pages in groups. Search finds a page by its name or by the settings on it. Back, Cmd+1 to Cmd+5, or Escape in the empty search box returns to the daily pages. Everything the menu and the `misa` commands do can be done from these pages:

| Settings page | What it holds |
| --- | --- |
| Recording | Capture mode, how long to keep media and text, privacy, apps never recorded, and rules per app |
| Calls and voice | Call detection and transcript language, dictation and spoken replies, notifications |
| Notes and memory | Daily notes, memory notes and goals, the selected-text popup and snippets |
| App | Menu bar icons, start at login, and the Misa data folder |
| Suggestions | Writing help on or off, a practice field, the suggestion model, length and look, battery and pause. Wait times are under Advanced |
| Typing aids | Typo fixes, emoji by name and snippet triggers |
| Selected text | The action bar, actions and add-ons |
| Writing keys | Every writing help key |
| Writing apps | Where writing help works, private windows, context, what Misa learned and the counts |
| AI models | The runner and model for daily notes, Ask and chat; the speech-to-text model; the search-by-meaning model (shown, not changeable). Speech models already downloaded are marked "on this Mac", the one that fits this Mac is marked "suggested", and Ollama's installed models are offered as choices |
| Agents | Install or remove agent skills, the API token, the agent read log, and skill drafts |
| Plugins and jobs | Turn each plugin on or off, and see background jobs, with Retry or Cancel |
| Maintenance | Status, timings, doctor, database check, backup, unlock, cleanup and repair |
| About | What Misa does, the installed version, the author and the source code link |

Hover over an icon without a visible label to see its name. The writing toolbar shows these hints while your editor keeps focus.

The sidebar footer shows whether Misa is recording, with a Start or Stop button, or Open Misa when Misa is not running. The window follows the Mac's light or dark appearance.

The first time the window opens it shows **Get started**: the suggested speech model with a Use button, a link to AI models, and a Done button. It comes back at each launch until Done is pressed, which writes `~/.misa/setup-done`. It changes nothing about recording.

The Maintenance page's **Timings** group shows the average time to read text from a screen, write to the database, take the first picture, and turn speech into text (averaged since Misa started), plus how many audio segments wait to be transcribed. The window reads them from `GET /control/timings`.

**Chat** lets you talk to Misa the way an agent does through its MCP tools: the model can search your moments, read the timeline and open notes, and shows which tools it used. Chat uses the runner and model set for it on the Models page, or Ask's when none is set. Each chat is a file in `~/.misa/chats/`, readable only by you. Enter sends, Shift+Enter starts a new line, and "Ask again" retries a question that went unanswered. A cloud runner asks once per window before any text leaves the Mac.

**Ask** (Cmd Enter, or the Ask button in the search box) sends your question and the text of up to 20 matching moments to the notes runner set in Settings, and shows its answer above those moments. With Ollama it uses the model of the daily note job. With Claude, Codex or OpenCode the text leaves this Mac, so the window says which company gets it, and pressing Ask again sends it. That yes lasts until the window closes. Ask sends recorded text as it was recorded, which can include anything typed on screen.

| Key | What it does |
| --- | --- |
| Left, Right, Up, Down | Go to the moment before or after |
| Space | Play or pause |
| Cmd F | Search. Results come from every day |
| Escape | Leave the search |
| Cmd [, Cmd ], Cmd T | Day before, day after, today |
| Cmd L | Show or hide the list |
| Cmd 1 to Cmd 4 | Open Chat, Timeline, Calls or Notes |
| Cmd , | Open Settings |
| Cmd K | Open Timeline with the cursor in the search box |
| Cmd Enter | Ask |
| Cmd W, Cmd Q | Close the window |

- The window is a separate program. It reads the recordings itself, and makes every change through Misa or the `misa` command, so the menu and the window never disagree. Closing it, or a crash in it, does not stop a recording.
- Its controls use their own token, `~/.misa/control-token`, which agents never get. A program holding the agent token cannot change settings or ask.
- It works while Misa is not running, except for search, Ask and changing settings.
- Misa never takes a screenshot of it, so old screens are not recorded again.
- **Replay has no sound while a call is being recorded**, or while another app uses the microphone, so a replay never ends up in another call's recording. The player shows "Sound off during a call", and the day keeps playing without sound.

## Desktop Assist

Choose **Desktop Assist** from Misa’s menu or use Shift Command Space. Try “scroll down” or “chart” in Practice. Practice uses synthetic steps without screen access, accounts or control. Hold Control Space for a local voice draft and review it before submitting. If the system uses Control Space, try Control Shift Space. Choose other keys in Assist settings if necessary.

Use **List windows** to select one visible window on one display. Screen sharing requires macOS 14 or later and Screen Recording access. The command box is separate from ordinary Chat and Goals. Opening it does not authorize any action.

| Mode | Behavior |
|---|---|
| Dry-run | Preview a proposed action without sending input. |
| Guide | Show a pointer or drawings without moving the physical cursor. Live always uses Guide. |
| Background | Use supported accessibility controls in the chosen window without moving the cursor or changing focus. |
| Drive | Require a visible, frontmost target and a supported accessibility control. |

Real actions require Accessibility and Input Monitoring. Only clicks, single-line typing and scrolling are supported. Check the proposed target and use the native confirmation control for clicks and typing. An expired or cancelled proposal cannot run. Enter passwords manually. Manual input interrupts acting sessions. Use the visible **Stop** to end a session. With the Assist popup focused, press Escape twice within one second. Keep Stop visible. If the recorder loses sight of it for half a second, it blocks further work. Stop cannot undo completed actions. Start a new supervised turn to act after Live.

**Sharing.** Each cloud session needs a separate review of the recipient, instructions, tool results and any selected window images or microphone audio. Check the whole window first. Images can contain private text or secrets. Live can send repeated still images and microphone audio while active. Provider keys are separate from ordinary Misa configuration. A subscription sign-in does not set up these API keys. Charges and provider retention may apply. With OpenRouter, both OpenRouter and the pinned model provider receive inputs. For local model processing, select an installed local Ollama model. Practice works without a model.

**Setup.** Unlock encrypted storage before using a provider. For local tasks, run Ollama with a downloaded model that supports images if you share a window. Voice drafts require microphone access and a local speech model. Enter separate API keys for regular and Live providers. Check your account limits and prices before starting.

**Live.** Choose Gemini Live or OpenAI Live for voice guidance. You can share one selected window and play spoken replies. Gemini can generate billable audio even with playback off. Under [Google’s unpaid service terms](https://aistudio.google.com/docs/terms), human reviewers may read inputs. Keep sensitive information out of shared content.

With a shared window, a completed reply can show one pointer or drawing. Misa drops late marks after the next image, even if the window looks unchanged. A local warning appears after 15 seconds without a reply to a typed task or detected end of speech. The warning sends no extra request.

The app limits sessions to 15 minutes. Connections may end sooner. Long sessions may lose earlier context. A reconnect can resend the original typed request with fresh input. It does not replay old recordings or actions. Repeat a voice-only request after reconnecting.

**History.** The recorder keeps up to 200 encrypted session summaries under `data/assist` inside your Misa folder. History replay is a preview. A saved routine contains reusable labeled steps for one application. Review the target again before running it. Steps that require saved typing or lack an unambiguous control cannot be saved. Changing the target or losing permissions can stop a run.

Saving raw media starts off separately for each session. Optional audio and window recordings share a limit of seven days and 2,000,000,000 encrypted bytes. Older media can expire sooner. Exports leave the archive unencrypted and may reveal sensitive text even without pictures or audio. Clear optional recordings before downgrading to a build without this retention policy. Explicit database decryption also decrypts the recorded files. Assist credentials remain sealed separately in `assist-keys.json`. Keep the matching recovery code.

## Dictation

Choose Settings > App > Shortcuts and click Try dictation. Hold Ctrl Option D (or your saved shortcut), speak, and let go. Misa recognizes speech on this Mac and types the result into the app in front.

- To type, Misa puts the text on the clipboard, presses Cmd-V, and half a second later puts back what the clipboard held, unless something else changed it meanwhile.
- Allow Accessibility in System Settings and focus a text field before pressing the shortcut.
- Hold records until release. Toggle records until the next press. Auto does both. In Auto, a tap shorter than the hold threshold starts a hands-free recording. The default threshold is 0.3 seconds.
- Click Cancel to discard. Escape also cancels when writing help is listening for keys. Shortcut dictation finishes at 30 minutes. Misa processes long speech in segments or continuously, depending on the engine. If input fails, the popup tells you when you can recover partial text with Copy Last Dictation.
- The shortcut checks the focused field and selection before pasting. For recovery, Copy Last Dictation in the menu bar keeps the last completed shortcut transcript in memory until the next dictation or quit. Chat and cancelled clips are excluded.
- Before returning to version 0.7.5, choose Hold in Dictation mode. This removes the new setting older versions cannot read.
- If macOS or another app already uses the shortcut, Misa cannot take it: Settings shows which one owns it beside the shortcut, and you can record another key there.
- The mic button in Chat uses the same recorder: click to start, click again to put the words in the message box. It calls `POST /control/voice/start` and `POST /control/voice/stop` with the window's control token.
- If shortcut dictation fails, Misa displays an error popup.

### Dictation settings

Open **Settings > AI models > Dictation** to see every dictation engine. Select one, download the model or language if needed, then choose **Save dictation model**. Settings > Calls and voice has the same selection. The Chat microphone, dictation shortcut and imported files use it. Calls keep using the model in the Speech group.

Under Try dictation, open **Speech model, microphone and text settings**. Choose an input and channel, panel position, sounds and whether to paste or copy. Text options include English translation, custom words, replacements, English filler removal and an optional trailing space. The preferences, including custom words and instructions, are stored in a private plaintext file named `dictation.json`. Keep secrets out of them.

- **Whisper** is the default. It loads during recording. Selecting one spoken language skips detection. The optional preview recognizes a rolling excerpt after two seconds. Long recordings split near pauses. Automatic speech detection checks quiet audio for voice before decoding. Choose Check every recording to check all levels, or Off to let the model decide.
- **Apple Speech** and **Apple Dictation** process audio continuously on macOS 26 and later. Choose a language tag, use **Check language**, then **Download language** if needed. Enable **Preview recent speech while recording** to see partial text. Save dictation settings. For translation, use Whisper.
- **Parakeet Unified** streams English. **Parakeet TDT v2** handles English and **Parakeet TDT v3** supports 25 European languages. These two process segments. **Nemotron** streams speech locally. **Canary and Cohere** recognize segments. Select the engine and download its model before use. Misa checks the downloaded file before loading it.
- **Microphone reuse** keeps the input open for up to 30 seconds between dictations. The microphone indicator stays on. Misa discards idle audio. **AirPods mode** plays silence on the paired Bluetooth headset during dictation and can interrupt phone audio. Both options start off.
- **Recording sounds** lets you select the feedback device and volume. You can mute the default output during recording or use another microphone when the laptop lid is closed. Mute needs a device that supports it. If both the app and its helper are forcibly terminated, check the output mute setting.
- **Vocabulary and rewriting** defaults to local Ollama with no model selected. A blank Ollama model skips rewriting. Apple Intelligence uses the on-device system model on supported Macs. For an external provider, choose the service and model, save its key in Keychain, enable sharing, then save settings. Save named prompts for reuse. Set a separate rewrite shortcut to edit only those recordings. Without one, external editing sends each completed shortcut transcript and instructions to that provider. For custom servers use an OpenAI-compatible HTTPS base address. HTTP is restricted to keyless numeric loopback addresses. Focus Model name to query the permitted server automatically. Use Find models to refresh or enter the name manually. Fees may apply. Audio stays local. Uncheck sharing and save to stop sending text. A failed rewrite leaves the original available through Copy Last Dictation.
- Select Whisper and save before returning to 0.7.9. That version cannot read the new Parakeet TDT identifiers. For 0.7.8, move newer dictation preferences aside.
- In **AI models**, compare the available Whisper models, download or cancel, and rescan. Restart Misa after switching the selected speech model. Smaller models trade accuracy for speed.

### Dictation history

Choose **Save dictations** to keep shortcut audio and transcripts on this Mac. Successful rewrites keep the original text, final text and prompt together. Retrying transcription replaces the result and clears the previous rewrite. History starts off. Turning it off stops new saves and keeps earlier entries. Chat dictation stays out of this archive. History uses the same file encryption as the recorder.

Search the transcript, play a recording, mark a favorite, copy, retry transcription or export a new text or WAV file. Exports are unencrypted. Import accepts local audio and video up to 30 minutes using FFmpeg. Cleanup runs on history access and changes. Favorites and imports are exempt from automatic removal. Removing a favorite can make it eligible for immediate cleanup.

## Selected text and snippets

Select text in any app and press Ctrl Option S. Misa copies the selection (Cmd-C, then puts your clipboard back) and opens a small popup with three actions:

- **Search** lists the 5 moments that best match the start of the text.
- **Ask** sends your question with the text (at most its first 4,000 characters) to the notes runner, the same way Chat does. Leave the question empty to get a short summary. A cloud runner asks for a yes first, once per popup.
- The popup closes on Escape or when another app comes forward.

Press Ctrl Option V to pick a saved snippet: type to filter, use the arrow keys and Enter, or click. Misa pastes it into the app in front with the same clipboard steps as dictation.

- Add, change and remove snippets in Settings, Notes and memory, under "Snippets". At most 200 snippets; names up to 60 characters, text up to 10,000.
- Snippets live in `~/.misa/snippets.json`, encrypted like notes.
- The selection stays only in Misa's memory, for at most 60 seconds, and is handed to the popup once.
- Copying the selection and pasting both need Accessibility.
- The popup reads and writes only through Misa's local API with the control token: `GET /control/selection`, `GET` and `PUT /control/snippets`, `POST /control/snippets/paste`.
- Known limit: while the popup is open, the menu's "Open" items may bring the popup forward instead of the main window. Close the popup first.

## Writing help

Writing help is off until you switch it on in the window, in Settings, Suggestions. Every option below has a control on one of the five pages under Writing, and every key can be changed in Writing keys.

**While you type, in any app**

| What | How it works | Default keys |
| --- | --- | --- |
| Suggestions | After a short pause (150 ms unless changed), a local Ollama model proposes the next words, at most 12. They continue your line in the field's own font and colour, when the app reports them. Only whole words that fit are shown, and the accept keys type only those. A one-line field gets one line. Search, find and address fields, and a field with a single word, get none until you press Suggest now. With the Inline style the same goes for a cursor whose place the app does not report, and one with text after it on the line. | Tab takes one word, the key above Tab takes all, Option+Tab types a real Tab, Escape hides it |
| Suggest now, longer draft | Ask at once, or ask for a draft of up to 80 words. | Control+`, Option+` |
| Spelling fixes | When you finish a word that macOS marks as misspelt, a card shows the fix. Names Misa has learned and words on your ignore list are left alone. "Fix without asking" applies fixes at once. | Tab applies, Escape keeps your word |
| Emoji | Type `:` and a name, for example `:smile`. The best match shows at the cursor; ones you used recently come first. | Tab inserts |
| Snippet triggers | Give a snippet a trigger such as `;addr`. Typing it replaces it with the snippet. `{date}`, `{time}`, `{clipboard}`, `{cursor}` and `{ai: instruction}` are filled in. | none |
| Proofread | Fixes the grammar of the selected text, or of the whole field when nothing is selected, and shows what changed. Press again within 30 seconds to undo. | Option+Command+`, or the right Command key tapped alone when that option is on |
| Switch suggestions on or off | For all apps. | Control+Option+` |
| Pause in this app | For 15 minutes. | Control+Option+Command+` |

**On selected text**

- **Action bar.** When "show on selection" is on, the action bar appears above selected text, or below if there is no room above. Choose More to open the full action list in front of your editor. Each button is an icon with its name as a tooltip; "Names in the action bar" writes the names beside the icons.
- **Action palette.** Option+Command+C opens a compact search menu with a one-line preview of the selection. Use the arrow keys and Enter to choose, or Escape to close. Option+Shift+` does the same from the keyboard while writing help runs.
- **Built-in actions:** rephrase, fix grammar, shorten, make formal, make friendly, translate, synonyms, seven case changes, trim spaces, sort lines, count words, calculate, search the web, copy and cut. Switch any of them off, set the translation language and the search address, and add your own actions as a title and an instruction.
- **Add-ons.** A folder under `~/.misa/extensions/<name>/` with an `extension.json` file adds actions that open a URL, run a shell, AppleScript or JavaScript file, or run an Apple Shortcut. Add-ons are off as a whole until you switch them on, and each one is off until you switch it on. Misa records a digest of `extension.json` and of each script file it names; if one of them changes, the add-on is switched off until you allow it again. A script runs in an empty working folder of its own, not in the add-on's folder, so it cannot use other files there by a short name. It gets the text on standard input and in the file named by `MISA_TEXT_FILE`, never as an argument, and runs with a time limit (10 seconds unless changed). A URL action is different: the text becomes part of the address that opens, so the site you chose receives it.

**Rules and privacy**

- Run in all apps or only chosen apps. Per app: suggestions on or off, insert by typing or by pasting, a compatibility mode, and your own instructions.
- Misa never reads the text of a password field, of an app on the excluded list in Writing apps (password managers are on it from the start), or of a private browser window. A private window gets no help at all unless you switch that rule off. Terminals get no suggestions unless you allow them, nothing typed there is learned, and anything Misa inserts or pastes there is put on one line.
- In a password field every key goes to the app untouched, the writing help keys included.
- Switching the Writing help plugin off on the Plugins page stops Misa reading keys, the same as the switch in Suggestions.
- A copy that its app marked as a secret or as short-lived (password managers do this) is never used as context or in `{clipboard}`.
- Before Misa inserts a suggestion or a fix, it reads the field again. If the text or the cursor moved meanwhile, nothing is inserted.
- A settings, counts or learned file that Misa could not read at start is never written over. The writing pages show which file, and saving works again once the file is fixed or removed.
- "Learn from my writing" keeps phrases and name spellings you use often in `~/.misa/writing-learned.json`, encrypted. Clear them in Writing apps.
- Suggestions use Ollama only, with the model you choose in Suggestions. The AI actions use the model chosen for Writing in Settings, AI models. If that is a cloud model, the page says so, because the selected text is then sent to it.
- Optional context for suggestions: the text you last copied, and the text of the window you just left (kept in memory for 10 minutes).
- On battery, suggestions can run as usual, slower, or not at all.
- Counts of suggestions shown and taken, fixes, snippets and actions are kept per day in `~/.misa/writing-stats.json`, encrypted, and shown in Writing apps. Switch them off or clear them there.
- Settings live in `~/.misa/writing.toml`. The popup keys live under `[shortcuts]` in `config.toml`.
- Writing help needs Accessibility and Input Monitoring. Until macOS allows them, Suggestions shows which one is missing and Misa tries again every 10 seconds.

**Limits**

- The panel sits under the cursor in its own small window. Misa does not draw inside another app's text.
- It runs only while the menu bar app runs, not under `misa record` alone.
- An app that does not report its text to macOS (some games and custom editors) gets no suggestions; the actions on selected text still work there.
- A snippet pasted from the snippet picker is pasted as stored: placeholders are filled only when you type its trigger.

## Commands

The binary inside the app is `/Applications/Misa.app/Contents/MacOS/misa`. The examples below call it `misa`.

| Command | What it does |
| --- | --- |
| `misa record` | Records the screen and call audio, and serves the local API on port 3131. The app runs this for you. |
| `misa status` | Shows whether Misa is running, with data stats. |
| `misa search <query>` | Searches screen text and call transcripts, by words and by meaning. Needs Misa running. |
| `misa timeline` | Lists recorded moments in a time range, by default from the start of today until now. Needs Misa running. |
| `misa mcp` | Serves `search`, `timeline` and `get_note` as read-only MCP tools over stdin and stdout, for coding agents. |
| `misa install-skills` | Installs the Misa skill for Claude Code, Codex and OpenCode. `--list` shows where each one is, `--remove` deletes the files Misa wrote, and `--agent claude`, `codex` or `opencode` limits it to one agent. |
| `misa doctor` | Checks permissions, last capture, free disk, folder and token file modes, ffmpeg, the notes runner, the data key, and whether the database and files are encrypted. |
| `misa auth token` | Prints the local API token. |
| `misa db`, `misa backup`, `misa export` | Database repair and cleanup, database backup, and export of a recording to one MP4 file. Run each with `--help` for details. |
| `misa key recovery-code` | Prints the recovery code for your data key. Write it down: it is the only way back to your data if the key leaves the keychain. |
| `misa key restore` | Puts a data key back in the keychain from its recovery code. Misa verifies the code against the encrypted database or, if none exists, a sealed recording file. |
| `misa db decrypt` | Turns the database and every file back into plain form. It refuses while Misa runs. Misa encrypts them again at its next start, so use it before uninstalling or moving the data elsewhere. |

`misa export`, `misa key recovery-code`, `misa key restore` and `misa db decrypt` first ask for Touch ID or your login password.

Filters for `misa search` and `misa timeline`:

- `--since` and `--until`: ISO 8601, relative (`1h ago`), or local (`today`, `yesterday`, `2026-12-21`, `9am`, `14:30`).
- `--app <name>`: only moments from that app, for example `Terminal`.
- `--type screen` or `--type audio`: only screen text or only call transcripts. The default is both.
- `--limit <n>`: 1 to 200 results, default 20. When more moments match, the last line counts the screen moments and call transcripts left out (`left_out` in JSON).
- A result marked `(by meaning)` was found by its meaning; the line below it is the passage nearest to your question. Results by words and by meaning take turns in the list.
- `--json`: print the API's JSON answer instead of text.

Every command that reads data also takes `--data-dir <folder>`. Commands that talk to the running Misa take `-p` or `--port`.

## Agents

[docs/agents.md](docs/agents.md) explains how to connect Claude Code, Codex and OpenCode: the skill that `misa install-skills` writes, and how to register `misa mcp` with each agent. The MCP tools are read-only. Misa gives agents text only, never screenshots.

Misa logs every search, timeline and note read an agent makes, kept 30 days in `~/.misa/agent-reads/` (encrypted). The window's Agents page lists the last 7 days, and has a switch per agent for each tool. A tool switched off is refused and logged as refused. Misa names an agent by the name its MCP client sends; `misa mcp --agent <name>` sets a name instead.

**Draft a skill.** On the Agents page, name a skill (lowercase words joined by hyphens, such as `file-expenses`) and pick the last 30 minutes, hour or 2 hours. Misa sends what it recorded in that time to chat's runner and model, which writes a `SKILL.md` with numbered steps. When chat's runner is a cloud service, the window first asks before sending, and names the service. The job reads the records through the local API as reader `misa-skill-draft`, so the reads show in the read log. A range can be at most 8 hours, and a name that already has a draft is refused. Drafts are saved in `~/.misa/skill-drafts/<name>/SKILL.md` (encrypted), listed on the Agents page with a Copy button, and read through `GET /control/skill-drafts`. Misa never installs a draft into an agent; copy it where you want it.

## Notes jobs

Misa can write a daily note from what it saw that day. This is **off by default**.

Daily notes group work by topic, with concrete results, decisions, blockers and next steps supported by the records. Call notes preserve discussion details, decisions, explicit commitments and unresolved questions, with transcript timestamps. Unknown owners or deadlines stay unspecified; seeing a page is not proof that its work was completed.

Short inputs use one model request. Long days and calls are read in sections, then combined into a final note, using the same configured runner and model. This can take more time and incur more provider usage. Every supplied section is processed; this does not guarantee that a model retains every fact correctly. A failed section, non-shrinking intermediate result, request limit or whole-note timeout fails the job instead of saving an incomplete note. The limits are 24,000 source characters per section and 128 requests. A whole daily note may take 30 minutes, and call notes 10. Existing retry rules still apply, and a retry repeats the work. Intermediate evidence is not saved as extra notes; the selected runner's existing temporary prompt and reply-file behavior still applies.

Daily source preparation takes calls and the lines that changed on each window's screen, rather than short search previews. A window with no change is named again after five minutes. A day too long for the time a note has is shortened evenly, as described below. Quality instructions apply when the built-in daily job runs, so existing custom job files and saved notes are preserved. Other custom scheduled jobs retain their single-request behavior.

- Turn it on in the window: Settings, AI models, then pick a program on the "Notes, call summaries and memory" row (or Settings, Notes and memory, "Notes written by"). The same choice in `~/.misa/config.toml`:

  ```toml
  [notes]
  runner = "ollama"
  ```

- Runners:
  - `ollama`: a local model served by Ollama on `127.0.0.1:11434`. Nothing leaves the Mac. Ollama needs a model: pick one on the same row in Settings, AI models, which lists the models Ollama has pulled, for example `gemma4:12b` (a 7.7 GB download with `ollama pull gemma4:12b`). The daily note, call summaries and memory notes all use it. A `model:` line in the daily note's job file is used when no model is picked. Do not use a model whose name ends in `cloud`: Ollama sends those prompts to its own servers. Misa asks Ollama for enough room for each request; a request that still does not fit fails, and no note is written.
  - `claude`, `codex` or `opencode`: the command line tool of that name, which must be installed and logged in. Misa looks for it on PATH, then in `~/.local/bin`, `~/.opencode/bin`, `/opt/homebrew/bin` and `/usr/local/bin`. **These are cloud runners: when a note job runs, that day's screen text and call transcripts are sent to the provider.** Misa writes this notice to its log when it starts. Misa runs each tool with its own tools turned off: Codex may only read, with your Codex settings and MCP servers left out (`--ignore-user-config`), and OpenCode runs as a Misa agent that may only read its prompt and call Misa's tools. Claude Code gets only Misa's tools.
- The default job, `~/.misa/jobs/daily-note/job.md`, runs at 18:00 and writes `~/.misa/notes/daily/<date>.md`. Settings, Notes and memory, "Daily note" switches it on or off and changes its time and instructions; a save keeps every other line of the file, and a file Misa cannot read as a job is left as it is. The file can also be edited by hand, and a `runner:` line in it wins over the choice in Settings. Delete its folder to remove it for good: Misa writes the default job only once. Each folder under `~/.misa/jobs/` with a `job.md` file is a job.
- A note is written from your calls and from the lines that changed on each window's screen. A day may use up to 720,000 characters, which is what a local model can read in the time a note has. On a longer day, calls come first, then text from every recorded hour, and the note ends by saying how much was read. Suggestions can be slow or missing while a local model writes the note.
- A note missed while the Mac was off or asleep is written later, for its own date, for up to the last 7 days (a missed day with nothing recorded is skipped). Days when the job was disabled, or notes were off, are not made up. A failed note is tried up to 3 times, 30 minutes apart; one that fails on a setting (no runner, no model, a runner program that is not installed) is tried once that day, and Retry on Plugins and jobs runs it again after you fix the setting. A note you delete is not written again. The menu shows "Last note failed: <job>" until a later note is written. "Open notes folder" in the menu opens `~/.misa/notes`.

### Memory notes

Once a day Misa writes a memory note: the people, projects and decisions from that day's records, each with a short quote. It is on by default and needs a notes runner other than `"none"`. The window's Notes page lists it under Memory.

- The note is `~/.misa/notes/memory/<date>.md` (encrypted). It covers a day that has ended: each hour Misa checks the last 3 days and writes any that have no memory note yet.
- Misa keeps an item only when its quote appears word for word in the day's records (line breaks and extra spaces aside, letter case counts). The note says how many items were left out for this reason.
- It reads up to 200,000 characters, chosen from across the day in the same way as the daily note.
- Each field is cut at a limit: 80 characters for a name, 400 for a note and 400 for a quote. An item over a limit is left out.
- The records come through the local API, so the agent-read log lists them under the reader `misa-memory`.
- Turn it off with `memory = false` under `[notes]`, or with the Memory notes switch in Settings.

## Goals

Open **Goals** (Cmd+5) to track a piece of work, such as a Friday launch. Enter a title, what counts as finished and any constraints. Open the goal’s conversation to ask about its tasks and recent progress. Reopening the goal returns to that same chat.

- Add a task for each step. Mark work in progress or blocked, record decisions and add progress updates. To finish a task, enter evidence such as a test report reference.
- Pause a goal to stop checks and put its conversation in read-only mode. Resume starts from the current document and skips missed checks. Requests already sent to a runner can still finish.
- Completion is final. Finish at least one task and every remaining task, then confirm the criteria and record a summary and evidence. Misa checks that you provided evidence. It cannot verify the claim itself.

### Check-ins

Set a review time, with an optional repeat interval of 1 to 525600 minutes. You can also select one local document per goal. File checks and goal alerts start off. The recorder checks active goals on startup and about once a minute while running. Changes between checks can go unnoticed if the file returns to the same contents.

Misa compares fingerprints of the selected file and keeps its path and fingerprint. It does not save the file contents or send them to a model. Choose a regular local file up to 2 MiB without symbolic links. Cloud placeholders are unsupported. The first read establishes the starting point. A change can trigger a review even without a schedule.

A check-in summarizes outstanding tasks and blockers locally. Simultaneous triggers and missed intervals produce one review. The goal keeps the latest 100 automatic reviews. Document alerts use the file modification time, capped at detection time. Optional alerts follow Misa’s notification settings, call holds and quiet hours. A superseded alert or one at least 24 hours old is skipped. A crash during delivery can lose a banner. Check the goal for the saved review.

### What Chat remembers

Ordinary chats use your shared goals (up to 4,000 characters under Settings, stored in `~/.misa/goals.md`, accessible through `GET` and `PUT /control/goals`). A goal conversation uses its own goal instead.

Edit saved memory in Chat and confirm the scope before saving. Ordinary chats share this text. Each goal keeps separate memory. Up to 4,000 characters can be saved per scope. When you send a message, the selected runner receives the recalled context, including on cloud runners. Inspect a reply to see which saved memory and goal text it used. Older replies lack that snapshot. Clearing memory changes future replies only. Previous snapshots and quote-backed daily notes stay intact.

### Preserve goals and conversations

A database copy alone omits these files. Keep the recovery code from `misa key recovery-code` somewhere private, separate from your backup. Quit Misa before copying the complete data folder (normally `~/.misa/`) to secure offline storage. Include the entire `chats/` directory and `goals.md` if present. Protect the backup as carefully as the original.

Restore the complete matching copy with Misa stopped. Preserve any newer files separately first. If the login keychain lost its key, run `misa key restore` and enter the matching code at the prompt. Reopen an ordinary chat and a goal conversation to verify recovery. Avoid editing conversations in older releases. They skip goal chats and may discard recall snapshots when rewriting ordinary chats.

## Configuration

Misa reads `~/.misa/config.toml`. If the file is missing, the defaults apply. If a value is invalid or a key is unknown (a typo), `misa record` stops and names the key.

| Key | Default | Allowed values |
| --- | --- | --- |
| `keep_media_days` | `14` | 1 to 3650, or `"forever"`. Screenshots and audio older than this are deleted. |
| `keep_text_days` | `90` | 1 to 3650, or `"forever"`. Must be at least `keep_media_days`. |
| `capture_mode` | `"changes"` | `"changes"` or `"continuous"` |
| `continuous_interval_s` | `2` | 1 to 60 seconds, used in `continuous` mode |
| `api_port` | `3131` | 1 to 65535 |
| `excluded_apps` | the password managers listed above | A list of app names. They are added to the defaults; a default cannot be removed. |
| `transcript_language` | `"english"` | The language calls are written in: a language name or code, or `"spoken"` for the language each speaker uses. A choice in Settings applies from the next recording that is transcribed; after an edit of this file, restart Misa. Stored transcripts stay as they are. |
| `spoken_languages` | `[]` | Used when `transcript_language` is `"spoken"`: a list of the languages spoken in your calls, for example `["english", "hindi"]`. Speech is then written only in these languages, and a switch between them inside a call is followed. A switch inside one sentence can still come out in one language. Empty: one language is detected for each recording. Restart Misa after a change. |
| `search_by_meaning` | `true` | `true` or `false`. Finds moments by meaning as well as by words. `false` also stops the model download. Restart Misa after a change. |
| `start_at_login` | `true` | `true` or `false`. macOS opens Misa when you log in. Misa applies a change to this value at its next start. If you remove or turn off Misa in System Settings > General > Login Items, Misa leaves it that way, Settings shows what macOS has, and the menu says when macOS needs you to allow the login item. |
| `menu_bar_icon_active` | `"misa"` | `"misa"`, `"misa-dimmed"`, `"eye"`, `"eye-closed"`, `"circle-filled"`, `"circle-empty"`, or the full path of an image file |
| `menu_bar_icon_inactive` | `"misa-dimmed"` | The same as `menu_bar_icon_active` |
| `[notes] runner` | `"none"` | `"none"`, `"ollama"`, `"claude"`, `"codex"`, `"opencode"` |
| `[notes] memory` | `true` | `true` or `false`. A nightly memory note from the day's records. See Memory notes. |
| `[notes] call_summary` | `true` | `true` or `false`. About 30 seconds after a call ends, the notes runner writes a summary with action items and decisions to `~/.misa/notes/calls/`. Needs a runner other than `"none"`. Calls that ended in the last 24 hours without a summary are summarized when Misa starts. |
| `[notifications] enabled` | `true` | `true` or `false`. Misa shows a macOS notification when a call summary is ready. macOS asks once for permission. |
| `[notifications] quiet_start`, `quiet_end` | `"22:00"`, `"08:00"` | Times as `"HH:MM"`. Notifications wait until quiet hours end, and until a call ends. Equal times mean no quiet hours. |
| `[voice] mode` | `"hold"` | `"auto"`, `"hold"` or `"toggle"` |
| `[voice] shortcut` | `"Control+Option+D"` | Any key with Control, Option or Command, such as `"Control+Option+D"`, or `"off"`. A key macOS or another app already uses is not registered, and Settings > Shortcuts says which one owns it. Hold it to dictate (see Dictation). |
| `[voice] spoken_replies` | `false` | `true` or `false`. The window reads each finished Chat answer aloud with the Mac's system voice. |
| `[shortcuts] selection_popup` | `true` | `true` or `false`. Ctrl Option S opens the selected-text popup (see Selected text and snippets). |
| `[shortcuts] snippet_picker` | `true` | `true` or `false`. Ctrl Option V opens the snippet picker. |
| `[apps."Name"]` | none | A rule for one app: `record`, `pictures` and `call_audio` (`true` or `false`, each `true` when left out), and `instructions` (text, at most 500 characters). |

`0` days is refused. The window's Settings pages write to this file.

The active icon shows while Misa records. The inactive icon shows while it starts, is stopped, or waits for a permission. "Choose image..." copies your picture (PNG, PDF, SVG, ICNS, TIFF or JPEG) into `~/.misa/icons`. A picture keeps its own colours; if its file name ends in `Template` (`awayTemplate.png`), macOS uses only its shape and matches the menu bar colour. If a picture cannot be read, the menu names it and the Misa icon shows instead.

Example:

```toml
keep_media_days = 30
keep_text_days = "forever"
capture_mode = "changes"
excluded_apps = ["Signal"]

[apps."Slack"]
pictures = false
instructions = "Work chat. Name the channel when you quote it."
```

A rule per app, set in Settings > Recording > Apps or under `[apps."Name"]`, applies while Misa runs:

- `record = false`: the app is never recorded, the same as listing it in `excluded_apps`.
- `pictures = false`: the app's screen text is kept, but no screenshot is saved.
- `call_audio = false`: calls in the app are not detected, so not recorded.
- `instructions`: added to the chat prompt and the daily note prompt, as "When records come from Name: ...".

An app's name matches whatever its case.

### Which setting wins

- **Port:** the `--port` flag, then `api_port` in `config.toml`, then 3131.
- **Data folder:** the `--data-dir` flag, then the `MISA_DATA_DIR` environment variable, then `~/.misa`.
- **Other `misa record` flags:** Misa saves the record flags in `~/.misa/store.bin` on the first run. Later runs reuse the saved values, except for flags you pass again explicitly.
- `MISA_LOG` adds log filter rules, for example `MISA_LOG=debug`.

## Where data lives

Everything is in `~/.misa`, which Misa keeps at mode 0700 (only your user can open it).

The database, screenshots, audio, notes and saved chats are encrypted with a key that Misa keeps in your login keychain (service `dev.misa.data`). Misa encrypts an older plain database at its next start, and older files in the background while it runs. `misa doctor` shows how far it got, and `misa key recovery-code` shows the code that restores the key.

| Path | What it holds |
| --- | --- |
| `db.sqlite` | The database: screen text, transcripts, times and apps. Encrypted. |
| `data/` | Screenshots and audio files. Encrypted. |
| `token` | The local API token (mode 0600). |
| `config.toml` | Your settings. |
| `store.bin` | Saved `misa record` flags and other settings. Not encrypted, unless you run `misa record --encrypt-secrets` once: Misa then keeps an encryption key in your login keychain (service `com.misa.app`). |
| `jobs/<name>/job.md` | Notes jobs, one folder each. |
| `notes/daily/` | Written daily notes. Encrypted; the window shows them. |
| `notes/calls/` | Call summaries, one per call, named by the call's start time. Encrypted; the window shows them. |
| `chats/` | Saved chats, goals, reviews, editable memory and reply snapshots. Encrypted. |
| `writing.toml` | Writing help settings. |
| `writing-learned.json`, `writing-stats.json`, `writing-emoji.json` | Learned phrases and names, daily counts, and recently used emoji. Encrypted. |
| `extensions/<name>/` | Add-ons for actions on selected text. |
| `skill-drafts/<name>/SKILL.md` | Skill drafts written from a stretch of recording. Encrypted. |
| `setup-done` | Written when Get started's Done is pressed; the window then opens on its first page. |
| `agent-reads/` | One file per day of agent reads: time, agent, tool, refused or not, and the first 200 characters of the query. Encrypted. Kept 30 days. |
| `exports/` | MP4 files from `misa export`. Plain, so other apps can play them. |
| `tmp/` | Short-lived working files. |
| `misa.lock` | Stops a second Misa from using the same folder. |
| `misa.*.log` | Logs, at most 50 MB per file and 200 MB in total. New log files are mode 0600. |
| `last-panic.log` | Details of the last crash, if there was one. |

## Privacy and v1 limits

- **Recorded data is encrypted, but not everything in `~/.misa` is.** Another program of yours that copies the database or files gets unreadable bytes, and reading the key from the keychain shows you a prompt. Your settings, logs, job files and exports stay plain, and a program that runs while you are signed in can still watch your screen itself. FileVault encrypts the whole disk.
- **Redaction works by patterns.** It catches secrets with a known shape (keys, tokens, passwords in common formats, card numbers). It does not redact names or postal addresses, and it can miss a secret with an unusual shape.
- **The image redactor is off.** Misa does not blur secrets inside screenshots. It drops the whole screenshot when the screen text holds a secret, but a secret that appears only as pixels, with no readable text, stays in the screenshot.
- **Automatic call audio is recorded only during detected calls.** Detection works from app names and window text, so it can miss a call in an app it has no rules for. The first seconds of a call are kept for your microphone only, not for the sound your Mac plays, and only on macOS 14.4 and later.
- **The local API listens on 127.0.0.1 only** and needs the token for every request. It returns text only: screenshots never leave Misa through it, and `/search` refuses `include_frames=true` with HTTP 400. The agent tools (`misa mcp` and the skill) return text only too.
- **macOS on Apple Silicon only.** The source still holds Windows and Linux code paths, but they are not built or tested.

## Uninstall

1. Quit Misa from its menu ("Quit Misa").
2. Remove the agent skill files: `/Applications/Misa.app/Contents/MacOS/misa install-skills --remove`. Run `install-skills --list` first if you want to see them.
3. Remove any `misa mcp` entry you added to an agent's settings (see [docs/agents.md](docs/agents.md)).
4. Delete `/Applications/Misa.app`.
5. Delete `~/.misa`. This deletes everything Misa recorded.
6. In System Settings > Privacy & Security, remove Misa from Screen Recording, Microphone, Accessibility (or "Device Control and Data Access") and Input Monitoring.
7. Optional: in Keychain Access, delete the "misa local signing" certificate, the `dev.misa.data` data key, and the `com.misa.app` key if you used `--encrypt-secrets`. Delete the Whisper model from your Hugging Face cache folder, and the search model in `~/Library/Caches/misa/meaning`.

## Licence

Misa is licensed under MITNC-1.0; see [LICENSE](LICENSE). It gives MIT-style rights to everyone except Anthropic, PBC and its affiliates, so Misa is source-available, not open source as the Open Source Initiative defines it. Parts copied from other projects keep their own licences. Code and models from other projects, and the licences of all Rust dependencies, are listed in [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md).
