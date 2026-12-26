# Dictation, in-document suggestions and failure feedback

## Scope and diagnosis
- A shortcut should transcribe from a cold start without a previous call. The model cache and the loaded engine are distinct. The shortcut and chat read an empty engine. Startup only loads it for calls or pending recordings. See the companion research and crates/misa-engine/src/voice.rs:350-362.
- A continuation should fit on the cursor row above later paragraphs. The native measurement test with a 680 point field and 320 points used accepted 8 characters but rejected 67 at all eight heights from 14 through 22 points. The renderer checks the whole answer and blocks fallback to prevent covering later text. [verified: crates/misa-engine/src/writing/overlay.rs:669-733, native fit_probe] The actual rejected reply in the screenshot is unknown.
- A failed action should explain what happened even outside Settings. Shortcut failures only log and window errors can be offscreen. [verified: crates/misa-engine/src/voice.rs:208-224, crates/misa-window/src/parts.rs:121-127]

## Changes and checks
1. Share model initialization across call, sweep and dictation. Serialize against option changes. Test disabled, cold start and reuse with synthetic speech.
2. Offer Auto, Hold and Toggle. Keep existing shortcuts and hold behavior on upgrade. Show a cancellable status while recording, processing feedback and failures. Test short and long taps, second press, cancel and errors. Keep microphone audio transient.
3. Show dismissible errors for window actions and separate native feedback for menu and global shortcuts. Check repeated errors, no focus theft, and success without an error. No new network or cloud processing.
4. Return measured whole words to the suggestion state before arming accept. Test stale replies, rejected repeats and exactly what Tab accepts. Do not touch saved templates.
5. Independent review, fix findings and run the workspace and release checks. Publish v0.7.6 from editor-fit and replace the local 0.7.5 bundle with a restart only after checks pass. Select Hold before rolling back to the previous bundle. No main branch writes.

## Parity and decisions
The companion inventory defines the target. Track gaps in onboarding, live results, model catalog, history, output settings, advanced controls and post-processing. No second installation, persistent dictation archive, silent network processing or new permission grant. Extra storage and cloud processing change privacy and require separate consent. Defaults should preserve existing users' microphone behavior. Keep validation visible at the field as well as in a popup.

## Parked
No approval needed for the named release and local installation. Assess gaps against the inventory during review.

## Review decisions and acceptance boundary

| Capability | Native path and release check | Remaining gap |
| --- | --- | --- |
| Shortcut and recording | Exercise Auto, Hold, Toggle, cancellation, timeout and visible feedback. Recheck the target after recognition. | Live partial text requires a streaming engine. |
| Local models, language and microphone | Test a cached Whisper model from an empty manager including simultaneous access. Keep refresh under the same lock. | Extra backend families, live model catalog and per-device profiles require additional integrations. |
| Setup and practice | Use existing settings, show model failures at start and test an example phrase. | A guided first-run flow and practice editor need separate UI work. |
| Delivery and cleanup | Keep clipboard restoration. Test focus changes and cancellation. | Other paste methods, filler preferences, model prompts and advanced debugging are separate controls. |
| History and imports | No persistence of microphone clips on upgrade. | An opt-in archive, stars, import, reprocessing and export need storage and retention decisions. |
| Errors | Exercise native shortcut failures and dismissible window feedback, including asynchronous recording and playback failures. | Audit surfaces that bypass action results. |
| Writing | Tie fit to the current edit and preview. Check that a stale measurement cannot change the accepted text. | Suppress when even the first word does not fit. |

The release fixes the broken paths and adds native gestures. Full feature parity remains open until the remaining column is empty. The explicit release approval covers v0.7.6 and a local restart.

## Changes made
The practice field is only available while the recorder runs. Copy Last Dictation retains one completed shortcut transcript in memory until replaced or quit. The recorder rechecks the field and selection before paste. Losing the shortcut or reaching the limit cancels the clip. Confirmation prompts have no failure marker. The speech model download claim ends when the worker exits, including failure. To downgrade, select Hold before replacing the bundle. The old parser rejects the new mode key. Returning to Hold removes it.
