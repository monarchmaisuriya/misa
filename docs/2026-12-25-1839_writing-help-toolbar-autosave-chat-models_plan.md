# Writing help toolbar, autosave and chat model picker: plan

Date: 2026-12-25

## Task brief

- **Goal.** Writing help behaves like the reference product it is modelled on (credited in `THIRD_PARTY_LICENSES.md`): selecting text opens a small toolbar of actions, a model action shows its result in a card with Replace, Retry and Copy, and a suggestion never repeats letters already typed. The Chat composer changes the runner and model in place. The window saves every setting as it changes and stops showing a finished Set up.
- **Problem.**
  1. The action bar never appeared. With no actions picked in settings, the bar built zero items, and "Show when I select text" defaulted to off.
  2. A selection made with the keyboard never triggered the bar; only pointer events did.
  3. A suggestion could start with the word being typed ("ght, it just..." after "right"), and stayed on screen while text was selected.
  4. In apps that give no caret bounds, the suggestion drew as a boxed label under the field.
  5. The Chat composer showed the runner as a fixed badge.
  6. Settings pages had Save and Discard buttons. The Writing page showed the Set up group with every row done.
- **Done means.**
  - Selecting enough text opens the toolbar after 350 ms, under the selection when the app reports where it is. With none picked, the toolbar shows a usual set of eight actions, then More and Close.
  - The toolbar shortcut makes the toolbar active: digits pick an action, Escape closes it.
  - A model action opens a result card: working, then the result. Return replaces, Command-R retries, Command-C copies, Escape closes. A result from an older run is dropped.
  - No suggestion is drawn while text is selected. A reply that starts with the word being typed has that word removed.
  - An estimated caret in an empty field draws the suggestion inline; in a field with text it draws as a label.
  - The field reader also asks for the caret by text marker and reports the selection's place.
  - The Chat composer's runner badge opens a menu of runners and local models and saves the choice. A second menu holds quick options.
  - Every settings control saves on change; no Save or Discard remains. Confirmation dialogs keep Cancel.
  - The Set up group and the Get started page are not shown once every step is done.
  - All tests pass; a signed bundle builds.
- **In scope.** `crates/misa-engine/src/writing/{service,overlay,tap}.rs`, `crates/misa-a11y/src/typing.rs`, `typing/macos.rs`, `crates/misa-writing/src/{clean,settings}.rs`, `crates/misa-window/src/pages/{chat,writing,settings,models,get_started}.rs`, `parts.rs`, `ui/{input,textarea}.rs`.
- **Out of scope.** Streaming text into the result card, an "expand" action, matching the host app's font.
- **Constraints.** No feature is removed. macOS only. No source project is named in code and none of its code is copied. Tests never send keys to real apps or read real field content.

### Approved actions

- [ ] Commit on branch `writing-help-parity-autosave-chat-models`
- [ ] Push that branch

### Parked

- Fast-forward `main` on GitHub, tag and publish a release, replace the installed app.

## Diagnosis card

- **Symptom.** The action bar does not appear on selected text; in a chat app the suggestion is a boxed label that repeats "ght".
- **Mechanism.** The bar's item list came only from the stored `action_bar.actions`, which is empty by default, so there was nothing to draw. The bar's trigger ran only on pointer signals. The suggestion cleaner compared the reply with the text before the caret by suffix only, so a reply restating the whole current word passed. The service kept a suggestion while a selection stood.
- **Owning layer.** The writing service decides what floats and when; the cleaner decides what a suggestion may contain; the settings type decides the defaults.
- **Structural fix.** One pure function builds the bar's items and falls back to the usual set. Selection changes are checked after every typed and pointer signal. The cleaner strips the word being typed. The service refuses a suggestion while text is selected.
- **Recurrence test.** Each rule has a test that fails when the rule is removed.

### Hypothesis ledger

| Theory | Status |
| --- | --- |
| Empty default action list built zero items | confirmed by reading the code; fixed and tested |
| "Show when I select text" defaulted to off | confirmed; default is now on |
| Keyboard selections never triggered the bar | confirmed; fixed |
| The reply repeated the word being typed | confirmed by a failing test; fixed |
| The caret is not reported by Chromium-based apps | open: text-marker fallback added, effect not measured in a real app |

## Decision log

- The toolbar waits 350 ms after a selection settles, so a drag in progress does not flash it.
- A result card carries a run number; a late result from an earlier run is dropped instead of replacing newer text.
- A stored "Show when I select text: off" is kept as stored; only the default changed.
- Confirmation dialogs keep Cancel: they guard deletes, which autosave does not cover.
- Inline text for an estimated caret is limited to an empty field, because there the estimate is the field's start and cannot overlap typed text.

## Review outcome

A fresh reader checked the diff. Fixed:

- A result replaces text only while the selection it was made from still stands; otherwise it goes to the clipboard. The card closes when the selection changes, so it cannot take a Return key meant for the app.
- A result whose card went away with its field goes to the clipboard, never into the field that has focus now.
- A second Retry while a result is being worked on is ignored and does not orphan the answer on its way.
- The toolbar does not reopen for a selection it was already used or closed on.
- A request to Misa, once started, finishes even when its page closes.
- A refused change shows "Not saved" beside the page title.

Left as is:

- A text field saves when it loses focus or on Enter. Closing the window while still typing in a field does not save that field.
- The Get started page counts a job with no runner as needing nothing.
- The Chat composer's two menus save without a shared order.
- The field reader makes up to six more accessibility calls when an app reports no caret, and switches on fuller accessibility for a fixed list of apps. The cost per key was not measured.

## Inline suggestion layout and spacing

Two defects seen in a multi-line message field, both fixed at the layer that owns them.

- A suggestion ran past the field's right edge. Cause: the layout cut inline text only at the screen's edge and never used the field's frame. Fix: the overlay computes the room from the field (`ghost_room`) and wraps whole words inside it (`ghost_lines`), up to four lines. A one-line field shows only the words that fit. A wrapped suggestion shows no accept key.
- A suggestion was glued to the finished word before it ("themes" + "by"). Cause: the model is asked for the words that come next, so its reply has no leading space, and cleaning only ever removed a space. Fix: `spaced` in `crates/misa-writing/src/clean.rs` adds a space after closing punctuation, and after a correctly spelled word that the suggestion's first word would turn into a non-word. The rest of a word being typed ("isl" + "and") stays joined. The macOS spelling checker answers the word question; with no answer in 300 ms the suggestion is left as it is.

Limits: wrapped lines start 8 points inside the field's left edge, a fixed inset, so in a field with wide padding they can sit left of the typed text. A typed word that is itself misspelled gets no added space. The typo fix is offered only right after a word is finished, so a typo two words back is not offered again.

## Suggestion speed

Symptom: a suggestion appears late after a pause in typing.

Causes, each read in the code:

- The model call asked for the whole reply in one piece (`"stream": false`), so nothing showed until the last word was generated.
- A request for text that had since changed was left running. Ollama queues requests when it is busy (https://docs.ollama.com/faq), so the next request could wait behind it.
- The request set no `keep_alive`, so Ollama unloaded the model after its default 5 minutes (same page) and the next suggestion waited for the model to load.

Fix, at the layers that own each cause:

- `ollama_complete` in `crates/misa-jobs/src/runner.rs` streams the reply and hands over the text so far as it arrives.
- The suggestion state machine in `crates/misa-writing/src/suggest.rs` shows words that arrive early. A key acts on exactly what is on screen: accepting or typing over early words keeps them and drops the rest of that answer.
- The service in `crates/misa-engine/src/writing/service.rs` sends only finished words, settles the leading space once per request, and stops the request as soon as its answer is no longer wanted.
- Each request asks Ollama to keep the model loaded for 30 minutes.

Limits:

- The time the model needs for its first word is unchanged. A smaller suggestion model is the largest gain left, and it is chosen on the Writing page.
- The wait before asking (`delay_ms`) is unchanged. It is a setting on the Writing page.
- The model stays in memory for 30 minutes after the last suggestion. This time is not a setting.
- Not verified: that Ollama stops generating when the client closes the connection. Check: watch `ollama ps` and its log while a request is stopped mid-reply.
- Not measured: the wait before and after, because a test must not send a real prompt to Ollama.

## Changes after the independent read

- A suggestion is drawn inline only when every word of it fits in its field. Otherwise it is drawn as the label box. Reason: the accept keys insert the whole suggestion, so words that are not drawn would be inserted unseen.
- A result card takes a key only when it shows that key's button: Command-R on a failed card, Command-C on a shown or ready card, Return on a ready card. One function decides both the buttons and the keys.
- The daily note switch and an app rule's switches send the text on screen, not the last saved text. Reason: a text edit is sent when its field loses focus, so a switch pressed next would send the old text and undo the edit.
- A refused change is said on the row that holds the pressed control (quiet hours, spoken replies, each shortcut).
- Toolbar buttons show an icon alone, with the action's name as a tooltip. "Names in the action bar" on the Writing page writes the names again. The usual toolbar holds four actions (rephrase, fix grammar, shorten, translate); the rest are under More.
- Settings, App has an About group: what Misa is, its version, its author and its source.

Known and not changed:

- Chat's "speak replies" switch sends the whole voice setting from a reading up to 2 seconds old, so it can overwrite a voice setting changed elsewhere in that time.
- The spelling check can hold the suggestion stream for up to 300 ms, twice.
- After Copy on a result card the card closes, so Replace is no longer offered.
- A model stream that closes without its end marker is taken as complete.
- On the Writing page one refused value blocks later saves, because the page saves the whole settings object.
- Return pressed right after clicking away from a ready card can be taken by the card.

## Not verified

- The icon-only toolbar and its tooltips were not seen in a real app.

- The toolbar, result card and the chat-app caret were not seen in a real app; that needs an installed build.
- The changed window pages were checked by their rendered HTML in tests, not in a real window.
- Whether Chromium-based apps answer the text-marker attributes.
