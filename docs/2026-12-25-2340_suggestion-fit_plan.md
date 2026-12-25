# Suggestions that fit the current edit

- Date 2026-12-25 23:40
- Status done, full for desktop behavior
- Repo misa-suggestion-fit from 211bf89. Independent plan and diff review.

## Context and problem
A writer editing a multiline template sees its next heading duplicated under the field. A fixed replay reproduced both even with exact coordinates.

## Goals and non-goals
Zero duplicate show or insert effects on the heading fixtures. Keep valid continuations inline with room. No per-app fixes, new dependencies, data changes or promise of semantic accuracy.

## What is true today
The engine checks only earlier text [verified: crates/misa-writing/src/suggest.rs:105-142]. The entire suffix blocks inline placement [verified: crates/misa-engine/src/writing/service.rs:1290 and overlay.rs:165-172,719]. The renderer can wrap across rows [verified: overlay.rs:661-707].

## Options considered
| Choice | Coverage | Cost and risk |
|---|---|---|
| Shared validation and one-row rendering | Both causes | Some suggestions withheld |
| Prompt alone | Cannot block an injected echo | Low effort, placement still wrong |
| Simulate reflow | Could move existing text visually | High risk with fonts and wraps |

## Decision
[decided] Keep the suffix for validation. Only include the current line in automatic completion context. Block matching continuations including changed Markdown heading depth. Check streams, final answers, typing through and word acceptance. Hide a withdrawn partial. Keep long draft context.

## Cost and scope
Estimates in minutes, best/likely/worst. Validation 4/7/12, layout 4/7/12, release 6/9/15. Total 14 to 39. Budget 40, driven by compilation. Defer optional visual polish first.

## Design
Use the read already available. Separate same-line text from later paragraphs. Never paint over same-line words. For later paragraphs use one row at an exact cursor inside the field. Hide automatic inline suggestions that cannot fit safely, with acceptance disabled. Preserve requested label style and explicit previews. Preserve the existing label for mid-line text only when near the cursor for automatic inline use. Keep privacy, stale-edit and timeout checks. Empty tail keeps normal wrapping. No new auth, network, persistence, migrations or retries. Tests and visible output are the signal. No typing in logs.

## Risks and mitigations
| Risk | Likelihood and impact | Check |
|---|---|---|
| False rejections | Medium, fewer suggestions | Different continuations, legitimate shared words |
| Overlap | Medium, obscured writing | Tight width, estimated caret, same line |
| Stale preview | Medium, unintended insert | Changed suffix, streaming and existing key guards |

## Acceptance criteria
Given the photo text, a matching streamed or final reply must leave both keys free. Given an unrelated continuation, it stays available. Given later paragraphs, a short reply stays on the current row and a wrapping automatic reply stays hidden. Given no later text, usual behavior remains.

## Rollout and rollback
Local signed bundle after tests, then publish from suggestion-fit only. Stop for a new failing check. Preserve recording state and the old bundle. Restore the backup if the new recorder fails. No feature flag or server change. Already accepted text cannot be undone by rollback.

## Parts
| Change | Files |
|---|---|
| Candidate and tests | crates/misa-writing/src/suggest.rs |
| Placement and tests | crates/misa-engine/src/writing/service.rs and overlay.rs, tap.rs |
| Documentation and version | README.md, Cargo.toml and Cargo.lock |
- [x] Validate candidates and prompt with writing unit tests.
- [x] Validate placement and key behavior with engine tests.
- [x] Clean workspace tests, review, signed build, local install and v0.7.5 release.

## Independent check
Review identified a same-edit race. Bind both tap and queued acceptance to the published preview revision, with stale draw tests. Hold streamed previews when text follows until the whole reply can be checked.

## Changes made
Writing checks passed (219). The original tests failed with Show for ## and a changed heading, and later lines in the prompt.
Review follow-up. Preserve explicit request origin on the suggestion. Limit only the suffix in short prompts. Replay today followed by blank lines and ## What I worked on, a ## partial, a failed stream, both keys and a distinct continuation sharing what. Require one valid inline result and zero duplicate insertions at release. Follow docs/release.md including bundle and encryption checks.

The independent diff review found a bare marker, a heading inside a draft, and invalidation on unchanged refresh. All three were reproduced and fixed. The service now counts only visible previews. Engine tests passed (743, 6 ignored). The macOS renderer showed the fitting and explicit previews and withheld narrow, uncertain and occupied-row previews in a tall field. The fixture supplied geometry directly.

## Open questions
None.

## Release verification
- VERIFY: cargo test --locked -p misa-writing passed, 219 passed.
- VERIFY: cargo test --locked -p misa-engine --lib passed, 743 passed and 6 ignored. The workspace run includes the final punctuation change.
- VERIFY: cargo test --locked --workspace in a clean archive of 64e99ef passed, 3172 passed, 96 ignored, zero failures.
- The controlled replay passed twice. The original live editor session was not reproduced. See [the root cause analysis](2026-12-25-2351_suggestion-fit_rca.md).
- Release checks passed for signing, all 15 bundle cases, names, recorder dependencies and all 262 licence blocks. The advisory scan still reports the 14 entries from 0.7.4 across 1084 packages.
- Signed 0.7.5 replaced the backed-up 0.7.4 bundle. Recording resumed. The active window was preserved. The database is encrypted with no unsealed files.
- [Published 0.7.5](https://github.com/monarchmaisuriya/misa/releases/tag/v0.7.5) points to 64e99ef. Main stayed at edfd0f8.
