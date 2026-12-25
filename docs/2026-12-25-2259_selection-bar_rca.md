## RCA: More opened behind the editor

**Bottom line.** The toolbar handed off to a process that could start without activating its window. The launcher now requests a new foreground app instance through macOS.

**Where we are.** Fixed in source. The release record is in [the plan](2026-12-25-2252_selection-bar_plan.md).

**Need from M.** Nothing.

- **Impact.** On macOS 27.2.1 the existing editor could cover the action list. The selection and snippet shortcuts share this launcher. Their failure frequency is unknown.
- **Timeline.** In the six-second recording the pointer was over More at 3.25 seconds. The toolbar was gone at 3.75 seconds. Three inactive palette processes were present on inspection, one launched during that clip. The first affected version is unknown.
- **Trigger.** A More click with text selected in another application.
- **Mechanism.** The handler saved the text, dismissed the toolbar and requested a palette (crates/misa-engine/src/writing/service.rs:1002-1006). Starting the helper executable directly did not ensure it became active. A successful process launch concealed the problem.
- **Evidence.** A probe through the old launcher returned active false. The same app and data folder via macOS returned active true twice. The new launcher returned active true with Chat running. With synthetic recorder responses, the palette displayed the selected text and two actions. Typing u left only Uppercase. Escape ended the process.
- **Structural fix.** The popup launcher in crates/misa-engine/src/window_launch.rs:49-60 asks macOS to open the bundle as a new instance and checks the result. The main window retains its private key pipe. Recurrence test: no direct executable launch remains for these popups. An operating system refusal is still possible.
- **Placement.** The old rule put both toolbar and results below text. Only the bar now prefers above. It uses the visible display bounds and falls back below near the top (crates/misa-engine/src/writing/overlay.rs:97-126,606-614,725).
- **Prevention.** Test the popup command and the exact screen boundaries. The red placement test reported 608 instead of 676. The partially offscreen display test reported None instead of Some(1). Both passed after the changes.
- **Detection gap.** Process creation and rendered markup alone do not prove foreground focus. For desktop releases, verify More with Chat open, selected text, keyboard filtering and Escape. No further code follow-up identified.

## In plain terms
A click could close the toolbar and leave the list behind the editor. The new launcher brings the list forward. The toolbar also avoids covering controls directly below the text when space permits.
