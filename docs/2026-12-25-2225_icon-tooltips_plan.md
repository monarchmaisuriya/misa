# Misa tooltips for icons without visible names

- Date: 2026-12-25 22:25
- Status: released with the native visual check outstanding
- Repo: misa-icon-tooltips. Files listed in Parts.
- Subagents: independent plan and diff checks.

## Context and problem

People selecting text in another app need to know which action a symbol runs without clicking it. The same need applies to the rest of the Misa interface. Preserve focus in the editor, existing shortcuts and accessible names.

## Goals / Non-goals

Check on 2026-12-25. Every icon-only action in the writing bar, menu bar and desktop window should expose its action on hover. Zero actions fired or focus changes from hovering. Include status symbols without adjacent explanations. Exclude decorative icons, platform controls, visible labels and other apps. No tooltip library, new setting or text collection.

## Confirmed brief

Ship Misa 0.7.2 from a separate branch based on the 0.7.1 release plus its verification record. The default branch lacks that release [verified: git rev-list HEAD...origin/main, two commits ahead]. Check the native panel, rendered controls, suite, bundle and recording health. Keep a local backup.

### Approved actions

- [x] Tag and publish v0.7.2 on the Misa repository from icon-tooltips (once).
- [x] Install the signed bundle at ~/Applications/Misa.app and restart Misa (standing).

### Parked

No protected branch changes. Keep the backup and this plan.

## What is true today

- The selection bar is a nonactivating panel. Its icon buttons already set their tooltips from action titles. Panel creation does not opt in to background tooltips [verified: crates/misa-engine/src/writing/overlay.rs:377-389,537-540]. The SDK documents the setting in AppKit NSWindow.h:499.
- The status item sets an image without a tooltip [verified: crates/misa-engine/src/menu_bar.rs:167-169].
- Shared buttons pass through optional titles and suppress pointer events when disabled [verified: crates/misa-window/src/ui/button.rs:82-102]. The beat controls and writing removal buttons supply accessible names alone [verified: crates/misa-window/src/pages/settings.rs:1434-1447, crates/misa-window/src/pages/writing.rs:1050-1054,1201-1204,1376-1379].
- The sidebar delete action renders a name without a title. The sidebar trigger includes a shortcut [verified: crates/misa-window/src/ui/sidenav.rs:582, crates/misa-window/src/sidebar.rs:120-121,195-198].

## Options considered

| Check | Existing system tooltips | Custom floating tips |
|---|---|---|
| Fit | Use action names in both renderers | Rebuild positioning and dismissal twice |
| Cost and risk | Small, system controls timing | Higher, can cover controls and steal focus |
| Fails when | Host suppresses tips | Hit testing or screen bounds change |
| Evidence | Existing toolbar and sidebar titles above | Separate native and web controls above |
| Coverage estimate | 9/10 | 7/10 |

## Decision

[decided] Enable inactive tooltips on the panel and use existing title mechanisms at the owning controls. Keep explicit titles first. This avoids a second copy of action text and preserves keyboard navigation.

## Cost and scope

Estimates in minutes (best, likely, worst) are assumptions. Native controls 3/5/10, window 3/6/12, verification and shipping 6/10/18. Total 12 to 40 minutes. The main uncertainty is native hover verification. Drop extra visual examples first, keep behavior checks. No new service or recurring cost.

## Design

Use the orchestrator design, craft and critique guides. Keep existing focus rings and names for keyboard and screen reader access. Hover must not activate buttons. Use the current action name on each render. On icon-sized buttons keep disabled semantics but allow hover. Preserve existing visible text when a symbol is missing. Cover toolbar actions, More, Close, menu status, remove, beat, chat deletion, play and sidebar toggles. Inspect remaining icons for missing names. No new data, permissions, public contracts, migrations, network calls, retries, flags, timers or experiments. Native UI and the existing web view own dismissal and concurrent pointer events. No added logging of user text. Check with local fixtures, installed SDK, Rust tests and signed build.

## Risks and mitigations

| Risk | Likelihood / impact | Check |
|---|---|---|
| Background app hides tips | High / actions unclear | Verify the panel property and hover in a local fixture |
| Disabled button loses hover | Medium / no explanation | Check event targeting and native disabled attribute |
| Duplicate titles | Low / confusing | Render explicit hints and ordinary labeled controls |

## Acceptance criteria

- Given a selection in another app, when an icon is hovered, then its action name appears and the editor keeps focus.
- Given an icon-only window control, when hovered, then its explicit hint or current accessible name appears, even when disabled.
- Given visible text or a decorative icon, when hovered, then no redundant new tip appears.
- Given the menu bar icon, when hovered, then it identifies Misa.

## Rollout and rollback

Local test first. Stop for any failed behavior test. Publish after the signed app starts and recording returns. Restore the 0.7.1 backup if launch or recording recovery fails, then recheck recording. No data change. Publication remains visible even if the local app is rolled back.

## Parts

| File | Change | Why |
|---|---|---|
| crates/misa-engine/src/writing/overlay.rs, crates/misa-engine/src/menu_bar.rs | Edit | Background support and status name |
| crates/misa-window/src/ui/button.rs, crates/misa-window/src/ui/sidenav.rs, crates/misa-window/src/sidebar.rs, crates/misa-window/src/pages/chat.rs | Edit | Shared title rules and rendered tests |
| crates/misa-window/src/pages/settings_tests.rs, crates/misa-window/src/page.rs | Test | Check disabled controls and icon hit testing |
| crates/misa-window/styles/input.css, crates/misa-window/assets/tailwind.css | Update | Keep hover on the named control |
| README.md, Cargo.toml, Cargo.lock, crates/misa-window/assets/tailwind.hash | Update | Discoverability, version and generated style inputs |

### Native
- [x] Verify tooltip eligibility on an inactive panel and a named status icon.

### Window
- [x] Prove the name fallback, explicit precedence, disabled behavior, sidebar deletion, collapsed status dot, Misa reply mark and visible label exclusion with render tests.

### Release
- [x] Run workspace tests, verify the bundle, install and confirm recording. Check the published tag.

## Independent check

Independent, present as is. Goal, accuracy, scope, architecture, sequencing, precision, decision readiness, outcome, quality, cost and clarity pass. Completeness and verification fixes applied, not re-checked. Include the collapsed recording dot and verify hover in a local native fixture. Recovery note accepted. Restore the previous app if recording fails.

## Changes made

- Enabled background tooltips. The local panel fixture reported inactive tips false before and true after, with key false and active false. It exposed Rephrase, Fix grammar, Shorten, Translate, More and Close. The menu button now sets Open Misa menu in crates/misa-engine/src/menu_bar.rs:168.
- Native visual check incomplete. Computerise blocked pointer input to the fixture. To confirm appearance, hover over Shorten while another editor owns the selection.
- Shared buttons derive the tooltip from the accessible name for all three icon sizes. Explicit hints win. The sidebar, Chat reply mark and collapsed status dot have titles.
- Browser hit testing found three icons where the drawing took the hover. The stylesheet now keeps the parent control as the target. All five Chat targets passed. Hover over Chat options left its menu closed. The disabled interval control received hover at 360 and 1024 pixels wide with zero clicks delivered.
- Independent diff check found no additional unnamed actions. Applied the wording change and checked disabled hover. The native limitation remains as recorded above.

## Open questions

None.

## Release checks

- cargo test --workspace --locked in a clean copy of the staged tree returned 3145 passed, 0 failed, 96 ignored. This includes the compiled stylesheet regression test.
- bash scripts/check-names.sh and bash scripts/check-recorder-deps.sh passed. Regenerating licences matched all 262 blocks.
- bash scripts/check-advisories.sh returned 1 with the same 14 documented advisories, 1084 packages checked and no lookup failures. No external dependency versions changed. See docs/release.md for the existing exceptions.
- cargo build --release --locked succeeded. All 15 bundle checks passed. The signed app passed codesign --verify --deep --strict and matched the previous signing requirement.
- Backed up 0.7.1 before installing and launching 0.7.2. Left the existing Chat process alone to preserve any unsent text. The next window launch loads the new controls. bash scripts/check-encrypted.sh returned zero plain databases and zero unsealed files.

- The installed app reported misa 0.7.2. The control state returned Recording with paused false. misa doctor reported the key in the login keychain, an encrypted database and no files awaiting encryption.
- git tag -a v0.7.2 -m "misa 0.7.2" and git push origin v0.7.2 published the tag. gh release create v0.7.2 --verify-tag --title "Misa 0.7.2" --notes-file "$S/notes.md" published the source release using the temporary release notes.
- gh release view v0.7.2 --json isDraft,isPrerelease,url,tagName confirmed a published stable [release](https://github.com/monarchmaisuriya/misa/releases/tag/v0.7.2). git ls-remote origin confirmed the tag resolves to c15b635 and main stayed at edfd0f8.
