# Inline suggestions, shortcut checks and window appearance: plan

Date: 2026-12-25

## Task brief

- **Goal.** Writing help looks and behaves like the reference product it is modelled on (credited in `THIRD_PARTY_LICENSES.md`): the suggestion is grey text that continues the line at the caret. Every global shortcut either works or says why it does not. The window has icons, motion and appearance settings, and consistent spacing.
- **Problem.**
  1. The dictation shortcut Control+Option+Space opens the Finder search window. macOS owns that key combination on this Mac: `com.apple.symbolichotkeys` entry 65 is enabled with key code 49 and modifiers 786432 (Control + Option) [verified: `defaults read com.apple.symbolichotkeys AppleSymbolicHotKeys`]. Carbon registration still succeeds, so Misa logs the shortcut as registered and shows no fault [verified: `crates/misa-engine/src/shortcuts.rs` `sync`; today's log has 7 "dictation: shortcut ctrl+option+space" lines and no "taken" line].
  2. The suggestion is a bordered, shadowed panel with 13 pt text under the caret [verified: `crates/misa-engine/src/writing/overlay.rs`]. In apps that give no caret bounds the caret falls back to the whole field frame, so the panel sits at the field corner [verified: `crates/misa-a11y/src/typing/macos.rs:100-116`].
  3. Writing help never asks Electron or Chromium apps to build their text tree, so caret bounds are often missing there [verified: no `AXManualAccessibility` write under `crates/misa-a11y/src/typing/`].
  4. The dictation shortcut is one of three fixed choices [verified: `crates/misa-config/src/user_config.rs:334-340`].
  5. The window has no appearance settings (`window.json` holds only `sidebar_collapsed`) and few transitions; a note in Settings > Maintenance has no padding.
- **Done means.**
  - A shortcut equal to an enabled macOS system shortcut is not registered; the window names the system shortcut that owns it.
  - Dictation takes any key combination, recorded in the window. Old stored names still load.
  - A suggestion draws as text with no box, sized from the caret height, at a set opacity, continuing after the caret; it fades in. When the caret is only estimated it draws as a plain filled label under the field.
  - Electron and Chromium apps are asked for their text tree once per process.
  - Opacity, text size, style (inline or label), accept-key hint and fade are settings with controls.
  - The window has theme, accent, text size, density and motion settings; controls carry icons; page and control changes animate unless motion is reduced.
  - All tests pass; a signed bundle builds.
- **In scope.** `crates/misa-engine/src/shortcuts.rs`, `voice.rs`, `popups.rs`, `writing/overlay.rs`, `writing/service.rs`, `routes/control.rs`; `crates/misa-config`; `crates/misa-writing/src/settings.rs`; `crates/misa-a11y/src/typing*`; `crates/misa-window`.
- **Out of scope.** Matching the host app's font family, mid-line redraw of the host's text, background sampling from screenshots, wavy typo underline. Each needs measurement in real apps; they follow once the inline text is seen working.
- **Constraints.** No feature is removed. macOS only. No source project is named in code. Tests never send keys to real apps or read real field content.
- **Assumptions.** An entry missing from `com.apple.symbolichotkeys` is treated as not clashing, because macOS stores only changed entries and the built-in defaults differ per release.

### Approved actions

- [ ] Commit on branch `inline-suggestions-shortcut-checks-appearance`
- [ ] Push that branch

### Parked

- Fast-forward `main` on GitHub, tag and publish a release, replace the installed app.

### Decision log

- Clash check reads the system preference instead of a fixed table: the table differs per Mac (this Mac has a non-default entry 65).
- A clashing shortcut is left unregistered and reported, not silently moved to another key: the stored setting stays what was chosen.
- The caret is read from the character before it first: a zero-length range is not answered by many apps.

## Design

```
key setting --> clash check (system shortcuts) --> register (Carbon)
                    | clash                           | ok / taken
                    v                                 v
              status per shortcut  <------------------+
                    |
                    v
        control settings answer --> Settings page shows the owner   <-- new
```

```
focused field --> caret: char before (trailing edge) -> zero-length range
                         -> estimate from the field frame (marked estimated)   <-- changed
              --> overlay: exact caret  -> clear panel, text at caret line     <-- new
                           estimated    -> plain label under the field         <-- new
```

## Parts

1. Shortcut clash check, status, free dictation key (engine and config).
2. Caret order, estimated flag, Electron text tree request (misa-a11y).
3. Inline overlay and its settings (engine writing, misa-writing).
4. Window: shortcut status and recorder, overlay settings, appearance settings, icons, motion, spacing.
5. Tests, bundle, fresh-reader check.
