## RCA: Suggestion overlap and lingering Dock windows

**Bottom line.** The service could draw or accept a completion after a newer key. It also lacked a check for existing text beyond the caret. The menu sent Quit only to the recorder, which has separate window processes.

**Where we are.** Source fixes and focused checks complete. See [release checks](2026-12-25-2311_compact-writing_plan.md).

**Need from M.** Nothing.

- **Impact.** Typing could overlap suggested words or leave Tab tied to an old suggestion. Menu Quit could leave the Dock app open. The frequency and first affected version are unknown.
- **Timeline.** The 0.7.3 screenshots show overlap and a Dock app. During prior recorder replacement, the window processes outlived the recorder. The original screenshot alone cannot distinguish a stale field read from a stale draw or an incorrect caret supplied by the editor.
- **Trigger and mechanism.** Input and display run on separate threads. A key could reach the editor before the delayed read. Replies could reuse a previous position. The event handler could still accept Tab. A second key near the end of the wait had no settling time of its own. The layout used width without considering text already present. Separately, normal recorder shutdown deliberately preserves windows for restarts. The explicit menu command lacked its own window shutdown step.
- **Structural fix.** Track edits from the tap through the worker and the main queue. Drop unchanged reads after typing. Check the last displayed edit before accepting. Put suggestions outside occupied fields and suppress panels without space. Explicit menu Quit asks matching helper apps at this installation path to terminate normally. Refusals are logged. No force quit. See crates/misa-engine/src/writing/service.rs, writing/tap.rs, writing/overlay.rs, menu_bar.rs and window_launch.rs.
- **Recurrence test.** An old edit cannot pass the current edit and displayed edit checks. A stale read cannot preserve the answer. A menu Quit request now reaches this installation's matching windows. A rejected termination request can still leave an app open.
- **Prevention.** Tests exercise edits between queueing and drawing, unchanged field reads, late replies, occupied text, insufficient screen space and other installations. The old checks failed on stale acceptance and occupied text. The separate display test rejects unseen suggestions.
- **Detection gap.** Checking insertion alone missed what was displayed. Checking recorder shutdown alone missed the independent helper. Verify keyboard navigation and normal window exit in native release checks.
- **Follow-up.** If the editor itself reports incorrect coordinates, capture only geometry and edit timing in a synthetic reproduction. Do not log typed text.

## In plain terms
New typing retires the previous suggestion. Menu Quit also requests normal closure of the windows belonging to this copy of Misa.
