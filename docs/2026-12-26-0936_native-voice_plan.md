# Faster dictation and native feature coverage

## Brief
Keep dictation inside Misa. Reduce time from key release to insertion, preserve recognition quality and cover the Handy 0.10.3 workflows in the [inventory](2026-12-26-0902_native-dictation_research.md). Keep the existing shortcut, avoid simultaneous recorders and leave private history off unless enabled. No standalone Handy installation.

## Diagnosis and checks
The shortcut calls stop before invoking the model (crates/misa-engine/src/voice.rs, record and MisaSpeech). Cold loading, session creation and language detection sit after key release. In crates/misa-audio/src/transcription/whisper/batch.rs, language_runs measures the full clip and then can measure the identical range again. A single fixed language may not require detection. Measure the same synthetic clip with the cached model before and after changes. Distinguish cold preparation and warm inference. Reject shortcuts that silently change the model, skip language selection or clip speech.

## Plan
1. Benchmark model load, session setup and repeated inference. Remove redundant computation. Let recording and model preparation overlap. Test rejection, cancellation and recognition.
2. Map setup, model selection, live feedback, processing, import, recovery and history to the feature inventory. Keep downloads explicit. No external text submission by default.
3. Review the diff independently. Run targeted and workspace tests, bundle checks and local smoke checks. Verify the installed version, shortcut and recording state after an approved restart.

## Approved actions
- [x] Isolated native-voice branch from editor-fit, the version in use. The default branch is twelve commits behind it.
- [ ] Publish v0.7.7 and replace the installed bundle only with exact approval.

## Parked
The implementation uses native components only. Separate build work covers history, controls and models. Do not install or embed Handy. The release target is v0.7.7 from native-voice, with local replacement and restart after checks.

## Decision log
The existing model and test fixture remain fixed for comparisons. Synthetic audio avoids collecting microphone input. A measured difference on one utterance does not establish speed across devices or equivalence to another model.

## Coverage and acceptance

| Current gap | Owner and intended behavior | Acceptance |
|---|---|---|
| Slow release | Audio manager prepares while recording. Whisper measures only distinct ranges. | Lower median of five warm trials and unchanged words. Check single, automatic, multilingual, split and quiet input. |
| Setup and device | Dictation settings guide shortcut, microphone, permission and trial. | Test device selection, permission refusal, practice and cancel. |
| Models | Model manager shows languages, local status, download and selection. | Test unavailable model, cancel and successful local inference. |
| Live feedback | Voice panel shows level, working and text for streaming models. | Check transitions with synthetic sound and cancellation. |
| History | Opt-in archive with play, import, copy, favorites, retry, delete and export. | No default recording retention. Reopen and check cleanup and export. |
| Output | Voice processing applies selected vocabulary, fillers, translation and paste preferences. | Confirm unchanged default delivery and refusal if focus changes. |
| Failures | Window and shortcut show actionable feedback. | Trigger failures without sending content to outside services. |

Review decision: preserve exact ranges, recheck current model at stop and keep session use on the recording worker. Roll back by restoring the previous signed bundle. Keep the previous data format readable. A full parity claim requires every workflow to pass.

## Review and verification

- Cold work now starts when the microphone opens. The manager keeps one loaded engine. A final session is created on the worker. No microphone stays open between dictations.
- The initial comparison used the same 16 kHz synthetic weekly-report phrase, a cached quantized Whisper Large V3 Turbo model, and English plus Hindi. Five session creation plus recognition times in milliseconds were 1790, 1741, 1733, 1729, 1731 before the language change and 1279, 1168, 1168, 1165, 1171 after it. The medians were 1733 and 1168. This isolates a duplicate language pass, not a measurement of shortcut-to-paste time or another application. Both runs recognized the expected words. Concurrent builds can overwhelm this improvement.
- To repeat with the local model, set MISA_TEST_SPEECH to a 16 kHz mono f32le recording containing “weekly report”. Run cargo test --locked -p misa-audio --lib dictation_from_cold -- --ignored --nocapture. The test also interrupts a draft and verifies the final phrase. The waveform and recent excerpt are separate. The draft is opt-in because it competes for inference time. The interrupt cannot skip an already executing language check.
- Review found a consent race, a cancel-before-upload race and potential loss on unstar. Capture the consent generation before opening the microphone and require it again when writing. Reserve import jobs before upload and verify the reservation before commit. Require confirmation for destructive changes. The recorder rejects mismatches. The history tests cover these paths on temporary files.
- Review also found that English filler stripping can corrupt other languages. Both filler stripping and live text are opt-in. Vocabulary rejects null characters before reaching the native library. A preview cannot commit a result or run alongside its own final transcription.
- The voice route test double now accepts the same preferences and cancellation token as the real recognizer. The browser check used rendered settings and catalog samples with simulated recorder values. It did not capture real speech.
- Remaining differences from the inventory include additional model families, true streaming, alternate post-process providers, advanced sound routing and debug controls. Local rewriting uses Ollama. Model changes require restart. Imports are limited to 30 minutes. Cancel during import blocks committing the result but does not interrupt model execution.
