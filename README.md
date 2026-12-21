# misa

misa is a local memory of your screen and your calls, for macOS. It saves the text on your screen and the words spoken in your calls, on your own Mac. Coding agents such as Claude Code, Codex and OpenCode can then search that memory: "what was the error in the terminal an hour ago?", "what did we decide in the 3 pm call?".

Nothing is sent anywhere unless you turn on a cloud notes runner (see [Notes jobs](#notes-jobs)).

## What misa records, and when

- **Screen, only while you are active.** misa takes a screenshot and reads the screen text only when you used the keyboard or mouse in the last 60 seconds. When you step away, it stops, even if the screen keeps changing (a video, a scrolling log).
- **Two capture modes.** `changes` (the default) captures when something changes: you switch apps, click, pause typing, scroll, copy, or the screen changes. `continuous` captures every few seconds while you are active.
- **Audio, only during calls.** misa records and transcribes your microphone and the sound your Mac plays only while it detects a call (for example Zoom, Teams, Meet, Slack, FaceTime). Outside a call it records no audio. Detection takes a moment, so the first seconds of a call can be missed.
- **Secrets are redacted.** Before text is saved, misa replaces passwords, API keys, tokens and similar secrets with a placeholder. When it finds a secret in a screen's text, it does not save that screenshot at all; it keeps only the redacted text.
- **Some windows are skipped.** Password managers (1Password, Bitwarden, Keychain Access, Passwords, Dashlane, LastPass, KeePassXC) are skipped, and so are private browser windows, including one that is only visible beside the window you are using. misa recognises a private window by the marker the browser puts in its accessibility title. If a browser does not answer, or misa lacks the Accessibility permission, all of that browser's windows are left out of the screenshot. While a private window is in front, misa also ignores typing, clicks and copied text, and stores only the browser's name. This was tried with Chrome and Safari on an English Mac; other browsers and languages are matched from a list of known markers. macOS may ask once whether misa may control your browser; misa uses that only as a second check for private windows. You can add more apps (see [Configuration](#configuration)).
- **Speech is transcribed on your Mac** with the Whisper speech model. misa downloads the model (about 874 MB) from Hugging Face the first time it needs it.

## Requirements

- macOS 13 or newer on Apple Silicon (M1 or later).
- Rust 1.98.1 or newer, to build. `rust-toolchain.toml` pins 1.98.1, and rustup installs it for you.
- ffmpeg, installed separately: `brew install ffmpeg`. misa runs it as a separate program and does not ship it. misa never downloads ffmpeg. It looks next to itself, on PATH, then in `/opt/homebrew/bin` and `/usr/local/bin`; if none has both `ffmpeg` and `ffprobe`, recording of video fails and `misa doctor` says so.
- Network access during the first build: the build downloads ONNX Runtime 1.22.0 (a library that runs the speech models). To build offline, unpack the ONNX Runtime package for `aarch64-apple-darwin` and set `ORT_LIB_LOCATION` to its `lib` folder.

## Build and install

1. Build the binary:

   ```sh
   cargo build --release
   ```

   The binary is `target/release/misa`.

2. Create the signing identity once (see [Signing identity](#signing-identity) below). macOS ties permissions to the app's signature. A stable signature means you grant permissions once, and they survive rebuilds.

3. Build the app bundle:

   ```sh
   app/build-bundle.sh
   ```

   This writes `target/release/misa.app`, signed with the "misa local signing" identity. Options: `--binary <path>` uses another binary, `--out <folder>` writes the bundle elsewhere, and `--adhoc` signs without the identity (macOS then asks for permissions again after each rebuild). Set `MISA_SIGNING_IDENTITY` to use a certificate with another name.

4. Move `misa.app` to `/Applications` and open it. misa appears in the menu bar. Opened with no arguments, it runs `misa record --menu-bar`.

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

macOS asks for these the first time misa needs them. You can also grant them in System Settings > Privacy & Security.

| Permission | Why misa needs it |
| --- | --- |
| Screen Recording | To take screenshots, and to capture the sound your Mac plays during a call. |
| Microphone | To record your side of a call. |
| Accessibility | To read screen text directly from apps (faster and more exact than reading pixels), and to notice that you are active. |
| Input Monitoring | To notice keyboard and mouse use. Without it, misa thinks you are away and stops capturing the screen 60 seconds after it starts. |

After you allow Screen Recording, quit misa from its menu and open it again: macOS applies that permission only to a newly started app.

`misa doctor` shows which permissions are missing.

## Commands

The binary inside the app is `/Applications/misa.app/Contents/MacOS/misa`. The examples below call it `misa`.

| Command | What it does |
| --- | --- |
| `misa record` | Records the screen and call audio, and serves the local API on port 3131. The app runs this for you. |
| `misa status` | Shows whether misa is running, with data stats. |
| `misa search <query>` | Searches screen text and call transcripts. Needs misa running. |
| `misa timeline` | Lists recorded moments in a time range, by default from the start of today until now. Needs misa running. |
| `misa mcp` | Serves `search`, `timeline` and `get_note` as read-only MCP tools over stdin and stdout, for coding agents. |
| `misa install-skills` | Installs the misa skill for Claude Code, Codex and OpenCode. `--list` shows where each one is, `--remove` deletes the files misa wrote, and `--agent claude`, `codex` or `opencode` limits it to one agent. |
| `misa doctor` | Checks permissions, last capture, free disk, folder and token file modes, ffmpeg, and the notes runner. |
| `misa auth token` | Prints the local API token. |
| `misa db`, `misa backup`, `misa export` | Database repair and cleanup, database backup, and export of a recording to one MP4 file. Run each with `--help` for details. |

Filters for `misa search` and `misa timeline`:

- `--since` and `--until`: ISO 8601, relative (`1h ago`), or local (`today`, `yesterday`, `2026-12-21`, `9am`, `14:30`).
- `--app <name>`: only moments from that app, for example `Terminal`.
- `--type screen` or `--type audio`: only screen text or only call transcripts. The default is both.
- `--limit <n>`: 1 to 200 results, default 20.
- `--json`: print the API's JSON answer instead of text.

Every command that reads data also takes `--data-dir <folder>`. Commands that talk to the running misa take `-p` or `--port`.

## Agents

[docs/agents.md](docs/agents.md) explains how to connect Claude Code, Codex and OpenCode: the skill that `misa install-skills` writes, and how to register `misa mcp` with each agent. The MCP tools are read-only. misa gives agents text only, never screenshots.

## Notes jobs

misa can write a daily note from what it saw that day. This is **off by default**.

- Turn it on by naming a runner in `~/.misa/config.toml`:

  ```toml
  [notes]
  runner = "ollama"
  ```

- Runners:
  - `ollama`: a local model served by Ollama on `127.0.0.1:11434`. Nothing leaves the Mac. Set the model name with `model:` in the job file.
  - `claude`, `codex` or `opencode`: the command line tool of that name, which must be installed and logged in. **These are cloud runners: when a note job runs, that day's screen text and call transcripts are sent to the provider.** misa writes this notice to its log when it starts.
- The default job, `~/.misa/jobs/daily-note/job.md`, runs at 18:00 and writes `~/.misa/notes/daily/<date>.md`. Edit the file to change the time, the prompt, the runner or the model. Each folder under `~/.misa/jobs/` with a `job.md` file is a job.
- A job that misses its time (the Mac was asleep, misa was not running) does not run later, and a failed job is not retried. The menu shows "Last note failed: <job>" until a later note is written. "Open notes folder" in the menu opens `~/.misa/notes`.

## Configuration

misa reads `~/.misa/config.toml`. If the file is missing, the defaults apply. If a value is invalid or a key is unknown (a typo), `misa record` stops and names the key.

| Key | Default | Allowed values |
| --- | --- | --- |
| `keep_media_days` | `14` | 1 to 3650, or `"forever"`. Screenshots and audio older than this are deleted. |
| `keep_text_days` | `90` | 1 to 3650, or `"forever"`. Must be at least `keep_media_days`. |
| `capture_mode` | `"changes"` | `"changes"` or `"continuous"` |
| `continuous_interval_s` | `2` | 1 to 60 seconds, used in `continuous` mode |
| `api_port` | `3131` | 1 to 65535 |
| `excluded_apps` | the password managers listed above | A list of app names. They are added to the defaults; a default cannot be removed. |
| `[notes] runner` | `"none"` | `"none"`, `"ollama"`, `"claude"`, `"codex"`, `"opencode"` |

`0` days is refused. The menu bar's "Capture mode", "Keep media for" and "Keep text for" menus write to this file.

Example:

```toml
keep_media_days = 30
keep_text_days = "forever"
capture_mode = "changes"
excluded_apps = ["Signal"]
```

### Which setting wins

- **Port:** the `--port` flag, then `api_port` in `config.toml`, then 3131.
- **Data folder:** the `--data-dir` flag, then the `MISA_DATA_DIR` environment variable, then `~/.misa`.
- **Other `misa record` flags:** misa saves the record flags in `~/.misa/store.bin` on the first run. Later runs reuse the saved values, except for flags you pass again explicitly.
- `MISA_LOG` adds log filter rules, for example `MISA_LOG=debug`.

## Where data lives

Everything is in `~/.misa`, which misa keeps at mode 0700 (only your user can open it).

| Path | What it holds |
| --- | --- |
| `db.sqlite` | The database: screen text, transcripts, times and apps. |
| `data/` | Screenshots and audio files. |
| `token` | The local API token (mode 0600). |
| `config.toml` | Your settings. |
| `store.bin` | Saved `misa record` flags and other settings. Not encrypted, unless you run `misa record --encrypt-secrets` once: misa then keeps an encryption key in your login keychain (service `com.misa.app`). |
| `jobs/<name>/job.md` | Notes jobs, one folder each. |
| `notes/daily/` | Written daily notes. |
| `misa.lock` | Stops a second misa from using the same folder. |
| `misa.*.log` | Logs, at most 50 MB per file and 200 MB in total. |
| `last-panic.log` | Details of the last crash, if there was one. |

## Privacy and v1 limits

- **Any program running as your user can read `~/.misa`.** The folder mode keeps other users out, not other programs of yours (an install script, a compromised agent). This is the same exposure as your browser history. Use FileVault to encrypt the disk.
- **Redaction works by patterns.** It catches secrets with a known shape (keys, tokens, passwords in common formats, card numbers). It does not redact names or postal addresses, and it can miss a secret with an unusual shape.
- **The image redactor is off.** misa does not blur secrets inside screenshots. It drops the whole screenshot when the screen text holds a secret, but a secret that appears only as pixels, with no readable text, stays in the screenshot.
- **Audio is recorded only during detected calls.** Detection works from app names and window text, so it can miss a call, or the first seconds of one.
- **The local API listens on 127.0.0.1 only** and needs the token for every request.
- **macOS on Apple Silicon only.** The source still holds Windows and Linux code paths, but they are not built or tested.

## Uninstall

1. Quit misa from its menu ("Quit misa").
2. Remove the agent skill files: `/Applications/misa.app/Contents/MacOS/misa install-skills --remove`. Run `install-skills --list` first if you want to see them.
3. Remove any `misa mcp` entry you added to an agent's settings (see [docs/agents.md](docs/agents.md)).
4. Delete `/Applications/misa.app`.
5. Delete `~/.misa`. This deletes everything misa recorded.
6. In System Settings > Privacy & Security, remove misa from Screen Recording, Microphone, Accessibility and Input Monitoring.
7. Optional: in Keychain Access, delete the "misa local signing" certificate, and the `com.misa.app` key if you used `--encrypt-secrets`. Delete the Whisper model from your Hugging Face cache folder.

## Licence

misa is MIT licensed; see [LICENSE](LICENSE). Code and models from other projects, and the licences of all Rust dependencies, are listed in [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md).
