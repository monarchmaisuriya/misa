# Bring More forward and place the action bar above text

- Date: 2026-12-25 22:52
- Status: released, full because this changes desktop behavior
- Repo: misa-selection-bar, paths in Parts
- Subagents: independent checks

## Context and problem
In a text editor, More dismisses the action bar without a visible replacement. The bar covers controls below the selection.

## Goals / Non-goals
One visible, active list per More click. Prefer above with an 8 point gap. Keep result cards, ordinary windows and key handoff unchanged. No editor content in launch arguments.

## What is true today
The bar saves the selection and opens the palette [verified: crates/misa-engine/src/writing/service.rs:1002-1006]. The popup starts a raw executable [verified: crates/misa-engine/src/window_launch.rs:49-56]. Three palette processes were inactive. A direct launch stayed inactive behind other windows. With the same installed app and empty data folder, two launches via /usr/bin/open -n gave active true and onscreen windows. The macOS 27.2.1 open manual documents -n and --args. Both placements use place_card [verified: crates/misa-engine/src/writing/overlay.rs:692,720].

## Options considered
| Property | Launch Services | Raise window level |
|---|---|---|
| Focus | Active in two probes | Does not establish keyboard focus |
| Cost | One command, existing app | New window policy, could obscure other apps |

## Decision
[decided] Launch a fresh popup bundle with its existing arguments through macOS. Keep the main window's pipe. Give the bar a separate placement rule using the selection display's visible frame.

## Cost and scope
Estimated minutes best/likely/worst for launch 2/4/8, placement 2/4/8, shipping 6/10/18. Main uncertainty is Keychain approval. Keep the native probe even if extra samples are cut.

## Design
Keep popup keyboard focus, Escape and blur handling. Check command failure. Each launch gets its own process. No new data, contracts, dependencies, permissions, migrations, timers or changes to controls. Use existing anchor fallback without selection bounds. Clamp to the visible display if neither side fits.

## Risks and mitigations
| Risk | Likelihood and impact | Check |
|---|---|---|
| Existing Chat receives request | Medium, list missing | Fresh instance with Chat running |
| Menu bar covers selection actions | Medium, unreachable | Test visible top boundary and negative origins |

## Acceptance criteria
Given an open main window, More opens an active palette without a key argument. Given space above, place the bar above. At the top use below. Keep result cards below when possible.

## Rollout and rollback
Test locally, back up 0.7.2, install the signed bundle, verify recording before publication. Restore the backup on launch failure. A published release remains visible.

### Approved actions
- [x] Install 0.7.3 at ~/Applications/Misa.app and restart the recorder (standing).
- [x] Tag and publish v0.7.3 from selection-bar (once). Leave main unchanged.

### Parked
None.

## Parts
| File | Change | Proof |
|---|---|---|
| crates/misa-engine/src/window_launch.rs | Popup launch | Command arguments and live foreground probe |
| crates/misa-engine/src/writing/overlay.rs | Placement | Above, fallback, edges and result card tests |
| Cargo.toml, Cargo.lock, README.md | Version and behavior | Workspace and signed install |

- [x] Launch and placement tests
- [x] Release checks

## Independent check
Accepted the independent findings. Verify More with synthetic selected text and Chat open, the filter, Escape, and the selection and snippets popups. Check selection on a different display. Follow docs/release.md for clean suite, licences, advisories, bundle, recorder dependencies and installed encryption counts. Restore the backup if recording cannot recover.

## Changes made
- Launch through the new instance command. The active app probe returned true. With synthetic data and Chat running, the action list received the selection, filtered to Uppercase, and closed on Escape. Selection and snippets also opened active and closed on Escape.
- Updated README and added the [diagnosis](2026-12-25-2259_selection-bar_rca.md). The independent diff check identified partially offscreen selections. Added largest-overlap fallback and verified the failing case. Seven toolbar tests passed with cargo test --locked -p misa-engine --lib the_toolbar_.
- The initial concurrent workspace run hit a 30 second search timeout. The unmodified pagination test passed in 1.62 seconds alone and in the final clean workspace run. The cause of the initial timeout is unconfirmed.
- Regenerated licences matched all 262 blocks. The advisory scan returned 1 with the same 14 advisories as 0.7.2 across 1084 packages. No third-party dependency changed. See docs/release.md for existing exceptions.
- cargo build --release --locked succeeded. The signed bundle passed all 15 checks and codesign --verify --deep --strict.

- Final clean cargo test --locked --workspace returned 3148 passed, 0 failed and 96 ignored. Name and recorder dependency checks passed.
- Backed up the previous app and installed 0.7.3. The recorder reported Recording. bash scripts/check-encrypted.sh reported zero plain databases and zero unsealed files.
- On a 1512 by 982 point display the installed toolbar appeared eight points above a synthetic selection. The first post-click sample caught a different foreground app. A fresh selection and More click with Chat open showed the selected text, Rephrase and Shorten. Typing sho filtered to Shorten. Escape returned focus to the test editor. Multiple displays were tested by geometry, not physical hardware.

- git tag -a v0.7.3 -m "misa 0.7.3", git push -u origin selection-bar and git push origin v0.7.3 published commit 3d0a9c0. The remote tag resolved to that commit and main stayed at edfd0f8.
- gh release create v0.7.3 --verify-tag --title "Misa 0.7.3" --notes-file "$S/notes.md" used the temporary release notes. gh release view v0.7.3 --json isDraft,isPrerelease,url,tagName confirmed a [published stable release](https://github.com/monarchmaisuriya/misa/releases/tag/v0.7.3).

## Open questions
None.
