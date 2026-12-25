## RCA: Repeated headings and detached suggestions

**Bottom line.** A model reply could copy the next heading. The earlier overlap protection also moved useful previews below a whole document. The shared suggestion engine and renderer now use the following text for separate purposes.

**Status.** Fixed in 64e99ef. See the suggestion-fit plan for release verification. No user input needed.

- **Impact.** A repeat appeared under a multiline field. No evidence of acceptance in the original incident. Frequency and the exact model input are unknown.
- **Timeline.** The line-end trigger predates 0.7.4. Version 0.7.4 treated every nonblank suffix as occupied. The failure was reproduced with an exact simulated cursor and a fixed reply.
- **Trigger.** The current line ended after “today”. A blank line and an existing heading followed.
- **Mechanism.** The prompt included later paragraphs. Reply filtering looked backward only. The renderer checked all later text to decide where to draw. A suggestion could therefore match the next paragraph and appear far from the caret.
- **Cause.** No shared check enforced that a candidate added text at the join. Logical text after the cursor was treated as physical space on its row.
- **Correction.** Short prompts stop the following context at the current line. The engine retains the full captured suffix for comparison and waits for complete replies before existing text [verified: crates/misa-writing/src/suggest.rs:83-118,152-187,358-391]. A precise cursor before later paragraphs gets one visible row or no automatic preview [verified: crates/misa-engine/src/writing/overlay.rs:167-192,682-690]. The tap and service check the displayed revision [verified: crates/misa-engine/src/writing/tap.rs:184-196 and service.rs:185-191,420-445,630-635].
- **Detection gap.** Independent tests of prompt content and label placement never exercised the join. The replay now checks the heading, partial acceptance, changed heading level, a draft and a distinct continuation. The native renderer was tested separately with synthetic bounds.
- **Recurrence test.** Can the same fixture offer or insert that heading? No. The replay emitted no show or insert effect on two runs. A valid continuation remained eligible inline. The renderer showed the fitting continuation and explicit label. It hid the narrow, estimated and same-row cases in the tall fixture.
- **Limits.** This compares nearby text, not semantic equivalents. Editors can report incomplete text or incorrect coordinates. The original session was not replayed in a real editor.
- **Prevention.** Desktop maintainers should run the heading and preview tests on each release. Check both keys against a real multiline editor when investigating new reports. Do not record private typing for diagnosis.

## In plain terms
A following paragraph matters when deciding what to suggest. It does not occupy the empty space next to the cursor. The two decisions now use different checks.
