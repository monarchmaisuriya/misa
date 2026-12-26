# Dictation, missing suggestions and silent failures

## Impact and evidence

Two dictation attempts failed before producing text. In a multiline template, no suggestion appeared at a paragraph boundary. The original model reply was not recorded. The cause of that specific missing suggestion cannot be proved from a screenshot.

| Symptom | Cause | Change and reproduction |
| --- | --- | --- |
| Dictation failed before a call | A downloaded model can still have no loaded instance. Voice read the instance without asking for initialization. The sweep required pending audio. | AudioManager loads once on demand. The cold-start test checks two concurrent requests against a synthetic recording without starting a call. |
| Wrong continuation | A prompt ending with instructions in the document can lead the model to follow them. In three local samples the model generated two headings and one request for records. | Mark the insertion point and request a paragraph continuation. Three further samples produced short continuations. Model output remains variable. |
| Long previews vanished | The renderer rejected the entire text if one word overflowed the only available row. It suppressed labels to avoid covering paragraphs. | AppKit proposes a prefix. The writing service checks the edit and preview, then updates the accepted text and redraws. Native probes at eight heights between 14 and 22 points showed both 8 and 67 character cases after fitting. |
| Errors went unseen | Shortcut failures only wrote logs. Inline refusals could be offscreen. | Separate nonactivating panels handle shortcut and menu failures. The window receives failed requests and marks local validation errors explicitly. |

Evidence: before changes, crates/misa-engine/src/voice.rs:208-223,350-362, crates/misa-audio/src/audio_manager/manager.rs:232-258,464,1341, crates/misa-engine/src/writing/overlay.rs:669-735. Reproduction used the public example template, a local model, a 680 point test field and a synthetic spoken phrase. No user audio is part of the fixture.

## Prevention and ownership

The audio manager owns model loading. Failed downloads release their claim. The next call can retry. A disabled model fails before opening the mic. The shortcut worker discards unconfirmed recordings at timeout and on shortcut removal. It checks the target again before paste. The latest completed shortcut transcript remains in memory for Copy Last Dictation. Cancelled clips and Chat do not enter this slot.

The writing service owns visibility and acceptance. A row with no room for a whole word remains empty. Mid-line text, duplicate headings and stale results remain protected. A usable model reply is not guaranteed. The window owns error presentation. The browser check simulated repeated failed saves, validation and a confirmation. It did not exercise every third-party action or a physical microphone.

## Verification

Run the workspace tests. For the ignored speech test, provide a mono 16 kHz little-endian f32 speech fixture containing “weekly report” with MISA_TEST_SPEECH and cache the large v3 turbo quantized model. Run cargo test --locked -p misa-audio --lib dictation_ -- --include-ignored. Use Settings > App > Shortcuts > Try dictation for a live check. Rollback after saving Auto or Toggle requires selecting Hold before installing the previous bundle.
