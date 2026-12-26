# Native dictation extensions

## Brief and acceptance
The shortcut should support two additional local engines, continuous speech, routed feedback and optional text editing providers. See the [research](2026-12-26-1006_voice-stream_research.md). The existing shortcut, chat and meeting paths must keep working. Preserve old preferences and local defaults. No Handy installation or code reuse, automatic cloud requests or new recording store.

## Build and risk
1. Add a signed Swift helper to the macOS bundle. Feed incremental microphone samples to one analyzer. Confirm a partial before release, then exactly one final transcript from synthetic audio. Include the tail, import and short clips. Cancel must stop the child, discard output and prevent paste. Bound stalled processing. Keep Whisper independent of native model selection.
2. Extend the existing settings editor with model and language, explicit download, feedback output and volume, optional mute, and rewriting providers. Verify old settings load. Prevent stale install results and unapproved network requests. Verify restoration on every exit with simulated devices. Use synthetic provider responses and leave credentials outside the preferences.
3. Review the changes independently, resolve findings and run workspace, browser and signed bundle checks. Verify shortcut and recording after restart. No time target overrides privacy or cancellation. Estimate 10-30 minutes per parallel component plus 5-15 minutes for integration and checks.

## Decisions and rollback
The recorder owns capture and commits. The helper owns only speech recognition. This isolates new system frameworks from older Macs. A separate provider owns transport. The default remains Whisper because language packs vary across machines. The settings editor owns the selection and existing error surface. Keep a backup of the prior application. Before downgrading, set aside the updated preferences because older builds reject new keys.

## Approved actions
- [x] Build on voice-stream from native-voice (946d97b), thirteen commits ahead of origin/main. Parallel speech, routing and provider work. Local language downloads, optional routing and opt-in external editing.
- [ ] Publish v0.7.8 from voice-stream, replace ~/Applications/Misa.app and restart after checks.
## Parked
No release before checks. Live paid services and changing the user's sound settings are outside automated verification.

## Review and decisions
- [x] Keep previews independently opt-in. The analyzer receives every new sample even with the overlay hidden. Retain the last segment after key release. The streaming test requires a partial before EOF and the expected final words.
- [x] Reject duplicate device names at capture, including devices connected after setup. Release mute through pipe closure instead of depending solely on recorder cleanup.
- [x] Cancel a native import when its reservation disappears. Revoking history invalidates the reservation. Tests cover the pending job and a subsequent job.
- [x] Clearing a sharing grant resets editing to local with no model. On dispatch, compare the saved settings again after reading Keychain. The revocation test covers a pending transcript.
- [x] Use the same signed helper for optional Apple Intelligence rewriting. Send instructions over stdin to avoid putting text on the command line. The initial helper test exposed a hang on empty input. Read the first buffer before starting analysis. Empty and silent input must return empty text.
- [x] Compile checks caught moved and immutable UI values and incompatible input errors. Fix ownership at the language control and use the pipe's I/O error type.
- [x] Release checks passed. The workspace suite passed 3,236 tests with 98 ignored. The separate signed streaming test passed. The 14 existing advisories are listed in the release checklist.
- [x] A cancellation regression test exposed a shared reservation cleared by unrelated settings changes. Bind it to the data folder, job and history generation. Both cancellation and history opt-out now check the folder. Reproduced with two temporary folders before the fix. All eight history tests passed after it.
- [x] Browser checks of the rendered editor covered the language picker, check and download actions, feedback and mute controls, and unavailable input warning. Tests used synthetic audio and no private transcripts.
