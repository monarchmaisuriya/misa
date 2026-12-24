# Dioxus window: parity table

One row per control or behaviour of the window at commit e2457a9. "Today" detail for each row is in the Today file beside this one, in the section named in the first column. Status words: same, changed, removed, new, unknown.

Totals: changed 12, removed 3, same 252, rows 267.

| Today section | Item | After | Status | Why it matters | Evidence (today) |
| --- | --- | --- | --- | --- | --- |
| 1.1 | `--data-dir` | same arguments, read in main.rs | same | function kept | main.rs:31-32, 48 |
| 1.1 | `--section` | same arguments, read in main.rs | same | function kept | main.rs:33-36; shell.rs:193-200 |
| 1.1 | `--popup` | same arguments, read in main.rs | same | function kept | main.rs:37-40; popup.rs:37-43 |
| 1.1 | `--key-from-input` (constant `misa_core::WINDOW_KEY_FROM_INPUT`, misa-core/src/lib.rs:25) | same arguments, read in main.rs | same | function kept | main.rs:26-29 |
| 1.1 | `--section` together with `--popup` | same arguments, read in main.rs | same | function kept | main.rs:45-47 |
| 1.1 | any other argument, a repeated argument, or a name with no value | same arguments, read in main.rs | same | function kept | main.rs:30, 41-43 |
| 1.3 | Main window | same size and minimum; app and Dock name "Misa" | changed | the window app is renamed | main.rs:128-157 |
| 1.3 | Popup: selected text | Dioxus desktop windows | same | function kept | main.rs:163-187 |
| 1.3 | Popup: snippet picker | Dioxus desktop windows | same | function kept | main.rs:163-187 |
| 1.6 | `misa_program()` | cli.rs kept unchanged | same | function kept | cli.rs:28-50 |
| 1.6 | `app_holding(misa)` | cli.rs kept unchanged | same | function kept | cli.rs:33-37 |
| 1.6 | `run(program, arguments, limit) -> Outcome` | cli.rs kept unchanged | same | function kept | cli.rs:53-91 |
| 1.6 | `Outcome` | cli.rs kept unchanged | same | function kept | cli.rs:19-25 |
| 1.6 | `TIME_LIMIT` | cli.rs kept unchanged | same | function kept | cli.rs:13 |
| 1.6 | `LAST_LINES` | cli.rs kept unchanged | same | function kept | cli.rs:15 |
| 1.6 | `PIPES_CLOSE` | cli.rs kept unchanged | same | function kept | cli.rs:17 |
| 1.6 | not startable | cli.rs kept unchanged | same | function kept | cli.rs:63-65 |
| 2.2 | `Timeline` | second row, cmd-2 | changed | Chat is the primary page | shell.rs:139, 157, 176, 488, 491 |
| 2.2 | `Chat` | first row, cmd-1; the page the window opens on | changed | Chat is the primary page | shell.rs:140, 158, 177, 224, 486, 492 |
| 2.2 | `Calls` | the one sidebar | same | function kept | shell.rs:141, 159, 178, 481 |
| 2.2 | `Notes` | the one sidebar | same | function kept | shell.rs:142, 160, 179, 222, 477-480 |
| 2.2 | `Settings` (row above footer, daily mode only) | a row that opens a sub-menu with the eight settings pages; cmd-, still opens the settings page opened last | changed | no second sidebar mode | shell.rs:500-503, 649-664 |
| 2.2 | `Back` (first row, settings mode only) | Settings is a sub-menu that opens in place; the daily rows never leave | removed | one sidebar, no mode switch | shell.rs:506-509, 630-640 |
| 2.2 | heading `Preferences` | the eight settings rows sit in one sub-menu under Settings | removed | a sub-menu has no room for headings | shell.rs:641 |
| 2.2 | `Recording` | the one sidebar | same | function kept | shell.rs:143, 161, 180, 196, 470-475 |
| 2.2 | `Calls and voice` | the one sidebar | same | function kept | shell.rs:144, 162, 181 |
| 2.2 | `Notes and memory` | the one sidebar | same | function kept | shell.rs:145, 163, 182 |
| 2.2 | `App` | the one sidebar | same | function kept | shell.rs:146, 164, 183 |
| 2.2 | heading `Tools` | the eight settings rows sit in one sub-menu under Settings | removed | a sub-menu has no room for headings | shell.rs:643 |
| 2.2 | `AI models` | the one sidebar | same | function kept | shell.rs:147, 165, 184, 223, 485 |
| 2.2 | `Agents` | the one sidebar | same | function kept | shell.rs:148, 166, 185, 484 |
| 2.2 | `Plugins and jobs` | the one sidebar | same | function kept | shell.rs:149, 167, 186, 487 |
| 2.2 | `Maintenance` | the one sidebar | same | function kept | shell.rs:150, 168, 187, 197, 483 |
| 2.3 | `Collapse sidebar` / `Open sidebar` (accessible name; icon `panel-left`) | sidebar header | same | function kept | shell.rs:511-529 |
| 2.4 | dot | sidebar footer | same | function kept | shell.rs:669, 684-694 |
| 2.4 | status line | sidebar footer | same | function kept | shell.rs:81-97, 695-697 |
| 2.4 | `Start` (icon `play`) | sidebar footer | same | function kept | shell.rs:54, 62, 74, 407-446 |
| 2.4 | `Stop` (icon `square`) | sidebar footer | same | function kept | shell.rs:55, 63, 75, 407-446 |
| 2.4 | `Open Misa` (icon `forward`) | sidebar footer | same | function kept | shell.rs:56, 64, 73, 412-424, 670 |
| 2.4 | (no button) | sidebar footer | same | function kept | shell.rs:72 |
| 2.5 | cmd-q | key handler on the app root | same | function kept | window.rs:54; main.rs:116 |
| 2.5 | cmd-1 / cmd-2 / cmd-3 / cmd-4 | cmd-1 Chat, cmd-2 Timeline, cmd-3 Calls, cmd-4 Notes | changed | shortcut order follows the new row order | shell.rs:250-256 |
| 2.5 | cmd-, | key handler on the app root | same | function kept | shell.rs:258 |
| 2.5 | cmd-k | key handler on the app root | same | function kept | shell.rs:259, 755-758 |
| 2.5 | cmd-\ | key handler on the app root | same | function kept | shell.rs:260 |
| 2.5 | cmd-w | key handler on the app root | same | function kept | shell.rs:261, 761; window.rs:55 |
| 2.5 | tab / shift-tab | key handler on the app root | same | function kept | shell.rs:262-263; window.rs:68-69 |
| 2.5 | left / right | key handler on the app root | same | function kept | window.rs:56-57 |
| 2.5 | up / down | key handler on the app root | same | function kept | window.rs:58-59, 763-774 |
| 2.5 | space | key handler on the app root | same | function kept | window.rs:52, 60 |
| 2.5 | cmd-f | key handler on the app root | same | function kept | window.rs:61 |
| 2.5 | cmd-enter | key handler on the app root | same | function kept | window.rs:62 |
| 2.5 | escape | key handler on the app root | same | function kept | window.rs:63, 776-784 |
| 2.5 | cmd-l | key handler on the app root | same | function kept | window.rs:64, 786-795 |
| 2.5 | cmd-[ / cmd-] | key handler on the app root | same | function kept | window.rs:65-66 |
| 2.5 | cmd-t | key handler on the app root | same | function kept | window.rs:67 |
| 2.5 | enter / escape / up / down | key handler on the app root | same | function kept | popup.rs:19-27 |
| 2.5 | text-field keys | key handler on the app root | same | function kept | text_field.rs |
| 2.5 | chat keys | key handler on the app root | same | function kept | sections/chat.rs |
| 3.0 | `button` / `pressable` | shared parts under src/ui and src/parts | same | function kept | controls.rs:9-28 |
| 3.0 | `filled` | shared parts under src/ui and src/parts | same | function kept | controls.rs:29-35 |
| 3.0 | `action(id, label, glyph, Look, allowed)` | shared parts under src/ui and src/parts | same | function kept | controls.rs:52-81 |
| 3.0 | `icon_button` | shared parts under src/ui and src/parts | same | function kept | controls.rs:84-97 |
| 3.0 | `chip` | shared parts under src/ui and src/parts | same | function kept | controls.rs:100-128 |
| 3.0 | `notice(.., Tone::Info or Tone::Error)` | shared parts under src/ui and src/parts | same | function kept | controls.rs:131-153 |
| 3.0 | `failed_line` | shared parts under src/ui and src/parts | same | function kept | controls.rs:156-170 |
| 3.0 | `field_box` | shared parts under src/ui and src/parts | same | function kept | controls.rs:173-176 |
| 3.0 | `switch(id, name, on)` | shared parts under src/ui and src/parts | same | function kept | controls.rs:178-196 |
| 3.0 | `choices` + `choice` | shared parts under src/ui and src/parts | same | function kept | controls.rs:199-230 |
| 3.0 | `page(title, action, body)` | shared parts under src/ui and src/parts | same | function kept | sections.rs:21-49 |
| 3.0 | `says(line)` | shared parts under src/ui and src/parts | same | function kept | sections.rs:51-55 |
| 3.0 | `group(id, title)` | shared parts under src/ui and src/parts | same | function kept | sections.rs:57-61 |
| 3.0 | `setting_row(label, hint, control)` | shared parts under src/ui and src/parts | same | function kept | sections.rs:63-82 |
| 3.0 | `list_pane` / `list_row` / `list_heading` | shared parts under src/ui and src/parts | same | function kept | sections.rs:84-109 |
| 3.0 | `date_in_words` (sections) | shared parts under src/ui and src/parts | same | function kept | sections.rs:116-123 |
| 3.0 | Text field (one line) | native web inputs and text areas | changed | the web view owns text editing; the same rules for enter, shift-enter and 8 rows are kept by code | text_field.rs:28, 125-139, 151-161, 830-866 |
| 3.0 | Text field (several lines) | native web inputs and text areas | changed | the web view owns text editing; the same rules for enter, shift-enter and 8 rows are kept by code | text_field.rs:31, 142-144, 719-727, 745-753 |
| 3.0 | Text field keys | native web inputs and text areas | changed | the web view owns text editing; the same rules for enter, shift-enter and 8 rows are kept by code | text_field.rs:33-53, 168-269, 302-332 |
| 3.0 | Text field mouse | native web inputs and text areas | changed | the web view owns text editing; the same rules for enter, shift-enter and 8 rows are kept by code | text_field.rs:271-300, 349-368 |
| 3.0 | Text field input rules | native web inputs and text areas | changed | the web view owns text editing; the same rules for enter, shift-enter and 8 rows are kept by code | text_field.rs:163-166, 311-316, 481-495, 558-627 |
| 3.0 | Markdown text | shared parts under src/ui and src/parts | same | function kept | markdown.rs:67-74, 97-117, 162, 329-419 |
| 3.0 | Markdown link | shared parts under src/ui and src/parts | same | function kept | markdown.rs:423-426, 457-471 |
| 3.0 | `spoken(text)` | shared parts under src/ui and src/parts | same | function kept | markdown.rs:306-308 |
| 3.1 | Top bar (empty space) | Timeline page | same | function kept | window/draw.rs:74-88 |
| 3.1 | "Day before" (icon `back`, hint "[CMD][") | Timeline page | same | function kept | window/draw.rs:90; window.rs:385-393 |
| 3.1 | Date heading: "Today" / "Yesterday" / `%A, %-d %B %Y` | Timeline page | same | function kept | window/draw.rs:31-37 |
| 3.1 | "Day after" (icon `forward`, hint "[CMD]]") | Timeline page | same | function kept | window/draw.rs:76, 104-110; window.rs:385-393 |
| 3.1 | cmd-t (no visible control) | Timeline page | same | function kept | window.rs:67 |
| 3.1 | "Search" (placeholder) with search icon and hint "[CMD]F" | Timeline page | same | function kept | window/draw.rs:112-135; window.rs:44, 236, 629-666; search.rs:69-86 |
| 3.1 | "Ask" + "[CMD][RETURN]" (aria "Ask, [CMD][RETURN]. {offer line}") | Timeline page | same | function kept | window/draw.rs:136-155; window.rs:121-139, 670-723; search.rs:97-104 |
| 3.1 | Ask offer line: "Start Misa to ask." / {blocked reason from Misa} / "Ask sends raw, unredacted text to {servic | Timeline page | same | function kept | window.rs:45, 121-133; search.rs:97-104 |
| 3.1 | "Moments" (icon `list`, hint "[CMD]L") | Timeline page | same | function kept | window/draw.rs:157-162; window.rs:786-795 |
| 3.1 | (blank screen area) | Timeline page | same | function kept | window/draw.rs:166-172 |
| 3.1 | "Nothing recorded yet. Start Misa from the menu bar." | Timeline page | same | function kept | window/draw.rs:174 |
| 3.1 | "This day could not be read." + "Try again" | Timeline page | same | function kept | window/draw.rs:179-184 |
| 3.1 | "Nothing recorded on this day." + "Go to {date}" | Timeline page | same | function kept | window/draw.rs:190-196; window.rs:358-370 |
| 3.1 | Screen picture (aria "The screen at this moment") | Timeline page | same | function kept | window/draw.rs:198-210; window/pictures.rs:9-11; day.rs (PICTURE_HOLDS |
| 3.1 | "No picture was kept for this moment." | Timeline page | same | function kept | window/draw.rs:212 |
| 3.1 | "This picture was deleted because of its age." | Timeline page | same | function kept | window/draw.rs:214 |
| 3.1 | "This picture could not be read." | Timeline page | same | function kept | window/draw.rs:216 |
| 3.1 | Call transcript (aria "What was said"), side labels "Microphone" / "Computer" | Timeline page | same | function kept | window/draw.rs:234-282 |
| 3.1 | Caption: time `%H:%M:%S`, place, window title | Timeline page | same | function kept | window/draw.rs:289-316 |
| 3.1 | "Play" / "Pause" (hint "Space") | Timeline page | same | function kept | window/draw.rs:318-336, 709; window.rs:36-41, 489-567 |
| 3.1 | Strip (aria "Time of day") | Timeline page | same | function kept | window/draw.rs:364-432 |
| 3.1 | "Sound off during a call" | Timeline page | same | function kept | window/draw.rs:338-350; window.rs:43, 569-625 |
| 3.1 | "{n}x" speed (aria "Speed {n}"; the code writes the multiplication sign U+00D7) | Timeline page | same | function kept | window/draw.rs:352-361; window.rs:47, 479-487 |
| 3.1 | Filter button (aria "Show: {name}"): filter name + count with thousands commas; shows "Show" while choosing | Timeline page | same | function kept | window/draw.rs:523-540 |
| 3.1 | Filter rows (aria "{name}, {moments} moments"): "Everything", "Calls", then each app | Timeline page | same | function kept | window/draw.rs:540-560; day.rs:102-118 |
| 3.1 | Moments list rows: `%H:%M`, app or "Call", title | Timeline page | same | function kept | window/draw.rs:434-460, 562-590 |
| 3.1 | Result rows (56 px): time (`%H:%M` today, else `%-d %b %H:%M`), place, passage | Timeline page | same | function kept | window/draw.rs:462-482; window.rs:749-761; search.rs:11-14, 169-185 |
| 3.1 | Reply block: "Asking" / confirm text / question + answer / failure | Timeline page | same | function kept | window/draw.rs:485-521; window.rs:46 |
| 3.1 | "Cancel" | Timeline page | same | function kept | window/draw.rs:512-517; window.rs:737-742 |
| 3.1 | (window becomes active) | Timeline page | same | function kept | window.rs:241-246, 335-349 |
| 3.2 | "Ask about the selected text, or leave empty to summarise" | popup windows | same | function kept | popup.rs:148-152 |
| 3.2 | Preview of the selected text | popup windows | same | function kept | popup.rs:53, 348-356 |
| 3.2 | "Ask" (icon `message-square`) | popup windows | same | function kept | popup.rs:48, 72-75, 289, 360-370 |
| 3.2 | Confirm: "This sends the selected text, raw and unredacted, to {service}. Send?" + "Send" / "Cancel" | popup windows | same | function kept | popup.rs:376-390 |
| 3.2 | "Search Misa" (icon `search`) | popup windows | same | function kept | popup.rs:51-52, 241-252, 367, 401 |
| 3.2 | "Filter snippets" | popup windows | same | function kept | popup.rs:150 |
| 3.2 | Snippet rows: name + first 120 characters (new lines shown as spaces) | popup windows | same | function kept | popup.rs:218-219, 320, 444-467 |
| 3.3 | "New chat" (icon `plus`) | button in the sidebar header | changed | chat history moved into the one sidebar | sections/chat.rs:242-249, 754-755 |
| 3.3 | Chat rows: icon `message-square` + title, "Answering" tag | rows in the sidebar group "Chats"; delete shows on hover or focus | changed | no second list beside the sidebar | sections/chat.rs:157-167, 230-239, 525-545 |
| 3.3 | "Delete chat {title}" (icon `trash`) | Chat page (first page) | same | function kept | sections/chat.rs:438-454, 546-548 |
| 3.3 | "1 chat file couldn't be read." / "{n} chat files couldn't be read." | Chat page (first page) | same | function kept | sections/chat.rs:551-557 |
| 3.3 | Empty conversation: icon, "Ask Misa about your day", "Misa looks through what you saw and heard, then answers. | Chat page (first page) | same | function kept | sections/chat.rs:562-588 |
| 3.3 | "What did I work on today?" / "Summarise my last call" / "Where did I last see the pricing page?" | Chat page (first page) | same | function kept | sections/chat.rs:29-30, 563-570 |
| 3.3 | User message bubble | Chat page (first page) | same | function kept | sections/chat.rs:487-505 |
| 3.3 | Answer (icon `bot`) | Chat page (first page) | same | function kept | sections/chat.rs:506-522 |
| 3.3 | Tool chips: "Searched: {summary}" (icon `search`), "Looked at: {summary}" (`clock`), "Read note: {summary}" (` | Chat page (first page) | same | function kept | sections/chat.rs:467-479 |
| 3.3 | "Ask again" (icon `refresh-cw`) | Chat page (first page) | same | function kept | sections/chat.rs:343-374, 483-485, 597-603 |
| 3.3 | "{runner label} is answering" (aria "Misa is answering") | Chat page (first page) | same | function kept | sections/chat.rs:27, 211-228, 605-622 |
| 3.3 | "Ask about your day" | Chat page (first page) | same | function kept | sections/chat.rs:22-24, 105, 679-684 |
| 3.3 | Runner pill: {runner label} | Chat page (first page) | same | function kept | sections/chat.rs:662, 685-687 |
| 3.3 | "Talk" / "Stop listening" (icon `mic`) | Chat page (first page) | same | function kept | sections/chat.rs:402-436, 637-659 |
| 3.3 | "Send" (icon `send-horizontal`) | Chat page (first page) | same | function kept | sections/chat.rs:253-307, 671-677 |
| 3.3 | "Stop answering" (icon `square`) | Chat page (first page) | same | function kept | sections/chat.rs:387-398, 663-669 |
| 3.3 | Confirm (role Alert): "This sends raw, unredacted text to {service}, and its model can look up any recorded mo | Chat page (first page) | same | function kept | sections/chat.rs:91-95, 311-330, 376-385, 710-734 |
| 3.3 | Refusal line | Chat page (first page) | same | function kept | sections/chat.rs:28, 313-322, 735-737 |
| 3.3 | Line under the composer: "Start Misa to chat." / {blocked reason} / "Chat sends raw, unredacted text to {servi | Chat page (first page) | same | function kept | sections/chat.rs:81-88, 738-745 |
| 3.3 | Spoken replies | Chat page (first page) | same | function kept | sections/chat.rs:131-136, 186-192, 259 |
| 3.4 | Day headings: "Today" / "Yesterday" / `%a %-d %b %Y` | Calls page | same | function kept | sections/calls.rs:216-229 |
| 3.4 | Call rows: start time `%H:%M`, app name (capitalised), title, length | Calls page | same | function kept | sections/calls.rs:17, 114-171, 230-242, 418-423 |
| 3.4 | Length text: "<1 min" / "{m} min" / "{h} h {m} min" | Calls page | same | function kept | sections/calls.rs:405-412 |
| 3.4 | "Show older calls" | Calls page | same | function kept | sections/calls.rs:107-112, 130, 244-253 |
| 3.4 | Call title (heading) | Calls page | same | function kept | sections/calls.rs:313-320 |
| 3.4 | Call line: "{App} [middle dot] {start} [en dash] {end or "now"} [middle dot] {length}" | Calls page | same | function kept | sections/calls.rs:259-262, 321-326 |
| 3.4 | "Export" (aria "Export to video") | Calls page | same | function kept | sections/calls.rs:174-212 |
| 3.4 | Export status (role Status) | Calls page | same | function kept | sections/calls.rs:344-372 |
| 3.4 | Transcript (aria "What was said"): "You" / "Them" + time `%H:%M` + words | Calls page | same | function kept | sections/calls.rs:263-296, 329-340, 378-394 |
| 3.5 | Note rows: day ("Today" / "Yesterday" / `%a %-d %b %Y`) + job name (capitalised, right aligned, muted) | Notes page | same | function kept | sections/notes.rs:13, 24-46, 77-85, 96-111, 140-142 |
| 3.5 | Note text | Notes page | same | function kept | sections/notes.rs:91-94, 113-129 |
| 3.5 | "Open folder" | Notes page | same | function kept | sections/notes.rs:65, 72-74, 136-139 |
| 3.6 | "Get started" | Get started page | same | function kept | sections/get_started.rs:125-168 |
| 3.6 | "Done" | Get started page | same | function kept | sections/get_started.rs:98-119 |
| 3.6 | Speech line | Get started page | same | function kept | sections/get_started.rs:125-168 |
| 3.6 | "Use {engine} for speech", hint "Suggested for this Mac's memory. It takes effect when Misa starts again." + " | Get started page | same | function kept | sections/get_started.rs:125-168 |
| 3.6 | "Notes and chat", hint "Choose which agent and model write notes and answer in chat." + "Open Models" (icon `c | Get started page | same | function kept | sections/get_started.rs:125-168 |
| 3.8 | Group "Capture": "Capture mode", hint "When something changes, or on a fixed beat."; choices "When something c | Settings > Recording | same | function kept | sections/settings.rs:682-691 |
| 3.8 | "Continuous beat", hint "Seconds between captures in continuous mode, 1 to 60."; "One second less" (icon `minu | Settings > Recording | same | function kept | sections/settings.rs:646-650, 692-701, 937-957 |
| 3.8 | Group "Keep": "Keep media for", hint "Screenshots and call audio."; choices "7 days", "14 days", "30 days", "9 | Settings > Recording | same | function kept | sections/settings.rs:20-27, 590-609, 704 |
| 3.8 | "Keep text for", hint "Screen text, transcripts and notes. At least as long as media."; same six choices | Settings > Recording | same | function kept | sections/settings.rs:590-609, 704 |
| 3.8 | Group "Privacy": "Search by meaning", hint "Finds moments by what they are about, not only by their words." | Settings > Recording | same | function kept | sections/settings.rs:839-844 |
| 3.8 | "Apps never recorded", hint "Password managers are always left out."; one row per app with "Remove {app}" (ico | Settings > Recording | same | function kept | sections/settings.rs:667-676, 845-850, 966-984 |
| 3.8 | "Add an app by name" (placeholder) + "Add" (icon `plus`, aria "Add app") | Settings > Recording | same | function kept | sections/settings.rs:155, 341-367, 991-1004 |
| 3.8 | Group "Apps": "Rules per app", hint "Turn off recording, pictures or call audio for one app, and tell Misa how | Settings > Recording | same | function kept | sections/settings.rs:524-546, 855-860, 1008-1058 |
| 3.8 | "Record" / "Pictures" / "Call audio" (aria "{label} for {app}") | Settings > Recording | same | function kept | sections/settings.rs:520-522, 538-541, 1012-1016 |
| 3.8 | "Remove {app}" (icon `trash`) | Settings > Recording | same | function kept | sections/settings.rs:542, 1017, 1036 |
| 3.8 | "Instructions for this app's records" (placeholder) + "Save" (aria "Save instructions for {app}") | Settings > Recording | same | function kept | sections/settings.rs:391-411, 1018-1035 |
| 3.8 | "Add an app by name" (placeholder) + "Add" (icon `plus`, aria "Add app rule") | Settings > Recording | same | function kept | sections/settings.rs:156, 360-363, 1065-1077 |
| 3.9 | Group "Calls": "Write calls in"; choices "English", {current language, capitalised, when it is neither English | Settings > Calls and voice | same | function kept | sections/settings.rs:652-657, 708-713 |
| 3.9 | "Languages spoken", hint "Used when calls are written in the language spoken. None: Misa finds one language pe | Settings > Calls and voice | same | function kept | sections/settings.rs:659-666, 714-719 |
| 3.9 | "Add a language, such as Hindi" (placeholder) + "Add" (icon `plus`, aria "Add language") | Settings > Calls and voice | same | function kept | sections/settings.rs:154, 354-358, 991-1004 |
| 3.9 | Group "Voice": "Dictation shortcut", hint "Hold to talk, release to type the words into the app in front. Need | Settings > Calls and voice | same | function kept | sections/settings.rs:467-489, 776-781 |
| 3.9 | "Speak chat replies", hint "Reads each finished Chat answer aloud." | Settings > Calls and voice | same | function kept | sections/settings.rs:782-793 |
| 3.9 | Group "Notifications": "Show notifications" (switch aria "Notifications"), hint "Tells you when a call summary | Settings > Calls and voice | same | function kept | sections/settings.rs:757-768 |
| 3.9 | "Quiet from"; choices "20:00", "21:00", "22:00", "23:00", {current time when it is not one of these}, "Off" | Settings > Calls and voice | same | function kept | sections/settings.rs:494-517, 769 |
| 3.9 | "Quiet until"; choices "06:00", "07:00", "08:00", "09:00", {current time when it is not one of these} | Settings > Calls and voice | same | function kept | sections/settings.rs:494-517, 770 |
| 3.10 | Group "Notes": "Notes written by", hint "The program that writes the daily note. Off: no notes."; choices "Off | Settings > Notes and memory | same | function kept | sections/settings.rs:576-584, 737-746 |
| 3.10 | "Summary after each call", hint "Writes a summary with action items into Notes, a little after a call ends. Us | Settings > Notes and memory | same | function kept | sections/settings.rs:747-752 |
| 3.10 | Group "Memory and goals": "Memory notes", hint "Each night, people, projects and decisions from the day, each  | Settings > Notes and memory | same | function kept | sections/settings.rs:822-827 |
| 3.10 | "Goals", hint "Chat keeps these in mind on every turn. Up to 4,000 characters."; field placeholder "What you a | Settings > Notes and memory | same | function kept | sections/settings.rs:162, 213-229, 828-833, 1097-1108 |
| 3.10 | "Save goals" (icon `list-checks`) | Settings > Notes and memory | same | function kept | sections/settings.rs:232-240, 1109-1114 |
| 3.10 | Group "Selected text and snippets": "Selected text popup", hint "Control Option S: search Misa for the selecte | Settings > Notes and memory | same | function kept | sections/settings.rs:799-804, 884-890 |
| 3.10 | "Snippet picker", hint "Control Option V: pick a saved snippet and paste it into the app in front." | Settings > Notes and memory | same | function kept | sections/settings.rs:805-810 |
| 3.10 | "Snippets", hint "Pick one to change it. Saving a name that exists replaces its text."; rows: name + first lin | Settings > Notes and memory | same | function kept | sections/settings.rs:200-209, 243-247, 811-816, 1118-1161 |
| 3.10 | "Remove {name}" (icon `trash`) | Settings > Notes and memory | same | function kept | sections/settings.rs:267-276, 1150-1153 |
| 3.10 | "Snippet name" (placeholder) | Settings > Notes and memory | same | function kept | sections/settings.rs:159, 1168 |
| 3.10 | "Text to paste" (placeholder) | Settings > Notes and memory | same | function kept | sections/settings.rs:160, 1169 |
| 3.10 | "Save snippet" (icon `plus`) | Settings > Notes and memory | same | function kept | sections/settings.rs:251-265, 1170-1174 |
| 3.11 | Group "Menu bar": "Icon when recording"; choices "Misa", "Misa, dimmed", "Eye", "Crossed-out eye", "Filled cir | Settings > App | same | function kept | sections/settings.rs:369-387, 564-574, 611-618, 725, 923-932 |
| 3.11 | "Icon when stopped"; same choices | Settings > App | same | function kept | sections/settings.rs:726 |
| 3.11 | "Start at login", hint "Open Misa when you log in to this Mac." | Settings > App | same | function kept | sections/settings.rs:727-732 |
| 3.11 | Group "Misa": "Local API port", hint "Change api_port in config.toml, then restart Misa."; value in mono | Settings > App | same | function kept | sections/settings.rs:440, 865-870, 1083 |
| 3.11 | "Quit Misa" (row label and button), hint "Stops recording until you open Misa again." | Settings > App | same | function kept | sections/settings.rs:413-416, 871-876, 1084-1091 |
| 3.12 | "AI models" | Settings > AI models | same | function kept | models.rs:298-346 |
| 3.12 | "Reading models" | Settings > AI models | same | function kept | models.rs:298 |
| 3.12 | "Misa isn't running. Open Misa to see and change models." | Settings > AI models | same | function kept | models.rs:299-301 |
| 3.12 | (error text from the failed read) | Settings > AI models | same | function kept | models.rs:302 |
| 3.12 | "Agent jobs" | Settings > AI models | same | function kept | models.rs:343 |
| 3.12 | "Daily notes" / "Ask" / "Chat" (one row per job) | Settings > AI models | same | function kept | models.rs:155-161, 318 |
| 3.12 | "Uses {Runner}, {model}." (model falls back to "its default model"); plus " The daily note's job.md names its  | Settings > AI models | same | function kept | models.rs:171-178 |
| 3.12 | "Default" and one choice per runner in `runners` (label: "OpenCode" for "opencode", otherwise the name capital | Settings > AI models | same | function kept | models.rs:187-204, 249-260, 312 |
| 3.12 | one choice per name in `ollama_models` | Settings > AI models | same | function kept | models.rs:205-216, 313-315 |
| 3.12 | model field, placeholder "The runner's default model" | Settings > AI models | same | function kept | models.rs:63, 77-85, 263 |
| 3.12 | "Save" (accessible label "Save model") | Settings > AI models | same | function kept | models.rs:128-136, 262-276 |
| 3.12 | (Misa's refusal words under the row) | Settings > AI models | same | function kept | models.rs:139-148, 280-288 |
| 3.12 | "Speech" | Settings > AI models | same | function kept | models.rs:344 |
| 3.12 | "Speech to text" with hint "Misa uses the new engine after it restarts." | Settings > AI models | same | function kept | models.rs:320-326 |
| 3.12 | one choice per engine in `speech_engines`; label is the engine name, plus " (on this Mac)", " (suggested)" or  | Settings > AI models | same | function kept | models.rs:218-246, 323 |
| 3.12 | "Search" | Settings > AI models | same | function kept | models.rs:345 |
| 3.12 | "Search by meaning" with hint "Fixed: another model would need every moment indexed again." and the model name | Settings > AI models | same | function kept | models.rs:327-333 |
| 3.13 | "Agents" | Settings > Agents | same | function kept | agents.rs:689 |
| 3.13 | "Install in every agent" (plus icon) | Settings > Agents | same | function kept | agents.rs:474-476, 493-506, 662-666 |
| 3.13 | "Reading each agent's skill[ELLIPSIS]" | Settings > Agents | same | function kept | agents.rs:669 |
| 3.13 | (failed list: "Failed. ..." line and last lines, named "misa install-skills --list") | Settings > Agents | same | function kept | agents.rs:670-672 |
| 3.13 | skill row: agent name ("OpenCode" for "opencode", else capitalised) and "{State}: {path}" (state capitalised;  | Settings > Agents | same | function kept | agents.rs:28-33, 528-552, 646-657 |
| 3.13 | "Remove" (trash icon; accessible label "Remove from {Agent}") | Settings > Agents | same | function kept | agents.rs:478-486, 553-560 |
| 3.13 | "Remove the Misa skill from {Agent}?" with "Cancel" and "Remove" | Settings > Agents | same | function kept | agents.rs:488-491, 565-600 |
| 3.13 | (last install or remove result, named "Install" or "Remove from {agent}") | Settings > Agents | same | function kept | agents.rs:685 |
| 3.13 | "API token" with "Agents send this to Misa's local API. Anyone who has it can search your recordings." | Settings > Agents | same | function kept | agents.rs:614-615 |
| 3.13 | token value (16 bullet characters while hidden) | Settings > Agents | same | function kept | agents.rs:194-196, 602-633 |
| 3.13 | "Show" | Settings > Agents | same | function kept | agents.rs:508-515, 634-636, 642 |
| 3.13 | "Copy" | Settings > Agents | same | function kept | agents.rs:522-526, 638 |
| 3.13 | "Hide" | Settings > Agents | same | function kept | agents.rs:517-520, 639 |
| 3.13 | "Recent reads" | Settings > Agents | same | function kept | agents.rs:427 |
| 3.13 | read row: local time "%b %-d, %H:%M" (raw text if it does not parse), caller, tool, "read" or "refused" (refus | Settings > Agents | same | function kept | agents.rs:106-112, 212-226, 403-440 |
| 3.13 | "Tools each agent may use" | Settings > Agents | same | function kept | agents.rs:428 |
| 3.13 | one row per agent, with one switch per tool (accessible label "{agent} may use {tool}", tool name beside it) | Settings > Agents | same | function kept | agents.rs:41-43, 89-104, 382-401, 441-470 |
| 3.13 | "Draft a skill" with "Misa sends what it recorded in that time to chat's model, which writes a SKILL.md for th | Settings > Agents | same | function kept | agents.rs:365-366 |
| 3.13 | name field, placeholder "Skill name, such as file-expenses" | Settings > Agents | same | function kept | agents.rs:160, 244-249, 302, 374 |
| 3.13 | "Last 30 minutes" / "Last hour" / "Last 2 hours" | Settings > Agents | same | function kept | agents.rs:50, 242-278, 292-307, 320-327 |
| 3.13 | "Send what Misa recorded in the last {N} minutes to {service}?" with "Send to {service}" and "Cancel" | Settings > Agents | same | function kept | agents.rs:268-274, 281-290, 328-342 |
| 3.13 | "Sending[ELLIPSIS]" / "Drafting {name}. A notification says when it's ready." | Settings > Agents | same | function kept | agents.rs:343-347 |
| 3.13 | "Saved drafts" with one row per draft (name) and "Copy" | Settings > Agents | same | function kept | agents.rs:228-238, 309-315, 348-360 |
| 3.14 | "Plugins and jobs" | Settings > Plugins and jobs | same | function kept | plugins.rs:400 |
| 3.14 | "Reading plugins" | Settings > Plugins and jobs | same | function kept | plugins.rs:357 |
| 3.14 | "Misa isn't running. Open Misa to see and change plugins." | Settings > Plugins and jobs | same | function kept | plugins.rs:358-360 |
| 3.14 | (error text from the failed read) | Settings > Plugins and jobs | same | function kept | plugins.rs:361 |
| 3.14 | plugin row: name, then "{state words} [middle dot] {Built in or Outside, sandboxed} [middle dot] v{version}" | Settings > Plugins and jobs | same | function kept | plugins.rs:201-214, 269-285 |
| 3.14 | "May use: {a, b}" | Settings > Plugins and jobs | same | function kept | plugins.rs:286-288 |
| 3.14 | "Restarted {n} times in the last hour" | Settings > Plugins and jobs | same | function kept | plugins.rs:289-291 |
| 3.14 | "Takes effect when Misa restarts." | Settings > Plugins and jobs | same | function kept | plugins.rs:181-188, 292-294 |
| 3.14 | "Its {section name} section is hidden while it's off." | Settings > Plugins and jobs | same | function kept | plugins.rs:216-219, 295-297 |
| 3.14 | plugin switch (accessible label "{name} on") | Settings > Plugins and jobs | same | function kept | plugins.rs:89-91, 166-197, 298-312 |
| 3.14 | locked switch for the plugin with id "control" (accessible label "{name} on, always") | Settings > Plugins and jobs | same | function kept | plugins.rs:18, 75, 302-306 |
| 3.14 | "Background jobs" | Settings > Plugins and jobs | same | function kept | plugins.rs:395 |
| 3.14 | "All" / "Failed" / "Queued" / "Running" (group accessible label "Show jobs") | Settings > Plugins and jobs | same | function kept | plugins.rs:21-22, 158-163, 365-371, 396 |
| 3.14 | job row: name ("Daily note" for notes.daily, "Chat answer" for chat-turn, otherwise the kind with ".", "-", "_ | Settings > Plugins and jobs | same | function kept | plugins.rs:222-262, 316-324 |
| 3.14 | (job's last error) | Settings > Plugins and jobs | same | function kept | plugins.rs:325-327 |
| 3.14 | "Cancel" (x icon; accessible label "Cancel job {id}") | Settings > Plugins and jobs | same | function kept | plugins.rs:77-85, 333-343 |
| 3.14 | "Retry" (refresh icon; accessible label "Retry job {id}") | Settings > Plugins and jobs | same | function kept | plugins.rs:77-85, 333-343 |
| 3.14 | "No background jobs yet." / "No {state} jobs." | Settings > Plugins and jobs | same | function kept | plugins.rs:374-380 |
| 3.15 | "Maintenance" | Settings > Maintenance | same | function kept | health.rs:427 |
| 3.15 | "Recorder status" / "Whether Misa is running, and how much it has kept." / button "Show" | Settings > Maintenance | same | function kept | health.rs:33, 47, 68, 97, 255-290 |
| 3.15 | "Doctor" / "Permissions, the last capture, free disk and folder modes." / button "Run" | Settings > Maintenance | same | function kept | health.rs:34, 48, 69, 98 |
| 3.15 | "Database check" / "A quick integrity check of the database." / button "Check" | Settings > Maintenance | same | function kept | health.rs:35, 49, 70, 99, 121-123 |
| 3.15 | "Backup" / "A copy of the database, saved beside it with today's date and time." / button "Back up" | Settings > Maintenance | same | function kept | health.rs:36, 50, 71, 100-106, 238 |
| 3.15 | "Timings" | Settings > Maintenance | same | function kept | health.rs:421-423 |
| 3.15 | "Text reading" / "Database write" / "First picture" / "Speech to text" / "Segments waiting" | Settings > Maintenance | same | function kept | health.rs:344-367 |
| 3.15 | "Repair" | Settings > Maintenance | same | function kept | health.rs:411, 424 |
| 3.15 | "Repair lock" / "Clears a repair lock left by a repair that was stopped." / button "Clear" | Settings > Maintenance | same | function kept | health.rs:37, 51, 72, 107 |
| 3.15 | "Clean-up preview" / "Lists leftover repair and backup files. Deletes nothing." / button "Preview" | Settings > Maintenance | same | function kept | health.rs:38, 52, 73, 108, 116-118 |
| 3.15 | "Clean up old data" / "Deletes the leftover files the preview lists. Recordings stay." / button "Clean up" | Settings > Maintenance | same | function kept | health.rs:39, 53, 61, 74, 109, 128 |
| 3.15 | "Repair database" / "Rebuilds a damaged database from what can still be read." / button "Repair" | Settings > Maintenance | same | function kept | health.rs:40, 54, 61, 75, 110, 129 |
| 3.15 | "Delete the leftover files the preview lists?" / "Rebuild the database from what can still be read?" with "Can | Settings > Maintenance | same | function kept | health.rs:126-132, 232-237, 250-253, 292-324 |
| 3.15 | run result under each row | Settings > Maintenance | same | function kept | health.rs:369-395 |
| 3.15 | repairs note (info notice) | Settings > Maintenance | same | function kept | health.rs:326-339, 426 |

## New rows

| Item | After | Status | Why it matters |
| --- | --- | --- | --- |
| Sidebar group "Chats" | holds chat history in the one sidebar | new | replaces the second list on the Chat page |
| Default page | Chat when no `--section` is given (Timeline today); Timeline when the chat plugin is off | new | Chat is the primary page |
| Window app name | "Misa" in the Dock, the app menu and the window title | new | the name "Misa Timeline" is retired |
| Menu bar item Open Timeline | passes the section `timeline`, so it still opens Timeline | new | the default page changed to Chat |

## Changed outside the window

| Item | Today | After | Status | Why it matters | Evidence |
| --- | --- | --- | --- | --- | --- |
| Never-recorded rule for the window | leaves out apps whose name contains "misa timeline" | leaves out apps whose name contains "misa" | changed | another app with "misa" in its name would not be recorded | crates/misa-engine/src/recording_config.rs:270; crates/misa-core/src/window_pattern.rs:81 |
