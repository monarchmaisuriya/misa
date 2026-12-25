# Compact writing actions, clear suggestions and complete Quit

- Date: 2026-12-25 23:11
- Status: released, 0.7.4
- Repo: misa-compact-writing, branch compact-writing from c1fcea2
- Subagents: independent plan and diff checks

## Context and problem
A writer needs a short list of actions, legible typing and one way to quit Misa. The current list takes over the editor. The screenshot shows suggested text painted across typed words. The Dock helper outlives the menu.

## Goals / Non-goals
Fit More in 336 by 288 points. Keep filter, preview, list navigation, status, results and Escape. Leave the other popup sizes alone. Preserve inline completion in clear space. No changes to model choice, recording storage or shortcuts.

## What is true today
The popup builder gives every mode 560 by 420 points [verified: crates/misa-window/src/main.rs:104-115]. A selected row repeats the group and mounts a hidden scroll target [verified: crates/misa-window/src/pages/popup.rs:640-713].
The key reader queues edits before a delayed read, while streamed answers redraw using the old field [verified: crates/misa-engine/src/writing/service.rs:265-277,535-545,649-663]. Inline layout checks available width without accounting for existing text to the right [verified: crates/misa-engine/src/writing/overlay.rs:650-657]. The screenshot alone cannot distinguish stale geometry from a stale answer.
Menu Quit forwards to the recorder only. The same recorder stop also serves automatic permission restart [verified: crates/misa-engine/src/menu_bar.rs:59,149 and crates/misa-engine/src/tray_menu.rs:339-345]. Multiple helper processes survived recorder replacement in local checks.

## Options considered
| Choice | Selected | Rejected |
|---|---|---|
| Menu | Single search header and six or seven rows | Shrinking all popups clips other workflows |
| Suggestions | Invalidate pending draws on input and use a separate label over occupied text | A pixel offset fails with different fonts |
| Quit | Normal termination of this bundle's helpers from explicit menu Quit | Stopping all matching process names risks other builds |

## Decision
[decided] Use a compact action palette, preserve focus and escape, invalidate obsolete presentation before the next field read, and keep automatic restart separate from menu Quit.

## Cost and scope
Estimated minutes best/likely/worst for menu 3/6/10, typing 3/6/12, Quit 2/4/8 and release 6/10/18. Native test setup is the largest uncertainty. Cut extra samples first.

## Design
Single search row with accessible close, small icons, one active row, compact preview. Keep disabled, loading, failure, empty and long results reachable. Use existing themes. Suppress stale completion presentation and acceptance across key events including streamed answers. Keep result cards and toolbar independent. Target helper identity and bundle path. Log refused termination. No force quit, persistent state, new dependencies, data collection, public API or schema changes.

## Risks and mitigations
| Risk | Impact | Check |
|---|---|---|
| Smaller panel clips results | High | Keyboard, overflow, no match and long text |
| Delayed redraw overlaps typing | High | Force input between read and draw |
| Closing another copy | High | Reject unrelated paths and verify menu Quit |

## Acceptance criteria
Given selected text, More opens a compact keyboard-accessible list. Given a new edit, a queued old suggestion cannot draw. Given occupied text, do not paint over it. Given explicit menu Quit, both recorder and owned helpers exit. Closing a window alone leaves the recorder running.

## Rollout and rollback
Follow docs/release.md. Clean workspace tests, dependency checks, signed local install, encryption checks and native checks before publishing. Keep 0.7.3 for rollback if startup or recording fails. Avoid closing unsaved user work for tests. Release publication remains visible after rollback.

### Approved actions
- [x] Install 0.7.4 in ~/Applications/Misa.app and preserve the stopped recorder.
- [x] Publish v0.7.4 from compact-writing (once). Leave main unchanged.

### Parked
None.

## Parts
| Change | Files | Proof |
|---|---|---|
| Palette | crates/misa-window/src/main.rs, pages/popup.rs, pages/popup_tests.rs, stylesheet and generated assets | Render tests, native sample |
| Suggestion | crates/misa-engine/src/writing/service.rs, overlay.rs, tap.rs as needed | Stale draw and occupied line tests |
| Quit | crates/misa-engine/src/menu_bar.rs, window_launch.rs | Target tests and native quit |
| Release | README.md, Cargo.toml, Cargo.lock | Signed bundle and tag |

- [x] Behavior checks
- [x] Release checks

## Independent check
The clean checkout used the local release commit. Independent checks identified stale reads, late replies, full-height fields and helper exit refusal. Keep the last key in a burst behind the same settling interval. Revoke acceptance until a visible panel is reported. Use normal termination and log a refusal. Avoid automatic restart and recorder-only shutdown paths.

## Changes made
Reduced the action menu to a single search header, icon rows and a one-line selection. Added edit tracking and an occupied-field label. Explicit menu Quit asks only matching helper apps to terminate. The recorder was already off, so preserve its state during installation.

## Open questions
None.

## Release verification

- [verified: clean archive of 8a466bb, cargo test --locked --workspace] 3,157 passed, 0 failed, 96 ignored. The occupied-field and obsolete-answer tests passed. The original Paseo overlap was not reproduced live.
- [verified: native test with synthetic selection] The 336 by 288 point menu showed seven rows. Eight Down presses selected lowercase. Searching for sho left Shorten. Escape closed the popup.
- [verified: isolated native probe of quit_windows] Both the main helper and popup exited. The live recorder menu was not clicked.
- [verified: release scripts] 15 bundle checks passed. Name and recorder dependency checks passed. All 262 licence blocks matched. The scan reported 14 existing advisories in 1,084 packages, unchanged from 0.7.3.
- [verified: misa --version, codesign and encryption checks] Signed 0.7.4 installed with 0.7.3 backed up. Zero plain databases and zero unsealed files.
- [verified: git ls-remote and gh release view] [v0.7.4](https://github.com/monarchmaisuriya/misa/releases/tag/v0.7.4) points to 8a466bb. Main stayed at edfd0f8.
