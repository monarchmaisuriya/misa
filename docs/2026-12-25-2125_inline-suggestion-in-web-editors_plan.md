# Plan: inline suggestion at the cursor in web-based editors, and About easy to find

- Date: 2026-12-25
- Status: done
- Repos, folders, files: `crates/misa-a11y/src/typing.rs`, `crates/misa-a11y/src/typing/macos.rs`, `crates/misa-window/src/{app.rs,sidebar.rs,pages/settings.rs,pages/settings_tests.rs}`
- Subagents: one fresh reader for this plan and the brief, one for the diff
- Evidence: `docs/2026-12-25-2125_inline-suggestion-in-web-editors_research.md`

## Confirmed brief

Finish the cursor and About changes in the existing task worktree. Resolve the review findings, verify with tests and a local web editor, release 0.7.1 and install it. Keep a backup of the installed app. No changes to stored data or settings. Check cursor placement on 2026-12-25 using the local editor. Live Slack remains a separate check.

### Approved actions

- [x] Publish v0.7.1 from the task branch and create its GitHub release (once).
- [x] Replace ~/Applications/Misa.app with the signed 0.7.1 bundle and restart Misa (standing).

### Parked

The task branch is the release source. Updating the protected default branch is separate.

## User and outcome

A person typing in Slack or another web-based editor sees the suggestion as grey text right after the cursor, as in a native field. A person looking for About finds it in the Settings list.

## Design

1. `caret_from_bounds` accepts a box from the marker or the empty range only when it is no wider than tall (`plausible_caret`). A whole-field answer falls through.
2. `caret_from_pieces` finds the cursor from the text pieces under the field. It walks them from the last one back and matches the text after the cursor character by character. A detected mismatch or an unreadable piece ends the search. It stops after 64 pieces; the element walk stops after 256 elements and 8 levels.
3. `cursor_in_value` places the cursor in the field's value from the text the app itself returns for "start to cursor", so a paragraph break the offsets leave out no longer shifts the split. It runs only when the value has a line break or an object mark, and never for a field that places its own characters.
4. The caret step is logged once per app process and step change, with no text.
5. About becomes its own page (`Section::About`, `SettingsPage::About`), last in the Settings list, with the same three rows. The App page loses the group.

How to undo: revert the commit. No stored data or setting changes shape. The `--section about` name is new and the window accepts it through its section parser.

## Risks

- A real cursor wider than tall would be refused. A text cursor is a thin vertical bar in every field measured; the cost of a wrong refusal is the label beside the field, as before.
- The piece walk adds reads on each field change in web editors only, bounded as above, sharing one 0.25 s deadline for the walk.
- Start of a wrapped line stays ambiguous when the marker gives nothing (see the brief).

## Acceptance criteria

- Given a field whose marker answers with a box wider than tall, when Misa reads the cursor, then that box is not the cursor.
- Given a web editor with the cursor at the end, mid-text, after a picture, or on an empty last line, when Misa reads the field, then the cursor is exact and at that place.
- Given text pieces that do not match the text after the cursor, then no cursor is reported from them.
- Given a native text area, then the step is still `before` or `after`.
- Given the Settings list, then About is its last entry and shows what Misa is, the version, who made it and the source link; the App page has no "Made by".

## Rollout and rollback

Ship as 0.7.1. Roll back by installing the kept 0.7.0 backup app.

## Parts

| Part | Files | Tasks |
| --- | --- | --- |
| Cursor | `typing.rs`, `typing/macos.rs` | - [x] refuse whole-field box, red test seen failing - [x] piece walk with tests - [x] counted split with tests - [x] numbers-only step log |
| About | `app.rs`, `sidebar.rs`, `pages/settings.rs`, tests | - [x] own section and page - [x] tests updated |
| Ship | version files, release notes | - [x] full tests - [x] fresh-reader review - [x] 0.7.1 release |

## Changes made

- Cursor: 52 typing tests pass. The review found ambiguous images, empty lines, unreadable leaves and unbounded waits. The reader checks marker ownership, verifies empty line counts, rejects incomplete walks and shares a deadline. A narrow field cannot supply its own frame as a character.
- The native endpoint API resolves the second paragraph in the local editor. All 16 release probes gave positions without estimates. The research brief gives the measured coordinates and limits.
- Harness corrections: enable accessibility after Electron is ready, reload a separate document for each variant and isolate the control files. Earlier runs without those controls were discarded.
- Licence generation reordered sections. All 262 blocks matched by content, so the tracked file stays unchanged. The advisory scan found the same 14 entries listed in the release guide.
- About: the first row's label is "Version" and its value "Misa <version>", because a row labelled "Misa" on its own page read as the App page's "Misa" group heading.

## Release checks

- cargo test --workspace --locked in a clean copy of the staged sources reported 3140 passed, 0 failed and 96 ignored. The typing subset passed 52 tests.
- cargo build --release --locked and app/build-bundle.sh succeeded. Both the installed app and its window report 0.7.1. The bundle passed codesign --verify --deep --strict.
- The recorder quit via its local control API. The old app moved to ~/.misa-backup-2026-12-25/Misa-before-0.7.1.app. The staged app moved to ~/Applications/Misa.app and started with open. The control API reported Recording again.
- misa doctor reported an encrypted database and no files awaiting encryption. The encryption script reported zero plain databases and zero unsealed files.
- The About rendering test passed and the installed window started with --section about. Visual inspection of the installed window was unavailable.

### Publication

The published tag resolves to 537f97d43aea81552f1ed7b0b88d8a39b5c1c08a. The release is public and stable. The default branch remains at the earlier release.

- git tag -a v0.7.1 -m "misa 0.7.1"
- git push origin writing-help-parity-autosave-chat-models
- git push origin v0.7.1
- gh release create v0.7.1 --verify-tag --title "Misa 0.7.1" --notes-file "$S/notes071.md"

## Open questions

None.
