# Complete local dictation workflows

## Brief and acceptance
Long speech must keep completed words on automatic stop or input failure. Explicit cancellation discards the recording. Preserve the existing shortcut, current defaults, local processing and opt-in history. Use the archive’s 30-minute capacity as the new shortcut safety stop. Do not change chat or meeting limits. No third-party dictation app installation. See the [diagnosis and research](2026-12-26-1030_voice-complete_research.md).

## Implementation and checks
1. Separate dictation speech checks from call processing. Confirm recognition of the quiet synthetic sentence, rejection of silence, pause-based segmentation, recovery, and cancellation. Bound microphone buffers. Use one final paste only.
2. Package a separate model runner for Parakeet, Nemotron, Canary and Cohere. Check model fingerprints, actual recognition, errors and signing. Model downloads must be explicit.
3. Add voice detection, optional warm microphone and AirPods routing. Confirm stop, stale input, no idle storage, and permission behavior without recording private speech.
4. Add a separate optional edit shortcut, prompts, custom endpoints and model discovery. Test against synthetic responses, service changes and revoked permission. Preserve keys in Keychain.
5. Save originals, edits and the prompt with history enabled. Test legacy entries, consent changes and retention. Preserve final-only copy and export.
6. Review independently, resolve findings, verify workspace and release bundle, then verify installed shortcut, recording and encryption. Allow 10-25 minutes per parallel component and a full build. Keep the previous bundle for rollback. New preferences need to be set aside before downgrading.

## Approved actions and decisions
- [x] Work in voice-complete from v0.7.8. Parallel model, input, editing and coordinator work. Clear only the idle shared Rust incremental cache. Install local test models.
- [x] Publish v0.7.9 and replace the local Misa bundle after checks. No changes to main.
## Parked
Live paid providers and physical audio switching are outside synthetic checks. Record any verification gaps before release.

## Review and verification
- Slow recognition used to block the live shortcut loop while the microphone stayed active. Stop on backlog before removing any more audio. Wait only after capture has ended. The busy-worker test covers this with a blocked channel.
- A helper that stopped during finalization could discard completed text. Drain results through shutdown and keep the latest nonempty draft for manual recovery. A test helper writes a partial after end of input and then exits unsuccessfully. Recovery never pastes that draft automatically.
- Compare saved microphone settings during the idle interval. Resolve the closed-lid device again when attaching a new recording. Idle input has no recording buffer. Live hardware switching remains untested.
- The rewrite model field queries an allowed provider on first focus. Keep explicit refresh and manual entry for providers without a list endpoint. Loopback tests check the request method and refusal of redirects. No paid provider was exercised.
- Opt-in history persists original words, the successful edit and instructions together. Retrying replaces the text and clears stale rewrite metadata. The retry test shares a single reservation with the file import test because only one transcription can run.
- Signed local model tests used 16 kHz and 96 kHz speech, silence, and repeated sentences. All four engines returned one final result with all 30 phrases in a 134-second synthetic clip. This checks continuity, not real-world accuracy.
- WebKit layout checks found no horizontal overflow or controls beyond the viewport at 600 and 920 pixels. The quiet synthetic test procedure is in the research file.
