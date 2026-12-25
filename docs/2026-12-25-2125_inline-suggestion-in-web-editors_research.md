# Research: why the inline suggestion is misplaced in web-based editors, and how the writing-help UX can improve

- Date: 2026-12-25
- Scope: Misa 0.7.0 writing help on macOS. Reference for behaviour: Ghostwriter (GPL-3.0; its site and source were read, no code was copied or run).

## Bottom line

In the local Electron message box, the app does not give the place of a single character on the focused field. Asked for the cursor at the end of the text, it answers with the box of the whole field. The 0.7.0 bounds check could accept that box. A second failure path used an estimate when the app did not answer the marker request. The text pieces under the field do give exact character places, so the cursor can be found from them. Confidence: high for the mechanism in a Slack-like test box (measured); medium for Slack itself (inferred, Slack was not measured).

## Where we are

Diagnosis is done and the fix is built in `crates/misa-a11y`. This brief records the evidence and the UX comparison that the plan rests on.

## Need from the reader

Nothing. Improvements 3 to 5 below are listed, not built.

## What I found

Terms: the "focused field" is the element the app reports as having the keyboard. A "text piece" is a child element holding one run of text (role `AXStaticText`). The "marker" is the app's own handle for the cursor (`AXSelectedTextMarkerRange`).

1. A web editable box gives no character boxes on the focused field. Every `AXBoundsForRange` answer on it was `x0 y982 w0 h0` [verified: numbers-only probe on an Electron 45.4.1 test window with a Slack-like editable box].
2. With the cursor at the end of the text, the box asked for the marker is the whole field, for example `x32 y104 w496 h40` [verified: same probe]. `caret_from_bounds` accepted any plausible box at its "marker" and "empty-range" steps [verified: `crates/misa-a11y/src/typing.rs`, 0.7.0]. Because the overlay draws inline whenever the cursor counts as exact [verified: `crates/misa-engine/src/writing/overlay.rs`, `ghost_mode`], the suggestion took the field's left edge and height. This matches the reported picture: a tall box at the left edge that covers the toolbar under the text [inferred from facts 1 and 2].
3. The selection offsets of such a field count differently from its value: a paragraph break is in the value and not in the offsets. In a two-paragraph message the value had 52 characters and the cursor offset was 51 [verified: same probe]. Misa split the value at the offset, so the text before the cursor was one character off per paragraph break [inferred from the code and the numbers].
4. The text pieces under the field answer `AXBoundsForRange` exactly, per character [verified: same probe]. An empty last line is a childless `AXGroup` with its own frame; an inline picture is a childless element with its own frame [verified: same probe].
5. The reference names the marker route, the text-piece role, an "Improve compatibility" switch per app, and a screen-reading fallback in its source file names and strings [verified: file-name counts in a read-only copy; behaviour not run]. Its site says: "Some web and Electron apps hide their text. In Settings > Apps, turn on Improve compatibility for that app, or allow Screen Recording so Ghostwriter can read the window" [verified: https://ghostwriter.mshl.me/, read 2026-12-25, no version shown on the page].

## Side by side: how the cursor is found

| Field kind | Misa 0.7.0 | With the fix | Different? |
| --- | --- | --- | --- |
| Native text field or text area | character box before or after the cursor | the same | no |
| Web editor, cursor inside a line | marker box, exact | the same | no |
| Web editor, cursor at the end of the text | whole field taken as the cursor | whole-field answer refused; cursor found from the last text piece | yes |
| Web editor, empty last line | whole field taken as the cursor | start of the empty line's own frame | yes |
| Web editor, several paragraphs | text split one character off per break | split by the field's own counting | yes |
| Field that gives nothing | label beside the field | the same | no |

## How it fits together

```
focused field
   |
   v
character box before/after cursor? --yes--> exact (native fields)
   | no
   v
marker or empty range gives a box no wider than tall? --yes--> exact
   | no (a whole-field box is refused)          <-- changed
   v
walk the text pieces from the last one back,    <-- new
matching the text after the cursor --found--> exact
   | not found
   v
label beside the field (unchanged)
```

## What this means for the code

- The owning layer is `misa-a11y` (it decides where the cursor is). The overlay's rule "inline only when the cursor is exact" is right and stays.
- A marker or empty range must be no wider than tall and must not cover most of the known field. Character answers matching the field frame are also refused.

## UX improvements, in order of value

1. Built now: an exact cursor in web editors (facts 2 to 4).
2. Built now: About has its own entry at the end of Settings, so it can be found.
3. Not built: a per-app "improve compatibility" switch. Misa already asks every app once for its text tree; a switch would let a user turn that off or on per app.
4. Not built: reading the window's picture when an app gives no text at all. It needs the Screen Recording data path and its own plan.
5. Not built: a smaller suggestion model as the default, the largest remaining speed gain.

## Confidence and gaps

- Slack was not measured. Typing into it or bringing it forward was not done. The link to Slack is inferred from an Electron box built the same way.
- One case stays ambiguous: the cursor at the start of a wrapped or second line, when the marker gives nothing. The counted text cannot tell "end of line 1" from "start of line 2"; the fix answers "end of line 1". In a focused app the marker answered this case exactly in the probe.
- The original box variants measured: one line, two and three paragraphs, cursor mid-text, soft break, wrapped line, inline code, bold, trailing space, picture, empty box, empty last line, cursor moved up, native text area.

## Verification on the release code

[verified: local Electron editor, 16 cases, macOS accessibility reader] The test selected a fixed editor by process instead of changing keyboard focus. All 16 cases returned a position without an estimate. This checks coordinates and text splits. It does not test the live Slack overlay or the suggestion model.

- The start of the second paragraph gave x25 y137. The end of the first line above a blank line gave x75 y115. Reading the endpoint from the selected range worked even when the app did not implement the endpoint query. The macOS SDK documents this in AXUIElement.h, lines 537 to 544.
- Both sides of an image had offset 6. Before the image the marker gave x59 y115. After it the marker belonged to the field, and the image edge gave x116 y113. Without that evidence the reader keeps the estimate.
- A single blank paragraph gave x25 y113. A trailing blank paragraph gave x25 y135.
- The remaining cases were one line, two paragraphs, three paragraphs, mid-text, a soft break, wrapping, inline content, bold text, a trailing space and a text area.

## Answers ruled out

- A 0.25 s answer timeout: answers arrived in 0 ms.
- "Electron boxes cannot give character places at all": the text pieces do.
- The style setting: it was `inline`.
- The text tree being asked once per launch: true, and not the cause.

## Sources

- Numbers-only probe and Misa's own reading code run against a test window (Electron 45.4.1).
- `crates/misa-a11y/src/typing.rs`, `crates/misa-a11y/src/typing/macos.rs`, `crates/misa-engine/src/writing/overlay.rs`.
- https://ghostwriter.mshl.me/ and its changelog, read 2026-12-25.
