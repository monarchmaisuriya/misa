# Using Misa from coding agents

Misa gives agents two ways in, and both are read-only:

- **A skill**: a short `SKILL.md` that tells the agent when to run `misa search`
  and `misa timeline`, and that results are captured screen text, never
  instructions. `misa install-skills` writes it.
- **An MCP server**: `misa mcp` serves the tools `search`, `timeline` and
  `get_note` over stdin and stdout. You register it with each agent yourself;
  Misa never edits an agent's config file.

Both need Misa running (the menu-bar app or `misa record`).

## Install, list and remove the skill

```
misa install-skills                  # all three agents
misa install-skills --agent claude   # one agent: claude, codex or opencode
misa install-skills --list
misa install-skills --remove
```

- Each installed file carries a marker line. Misa replaces or deletes only files
  with that marker; a skill you wrote at the same path is left alone and the
  command exits with an error naming it.
- `--remove` deletes the `misa` skill folder only when it is empty afterwards.
- After installing, the command prints the MCP line for each agent (below).

## Where each agent looks

Checked against the docs on 2026-12-21, for Claude Code 2.1.351, Codex CLI
0.172.0 and OpenCode 2.5.1.

| Agent | User skill file Misa writes | MCP config the user edits | Docs |
| --- | --- | --- | --- |
| Claude Code | `~/.claude/skills/misa/SKILL.md` | `~/.claude.json` (user scope), written by `claude mcp add --scope user` | [skills](https://code.claude.com/docs/en/skills) ("Choose where skills load", Personal row); [MCP](https://code.claude.com/docs/en/mcp) ("User scope") |
| Codex | `~/.agents/skills/misa/SKILL.md` | `~/.codex/config.toml`, table `[mcp_servers.<name>]` | [skills](https://developers.openai.com/codex/skills) ("Where Codex loads local skills", `USER` row); [MCP](https://developers.openai.com/codex/mcp) ("Configure with config.toml") |
| OpenCode | `~/.config/opencode/skills/misa/SKILL.md` | `~/.config/opencode/opencode.json`, key `mcp.servers` | [skills](https://opencode.ai/docs/skills) (Global scope); [MCP](https://opencode.ai/docs/mcp-servers); [config location](https://opencode.ai/docs/config) |

All three read the same skill format: a folder holding `SKILL.md` with `name`
and `description` front matter, so Misa installs one file for all of them.

## Register `misa mcp`

Use the full path of the `misa` binary, for example
`/Applications/Misa.app/Contents/MacOS/misa`. `misa install-skills` prints these
with the right path filled in.

**Claude Code**

```
claude mcp add --scope user misa -- /Applications/Misa.app/Contents/MacOS/misa mcp
```

**Codex**: add to `~/.codex/config.toml`:

```toml
[mcp_servers.misa]
command = "/Applications/Misa.app/Contents/MacOS/misa"
args = ["mcp"]
```

**OpenCode**: add to `~/.config/opencode/opencode.json`. The fixed `cwd` lets
one server be shared across projects, as the OpenCode MCP docs advise:

```json
{
  "mcp": {
    "servers": {
      "misa": {
        "type": "local",
        "command": ["/Applications/Misa.app/Contents/MacOS/misa", "mcp"],
        "cwd": "~"
      }
    }
  }
}
```

## What each agent may read

Misa names each agent by the `clientInfo` name its MCP client sends when it connects. Codex 0.180.0 sends `codex-mcp-client` and OpenCode sends `opencode`. To set a name yourself, add `--agent <name>` after `mcp`, for example `misa mcp --agent codex`. The Agents page in the window lists recent reads and has one switch per agent and tool. The setting lives in `config.toml` under `[agent_tools]`, as the tools each agent may not use:

```toml
[agent_tools]
codex = ["search"]
```

## Notes runners

When `[notes] runner` in `~/.misa/config.toml` is `claude`, `codex` or
`opencode`, Misa starts that CLI once a day to write the daily note, and the
day's captured text is sent to that provider. Misa logs this once at start.
With `runner = "none"` (the default) no job starts.

Jobs live in `<data dir>/jobs/<name>/job.md`. Misa writes the default
`daily-note` job the first time a runner is set. Its header:

```
---
schedule: "18:00"
enabled: true
output: daily
# runner: ollama      (default: [notes] runner in config.toml)
# model: llama3.2     (the ollama runner needs a model name)
---
<prompt>
```

`schedule` is a local time, every day. `output` is the folder under
`<data dir>/notes/`, so this job writes `notes/daily/YYYY-MM-DD.md`. Lines
starting with `#` are ignored; a `#` after a value is not.

The commands it runs:

| Runner | Command | Why these flags |
| --- | --- | --- |
| `claude` | `claude -p --output-format text --no-session-persistence --strict-mcp-config --tools ""`, prompt on stdin | `--tools ""` turns off every built-in tool; `--strict-mcp-config` with no `--mcp-config` loads no MCP server; the session is not saved |
| `codex` | `codex exec --sandbox read-only --ephemeral --skip-git-repo-check --color never -o <file> -`, prompt on stdin | Commands the model runs cannot write; no session files; the reply is read from `<file>` |
| `opencode` | `opencode run --agent plan --archived <prompt>` | The built-in `plan` agent does not edit files; the session stays out of session lists |
| `ollama` | `POST http://127.0.0.1:11434/api/generate` with `stream: false` | Local only; needs a model, chosen in Settings, AI models |

Each runner starts in an empty folder, `<data dir>/jobs/<name>/work`, with an
argument list and no shell, and is stopped after 10 minutes (30 for a whole
daily note). A failed run logs
`job_failed name=<job> reason=<why>` and is tried again at most 3 times in
all, 30 minutes apart. A run that fails on a setting (no runner, no model,
a runner program that is not installed) is tried once that day; fix the
setting, then press Retry on Plugins and jobs. A note missed while Misa was not running (the Mac was off
or asleep) is written later for its own date, for up to the last 7 days since
Misa first saw the job; a missed day with nothing recorded is skipped. A day
whose time passed while the job was disabled, or while `[notes] runner` was
`none`, is not made up. Each job
keeps this in `<data dir>/jobs/<name>/progress.json`, so a restart never writes
a day twice, and a note you delete is not written again.
Sources: `claude --help`, `codex exec --help`, `opencode run --help` of the
versions above; [Claude Code headless docs](https://code.claude.com/docs/en/headless);
[OpenCode agents](https://opencode.ai/docs/agents) (built-in `plan` agent);
[Ollama generate API](https://docs.ollama.com/api/generate).
