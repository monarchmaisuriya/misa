use super::*;
use crate::fake_misa::FakeMisa;
use serde_json::{json, Value};
use std::sync::Arc;

const NOW: i64 = 1_800_000_000_000;

/// Settings with a control of their own, drawn outside the plain fields.
const OWN_CONTROLS: [&str; 6] =
    ["/enabled", "/action_bar/actions", "/actions/disabled", "/actions/custom", "/extensions/allowed", "/apps/rules"];

const PAGES: [Section; 5] =
    [Section::Writing, Section::WritingAids, Section::WritingSelection, Section::WritingKeys, Section::WritingApps];

/// All five pages, one after another.
fn html(page: Writing) -> String {
    PAGES.into_iter().map(|section| html_of(section, page.clone())).collect()
}

fn html_of(section: Section, page: Writing) -> String {
    #[component]
    fn Shown(page: Writing, section: Section) -> Element {
        rsx! { WritingView { page, section, now: NOW, on: |_| {} } }
    }
    let mut dom = VirtualDom::new_with_props(Shown, ShownProps { page, section });
    dom.rebuild_in_place();
    crate::page::keep_sample(dioxus_ssr::render(&dom))
}

fn run<T>(work: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(work)
}

fn defaults() -> Value {
    serde_json::to_value(WritingSettings::default()).unwrap()
}

fn status() -> Value {
    json!({ "running": false, "reason": "Writing help is switched off.", "input_monitoring": true, "accessibility": false, "paused_until_ms": null, "learned": { "phrases": 12, "names": 3 } })
}

fn state(settings: &Value) -> String {
    json!({ "settings": settings, "status": status(), "key_names": ["Tab", "Grave", "Escape"] }).to_string()
}

fn add_ons(state: &str) -> String {
    json!({ "enabled": true, "folder": "/tmp/add-ons", "extensions": [
        { "identifier": "com.example.count", "name": "Word tools", "description": "Counts and sorts.", "version": "1.2.0", "state": state, "error": null, "actions": [{ "id": "ext:com.example.count:0", "title": "Count words", "type": "script" }] },
        { "identifier": "com.example.broken", "name": "Broken", "description": "", "version": "0.1.0", "state": "invalid", "error": "The manifest has no actions.", "actions": [] },
    ] })
    .to_string()
}

fn counts(shown: u64) -> Value {
    json!({ "shown": shown, "accepted": shown / 2, "words_accepted": shown, "typos_fixed": 4, "snippets_expanded": 5, "emoji_inserted": 6, "actions_run": 7 })
}

fn stats(shown: u64) -> String {
    let mut day = counts(shown);
    day["day"] = json!("2026-12-24");
    json!({ "enabled": true, "total": counts(shown), "average_wait_ms": 420, "days": [day] }).to_string()
}

/// A running Misa that keeps nothing: a saved settings object comes back as
/// sent, and a suggestion model named `missing` is refused in Misa's words.
fn misa() -> FakeMisa {
    FakeMisa::running(Arc::new(|method, route, body| match (method, route) {
        ("get", "/control/writing") => (200, state(&defaults())),
        ("put", "/control/writing") if body["settings"]["suggestions"]["model"] == "missing" => {
            (400, json!({ "error": "The model \"missing\" is not pulled in Ollama." }).to_string())
        }
        ("put", "/control/writing") => (200, state(&body["settings"])),
        ("get", "/control/writing/extensions") => (200, add_ons("off")),
        ("post", "/control/writing/extensions/com.example.count/on") => (200, add_ons("on")),
        ("post", "/control/writing/extensions/com.example.broken/on") => (400, json!({ "error": "The manifest has no actions." }).to_string()),
        ("get", "/control/writing/stats") => (200, stats(40)),
        ("delete", "/control/writing/stats") => (200, stats(0)),
        ("post", "/control/writing/pause") if body["minutes"] == 0 => (200, json!({ "paused_until_ms": null }).to_string()),
        ("post", "/control/writing/pause") => (200, json!({ "paused_until_ms": NOW + 20 * 60_000 }).to_string()),
        ("delete", "/control/writing/learned") => (200, json!({ "phrases": 0, "names": 0 }).to_string()),
        _ => (404, "{}".to_string()),
    }))
}

fn carry_out(page: &mut Writing, work: Vec<Do>, misa: &FakeMisa) {
    let mut queue = work;
    while let Some(next) = queue.pop() {
        let done = run(perform(next, &misa.data_dir()));
        queue.extend(page.done(done));
    }
}

fn opened(misa: &FakeMisa) -> Writing {
    let mut page = Writing::default();
    let work = page.opened();
    carry_out(&mut page, work, misa);
    assert_eq!(page.shown, Shown::Live);
    page
}

fn press(page: &mut Writing, act: Act, misa: &FakeMisa) {
    let work = page.act(act);
    carry_out(page, work, misa);
}

fn typed(path: &str, text: &str) -> Act {
    Act::Type { path: path.into(), text: text.into() }
}

fn draft(name: &str, text: &str) -> Act {
    Act::Draft { name: name.into(), text: text.into() }
}

/// The last settings object the page saved.
fn saved_body(misa: &FakeMisa) -> Value {
    misa.all_sent().into_iter().rev().find(|(method, route, _)| method == "put" && route == "/control/writing").expect("nothing was saved").2
}

/// Every path in the settings that ends in a value: a switch, a number, a
/// text, a list or a table of the person's own entries.
fn leaves(value: &Value, path: String, found: &mut Vec<String>) {
    match value {
        Value::Object(fields) if !fields.is_empty() => {
            for (name, inner) in fields {
                leaves(inner, format!("{path}/{name}"), found);
            }
        }
        _ => found.push(path),
    }
}

fn fields() -> Vec<Field> {
    PARTS.iter().flat_map(|part| part.fields.iter().copied()).collect()
}

/// A value the field takes that differs from its default, as it is typed.
fn another(field: &Field, now: &Value) -> String {
    match field.kind {
        Kind::Number { min, max, .. } => (if now.as_u64() == Some(max) { min } else { max }).to_string(),
        // Each key gets its own letter: two commands cannot share a key.
        Kind::Key => {
            let at = fields().iter().filter(|other| other.kind == Kind::Key).position(|other| other.path == field.path).unwrap();
            format!("Control+Option+{}", (b'A' + at as u8) as char)
        }
        Kind::Choice(choices) => choices.iter().map(|(value, _)| *value).find(|value| now != value && now.to_string() != *value).unwrap().into(),
        _ if field.path == "/actions/search_url" => "https://example.com/find?q={query}".into(),
        _ => "Something else".into(),
    }
}

#[test]
fn every_setting_has_a_control_on_the_page() {
    let mut found = Vec::new();
    leaves(&defaults(), String::new(), &mut found);
    let page = html(opened(&misa()));
    let drawn: Vec<&str> = fields().iter().map(|field| field.path).chain(OWN_CONTROLS).collect();
    for path in &found {
        assert!(drawn.contains(&path.as_str()), "{path} has no control");
        assert!(page.contains(&format!("id=\"{path}")), "{path} is not on the page");
    }
    assert_eq!(drawn.len(), found.len(), "a control names a setting that does not exist");
}

#[test]
fn a_change_to_every_field_is_saved_at_once_as_one_whole_settings_object() {
    let misa = misa();
    let mut page = opened(&misa);
    let before = defaults();
    let mut expected = before.clone();
    for field in fields() {
        let now = before.pointer(field.path).unwrap();
        let path = field.path.to_string();
        let (act, value) = match field.kind {
            Kind::Switch => (Act::Flip(path), json!(!now.as_bool().unwrap())),
            Kind::Number { .. } => {
                let text = another(&field, now);
                (typed(field.path, &text), json!(text.parse::<u64>().unwrap()))
            }
            Kind::Choice(_) => {
                let value = another(&field, now);
                // A choice among numbers is saved as a number, as Misa takes it.
                let saved = if now.is_number() { serde_json::from_str(&value).unwrap() } else { json!(value) };
                (Act::Pick { path, value }, saved)
            }
            Kind::Words { .. } => {
                press(&mut page, draft(field.path, " Fresh entry "), &misa);
                let mut list = now.as_array().unwrap().clone();
                list.push(json!("Fresh entry"));
                (Act::Add(path), Value::Array(list))
            }
            Kind::Text | Kind::LongText | Kind::Key => {
                let text = another(&field, now);
                (typed(field.path, &text), json!(text))
            }
        };
        let text_field = matches!(act, Act::Type { .. });
        misa.all_sent();
        press(&mut page, act, &misa);
        *expected.pointer_mut(field.path).unwrap() = value;
        if text_field {
            // Typing sends nothing; leaving the field or pressing Enter does.
            assert_eq!(misa.all_sent(), Vec::new(), "{} was sent while it was typed", field.path);
            assert_eq!(page.save_state(), SaveState::Idle);
            press(&mut page, Act::Commit, &misa);
        }
        assert_eq!(saved_body(&misa), json!({ "settings": expected }), "{}", field.path);
        assert!(!page.unsaved(), "{} was not saved by its change", field.path);
        assert_eq!(page.save_state(), SaveState::Saved);
    }
    press(&mut page, Act::Flip("/enabled".into()), &misa);
    expected["enabled"] = json!(true);

    assert_eq!(saved_body(&misa), json!({ "settings": expected }));
    // Leaving a field with nothing changed sends nothing.
    misa.all_sent();
    press(&mut page, Act::Commit, &misa);
    assert_eq!(misa.all_sent(), Vec::new());
    let shown = html(page.clone());
    assert!(!shown.contains("id=\"save\"") && !shown.contains("id=\"discard\"") && !shown.contains("unsaved"), "the page has no save bar");
    assert!(shown.contains("Saved</span>"), "the page says the change was saved");
    assert!(!page.unsaved(), "what Misa answered is now the saved state");
    assert_eq!(serde_json::to_value(&page.saved).unwrap(), expected);
    assert_eq!(page.refused, None);
}

#[test]
fn a_refused_save_shows_misa_s_words_and_keeps_the_edits() {
    let misa = misa();
    let mut page = opened(&misa);
    press(&mut page, typed("/suggestions/model", "missing"), &misa);
    press(&mut page, typed("/personal/instructions", "British spelling."), &misa);
    press(&mut page, typed("/suggestions/model", "missing"), &misa);
    press(&mut page, Act::Commit, &misa);

    assert_eq!(page.refused.as_deref(), Some("The model \"missing\" is not pulled in Ollama."));
    assert_eq!(page.refused_at.as_deref(), Some("/suggestions/model"));
    assert_eq!(page.save_state(), SaveState::Refused, "a refused change is not called saved");
    assert_eq!(page.edited.suggestions.model, "missing");
    assert_eq!(page.edited.personal.instructions, "British spelling.");
    assert_eq!(page.saved, WritingSettings::default());
    assert!(page.unsaved() && !page.saving);
    let shown = html(page.clone());
    assert!(shown.contains("role=\"alert\""));
    assert!(shown.contains("is not pulled in Ollama."));
    assert!(shown.contains("British spelling."));
    // The refusal sits in the row of the setting that caused it.
    let row = shown.split("id=\"/suggestions/model\"").nth(1).unwrap().split("id=\"/suggestions/").next().unwrap();
    assert!(row.contains("Not saved: The model"), "{row}");
    for section in PAGES {
        assert_eq!(html_of(section, page.clone()).matches("Not saved:").count(), 1, "{section:?} says it once");
    }

    // A change to another setting is refused for the same reason, which stays where it was.
    misa.all_sent();
    press(&mut page, Act::Flip("/enabled".into()), &misa);
    assert_eq!(saved_body(&misa)["settings"]["suggestions"]["model"], "missing");
    assert_eq!(page.refused_at.as_deref(), Some("/suggestions/model"));
    assert!(page.edited.enabled && page.edited.suggestions.model == "missing", "nothing typed goes back by itself");

    // A model Misa takes saves everything kept so far and takes the refusal away.
    press(&mut page, typed("/suggestions/model", "small"), &misa);
    press(&mut page, Act::Commit, &misa);
    assert_eq!((page.refused.clone(), page.refused_at.clone()), (None, None));
    assert!(!page.unsaved() && page.saved.enabled && page.saved.personal.instructions == "British spelling.");
    assert!(!html(page).contains("Not saved:"));
}

#[test]
fn a_refusal_of_a_setting_without_a_row_of_its_own_shows_at_the_top_of_its_group() {
    let mut page = opened(&misa());
    page.done(Done::Saved(page.edited.clone(), Err("Two rules name one app.".into())));
    let shown = html(page.clone());
    assert!(shown.split("aria-label=\"Set up\"").next().unwrap().contains("Not saved: Two rules name one app."), "with no setting to blame it is at the top of the page");

    page.act(draft("app", "com.apple.mail"));
    page.act(Act::AddApp);
    page.done(Done::Saved(page.edited.clone(), Err("That app cannot be listed.".into())));
    assert!(html_of(Section::WritingKeys, page.clone()).contains("Not saved: That app cannot be listed."), "another page still says it");
    let shown = html_of(Section::WritingApps, page);
    let group = shown.split("aria-label=\"Apps\"").nth(1).unwrap_or_else(|| panic!("{shown}"));
    let before_rows = group.split("Rules per app").next().unwrap();
    assert!(before_rows.contains("Not saved: That app cannot be listed.") && shown.matches("Not saved:").count() == 1, "{before_rows}");
}

#[test]
fn a_change_made_while_a_save_is_on_its_way_is_sent_when_that_save_ends() {
    let misa = misa();
    let mut page = opened(&misa);
    let first = page.act(Act::Flip("/enabled".into()));
    assert_eq!(first.len(), 1);
    assert_eq!(page.save_state(), SaveState::Saving);
    // Two more changes while the first is on its way: neither is sent yet.
    assert_eq!(page.act(Act::Flip("/typos/enabled".into())), Vec::new());
    assert_eq!(page.act(typed("/personal/instructions", "Short sentences.")), Vec::new());
    assert_eq!(page.act(Act::Commit), Vec::new());

    let done = run(perform(first.into_iter().next().unwrap(), &misa.data_dir()));
    let next = page.done(done);
    assert_eq!(page.save_state(), SaveState::Saving, "the later changes are still to be saved");
    assert_eq!(next, vec![Do::Save(page.edited.clone())], "one save carries everything changed meanwhile");
    assert!(page.saved.enabled && page.unsaved());
    carry_out(&mut page, next, &misa);
    assert!(!page.unsaved() && !page.saving);
    assert_eq!(page.save_state(), SaveState::Saved);
    let saved = saved_body(&misa);
    assert_eq!(saved["settings"]["personal"]["instructions"], "Short sentences.");
    assert_eq!(saved["settings"]["typos"]["enabled"], json!(!WritingSettings::default().typos.enabled));

    // A refused save is not sent again unchanged, but a change made meanwhile is.
    let refused = page.act(Act::Pick { path: "/apps/mode".into(), value: "only_listed".into() });
    page.act(Act::Flip("/enabled".into()));
    let again = page.done(Done::Saved(page.saved.clone(), Err("No.".into())));
    assert_eq!((refused.len(), again), (1, vec![Do::Save(page.edited.clone())]));
    assert_eq!(page.done(Done::Saved(page.edited.clone(), Err("No.".into()))), Vec::new());
    assert!(page.unsaved() && !page.saving && page.refused.as_deref() == Some("No."));
}

#[test]
fn a_limit_the_page_can_check_itself_is_not_sent() {
    let misa = misa();
    let mut page = opened(&misa);
    press(&mut page, typed("/actions/translate_to", " "), &misa);
    misa.all_sent();
    press(&mut page, Act::Commit, &misa);
    assert_eq!(misa.all_sent(), Vec::new());
    assert_eq!(page.refused.as_deref(), Some("actions.translate_to is empty; name a language"));
    assert_eq!(page.edited.actions.translate_to, " ");
    let shown = html(page);
    let row = shown.split("id=\"/actions/translate_to\"").nth(1).unwrap().split("id=\"/actions/").next().unwrap();
    assert!(row.contains("Not saved: actions.translate_to is empty; name a language"), "{row}");
}

#[test]
fn a_key_is_checked_as_it_is_typed_and_saved_in_its_one_spelling() {
    let misa = misa();
    let mut page = opened(&misa);
    press(&mut page, typed("/keys/accept_all", "Option+Hyper"), &misa);
    assert!(page.problem("/keys/accept_all").is_some());
    assert_eq!(page.edited.keys, page.saved.keys, "a key that cannot be read changes nothing");
    assert_eq!(page.text("/keys/accept_all"), "Option+Hyper", "what was typed stays in the field");
    assert!(html(page.clone()).contains("role=\"alert\""));
    assert_eq!(page.act(Act::Commit), Vec::new(), "a key that cannot be read is not sent");
    // Another setting saves by itself, and the key's text and its message stay.
    press(&mut page, Act::Flip("/typos/enabled".into()), &misa);
    assert!(!page.unsaved());
    assert_eq!(page.text("/keys/accept_all"), "Option+Hyper");
    assert!(page.problem("/keys/accept_all").is_some());

    press(&mut page, typed("/keys/accept_all", "cmd+k"), &misa);
    assert_eq!(page.problem("/keys/accept_all"), None);
    press(&mut page, Act::Commit, &misa);
    assert_eq!(saved_body(&misa)["settings"]["keys"]["accept_all"], "Command+K");
    assert_eq!(page.text("/keys/accept_all"), "Command+K");
}

#[test]
fn each_writing_key_is_recorded_by_pressing_it_and_may_stand_alone() {
    let misa = misa();
    let drawn = html(opened(&misa));
    let keys: Vec<Field> = fields().into_iter().filter(|field| field.kind == Kind::Key).collect();
    assert_eq!(keys.len(), 10);
    for field in keys {
        assert!(drawn.contains(&format!("<button id=\"{}\"", field.path)), "{} has no recorder", field.path);
        assert!(!drawn.contains(&format!("{}:off", field.path)), "{} cannot be switched off", field.path);
    }
    assert!(drawn.contains("Dismiss: Escape. Press to record another key."));
    // The recorder gives a writing key without asking for a modifier.
    assert_eq!(crate::key_recorder::hear("Escape", Default::default(), false), crate::key_recorder::Heard::Key("Escape".into()));
}

#[test]
fn a_number_outside_its_range_is_named_and_not_saved() {
    let misa = misa();
    let mut page = opened(&misa);
    for wrong in ["0", "41", "many", ""] {
        press(&mut page, typed("/suggestions/max_words", wrong), &misa);
        assert_eq!(page.problem("/suggestions/max_words").as_deref(), Some("Write a number from 1 to 40."), "{wrong:?}");
        assert_eq!(page.edited.suggestions.max_words, 12);
        assert_eq!(page.act(Act::Commit), Vec::new());
        assert_eq!(page.text("/suggestions/max_words"), wrong, "what was typed stays in the field");
    }
    press(&mut page, typed("/suggestions/max_words", "40"), &misa);
    assert_eq!(page.problem("/suggestions/max_words"), None);
    assert_eq!(page.edited.suggestions.max_words, 40);
}

#[test]
fn removing_a_saved_word_waits_for_review_before_editing_or_saving() {
    let mut page = Writing { shown: Shown::Live, ..Writing::default() };
    page.edited.typos.ignore_words = vec!["First".into(), "Second".into()];
    page.saved = page.edited.clone();
    let work = page.act(Act::Remove { path: "/typos/ignore_words".into(), entry: "First".into() });
    assert_eq!(page.edited.typos.ignore_words, ["First", "Second"], "word removed before review");
    assert!(work.is_empty(), "save queued before review");
    assert!(!page.saving);
}

#[test]
fn list_entries_are_added_once_and_removed() {
    let misa = misa();
    let mut page = opened(&misa);
    for word in ["Misa", "misa-dioxus", "Misa", "  "] {
        press(&mut page, draft("/typos/ignore_words", word), &misa);
        press(&mut page, Act::Add("/typos/ignore_words".into()), &misa);
    }
    assert_eq!(page.edited.typos.ignore_words, ["Misa", "misa-dioxus"]);
    press(&mut page, Act::Remove { path: "/typos/ignore_words".into(), entry: "Misa".into() }, &misa);
    let review = page.review_id;
    press(&mut page, Act::ConfirmRemoval(review), &misa);
    assert_eq!(page.edited.typos.ignore_words, ["misa-dioxus"]);
}

#[test]
fn own_actions_are_added_edited_switched_and_removed() {
    let misa = misa();
    let mut page = opened(&misa);
    press(&mut page, Act::AddAction, &misa);
    assert_eq!(page.said.get("actions").map(String::as_str), Some("An action needs a name and an instruction."));

    press(&mut page, draft("action_title", "Make it shout!"), &misa);
    press(&mut page, draft("action_instruction", "Rewrite the text in capital letters."), &misa);
    press(&mut page, Act::AddAction, &misa);
    press(&mut page, draft("action_title", "Make it shout"), &misa);
    press(&mut page, draft("action_instruction", "Louder."), &misa);
    press(&mut page, Act::AddAction, &misa);
    let ids: Vec<&str> = page.edited.actions.custom.iter().map(|action| action.id.as_str()).collect();
    assert_eq!(ids, ["make_it_shout", "make_it_shout_2"], "each action gets its own id from its name");
    assert!(page.said.is_empty() && page.drafts.is_empty());

    press(&mut page, typed("/actions/custom/0/title", "Shout"), &misa);
    press(&mut page, Act::Flip("/actions/custom/0/enabled".into()), &misa);
    press(&mut page, Act::RemoveAction("make_it_shout_2".into()), &misa);
    let review = page.review_id;
    press(&mut page, Act::ConfirmRemoval(review), &misa);
    assert_eq!(
        saved_body(&misa)["settings"]["actions"]["custom"],
        json!([{ "id": "make_it_shout", "title": "Shout", "instruction": "Rewrite the text in capital letters.", "enabled": false }])
    );
}

#[test]
fn built_in_actions_are_switched_off_and_the_bar_s_actions_are_picked_in_order() {
    let misa = misa();
    let mut page = opened(&misa);
    press(&mut page, Act::SwitchAction("translate".into()), &misa);
    press(&mut page, Act::SwitchAction("synonyms".into()), &misa);
    press(&mut page, Act::SwitchAction("translate".into()), &misa);
    assert_eq!(page.edited.actions.disabled, ["synonyms"]);

    for id in ["shorten", "rephrase", "shorten", "shorten"] {
        press(&mut page, Act::PickBarAction(id.into()), &misa);
    }
    assert_eq!(page.edited.action_bar.actions, ["rephrase", "shorten"]);
    let shown = html(page);
    assert!(shown.contains("id=\"/actions/disabled:synonyms\""));
    assert!(shown.contains("id=\"/action_bar/actions:shorten\""));
}

#[test]
fn an_app_rule_is_added_changed_and_removed_and_the_mode_is_picked() {
    let misa = misa();
    let mut page = opened(&misa);
    press(&mut page, Act::AddApp, &misa);
    assert_eq!(page.said.get("apps").map(String::as_str), Some("Write the app's identifier, for example com.apple.mail."));
    press(&mut page, draft("app", " com.apple.mail "), &misa);
    press(&mut page, Act::AddApp, &misa);
    press(&mut page, draft("app", "com.apple.Notes"), &misa);
    press(&mut page, Act::AddApp, &misa);
    press(&mut page, Act::Flip("/apps/rules/com.apple.mail/suggestions".into()), &misa);
    press(&mut page, Act::Flip("/apps/rules/com.apple.mail/compatibility".into()), &misa);
    press(&mut page, Act::Pick { path: "/apps/rules/com.apple.mail/insert".into(), value: "paste".into() }, &misa);
    press(&mut page, typed("/apps/rules/com.apple.mail/instructions", "Formal."), &misa);
    press(&mut page, Act::RemoveApp("com.apple.Notes".into()), &misa);
    let review = page.review_id;
    press(&mut page, Act::ConfirmRemoval(review), &misa);
    press(&mut page, Act::Pick { path: "/apps/mode".into(), value: "only_listed".into() }, &misa);
    assert!(html(page.clone()).contains("id=\"/apps/rules/com.apple.mail/instructions\""));

    assert_eq!(
        saved_body(&misa)["settings"]["apps"],
        json!({ "mode": "only_listed", "rules": { "com.apple.mail": { "suggestions": false, "insert": "paste", "compatibility": true, "instructions": "Formal." } } })
    );
}

#[test]
fn an_add_on_is_switched_by_its_own_route_and_a_refusal_stays_on_the_page() {
    let misa = misa();
    let mut page = opened(&misa);
    let shown = html(page.clone());
    for words in ["Word tools", "Counts and sorts.", "Count words", "The manifest has no actions.", "/tmp/add-ons"] {
        assert!(shown.contains(words), "{words}");
    }

    press(&mut page, Act::SwitchExtension { identifier: "com.example.count".into(), on: true }, &misa);
    let asked: Vec<String> = misa.all_sent().into_iter().map(|(method, route, _)| format!("{method} {route}")).collect();
    assert!(asked.contains(&"post /control/writing/extensions/com.example.count/on".to_string()));
    assert_eq!(page.extensions.as_ref().unwrap().extensions[0].state, "on");
    assert_eq!(asked.last().unwrap(), "get /control/writing", "the settings are read again, since Misa changed which add-ons are allowed");

    press(&mut page, Act::SwitchExtension { identifier: "com.example.broken".into(), on: true }, &misa);
    assert_eq!(page.said.get("extensions").map(String::as_str), Some("The manifest has no actions."));
}

#[test]
fn reading_again_keeps_unsaved_edits_but_takes_misa_s_allowed_add_ons() {
    let mut allowed = defaults();
    allowed["extensions"]["allowed"] = json!({ "com.example.count": "abc" });
    let mut page = Writing::default();
    let read = |settings: &Value| Done::Read(0, Ok(Some(Box::new(Read { state: serde_json::from_str(&state(settings)).unwrap(), extensions: serde_json::from_str(&add_ons("on")).unwrap(), stats: serde_json::from_str(&stats(1)).unwrap(), models: Vec::new() }))));
    page.done(read(&defaults()));
    page.act(typed("/personal/instructions", "Short sentences."));
    page.done(read(&allowed));
    assert_eq!(page.edited.personal.instructions, "Short sentences.");
    assert_eq!(page.edited.extensions.allowed.get("com.example.count").map(String::as_str), Some("abc"));
    assert_eq!(page.saved.extensions.allowed.len(), 1);
}

#[test]
fn pausing_resuming_clearing_and_forgetting_each_use_their_route() {
    let misa = misa();
    let mut page = opened(&misa);
    misa.all_sent();
    press(&mut page, draft("pause_minutes", "20"), &misa);
    press(&mut page, Act::Pause, &misa);
    assert_eq!(misa.sent(), ("post".into(), "/control/writing/pause".into(), json!({ "minutes": 20 })));
    assert_eq!(page.status.as_ref().unwrap().paused_until_ms, Some(NOW + 20 * 60_000));
    assert!(html(page.clone()).contains("Writing help is paused for 20 more minutes."));
    press(&mut page, Act::Resume, &misa);
    assert_eq!(misa.sent().2, json!({ "minutes": 0 }));
    assert_eq!(page.status.as_ref().unwrap().paused_until_ms, None);

    press(&mut page, draft("pause_minutes", "0"), &misa);
    press(&mut page, Act::Pause, &misa);
    assert_eq!(misa.all_sent(), Vec::new());
    assert_eq!(page.said.get("pause").map(String::as_str), Some("Write a number of minutes from 1 to 240."));

    // Clearing and forgetting ask first.
    press(&mut page, Act::Ask(Ask::ClearStats), &misa);
    assert!(html(page.clone()).contains("Clear the counts?"));
    assert_eq!(misa.all_sent(), Vec::new());
    let id = page.review_id;
    press(&mut page, Act::Cancel(id), &misa);
    assert_eq!(page.asking, None);
    press(&mut page, Act::Ask(Ask::ClearStats), &misa);
    let id = page.review_id;
    press(&mut page, Act::Confirm(Ask::ClearStats, id), &misa);
    assert_eq!(misa.sent().0, "delete");
    assert_eq!(page.stats.as_ref().unwrap().total.shown, 0);

    press(&mut page, Act::Ask(Ask::Forget), &misa);
    let id = page.review_id;
    press(&mut page, Act::Confirm(Ask::Forget, id), &misa);
    assert_eq!(misa.sent(), ("delete".into(), "/control/writing/learned".into(), Value::Null));
    assert_eq!(page.status.as_ref().unwrap().learned, recorder::Learned { phrases: 0, names: 0 });
}

#[test]
fn the_page_says_why_writing_help_is_not_running_and_what_is_left_to_set_up() {
    let shown = html(opened(&misa()));
    assert!(shown.contains("Writing help is not running: Writing help is switched off. Accessibility is not allowed for Misa."));
    assert_eq!(
        checklist(&WritingSettings::default(), &serde_json::from_value(status()).unwrap()).iter().map(|step| step.done).collect::<Vec<_>>(),
        [false, true, false, false]
    );
    for words in ["12 phrases and 3 names", "Turn on writing help", "Allow Input Monitoring", "Allow Accessibility", "Choose a suggestion model", "id=\"practice\"", "40 suggestions shown"] {
        assert!(shown.contains(words), "{words}");
    }
    assert!(!shown.contains("Saved") && !shown.contains("Saving"), "with nothing changed nothing is said about saving");

    let mut running: recorder::WritingStatus = serde_json::from_value(status()).unwrap();
    running.running = true;
    running.reason = None;
    running.accessibility = true;
    assert_eq!(status_words(&running, NOW), "Writing help is running.");
    running.paused_until_ms = Some(NOW + 30_000);
    assert_eq!(status_words(&running, NOW), "Writing help is paused for 1 more minute.");
    running.paused_until_ms = Some(NOW - 1);
    assert_eq!(status_words(&running, NOW), "Writing help is running.");
}

#[test]
fn the_set_up_steps_are_shown_only_while_one_is_left_to_do() {
    let mut settings = defaults();
    settings["enabled"] = json!(true);
    settings["suggestions"]["model"] = json!("gemma4:12b");
    let read = |accessibility: bool| {
        let mut status = status();
        status["accessibility"] = json!(accessibility);
        let state = serde_json::from_value(json!({ "settings": settings, "status": status, "key_names": [] })).unwrap();
        Done::Read(0, Ok(Some(Box::new(Read { state, extensions: serde_json::from_str(&add_ons("on")).unwrap(), stats: serde_json::from_str(&stats(1)).unwrap(), models: Vec::new() }))))
    };
    let mut page = Writing::default();
    page.done(read(true));
    assert!(checklist(&page.saved, page.status.as_ref().unwrap()).iter().all(|step| step.done));
    let shown = html(page.clone());
    assert!(!shown.contains("aria-label=\"Set up\"") && !shown.contains("Allow Accessibility"), "the steps show with nothing left to do");

    // A grant taken away later brings the steps back.
    page.done(read(false));
    let shown = html(page);
    assert!(shown.contains("aria-label=\"Set up\"") && shown.contains("Allow Accessibility"));
}

#[test]
fn a_stopped_misa_and_a_failed_read_are_said_in_plain_words() {
    let stopped = FakeMisa::stopped();
    let mut page = Writing::default();
    assert!(html(page.clone()).contains("Reading writing help"));
    let work = page.opened();
    carry_out(&mut page, work, &stopped);
    assert_eq!(page.shown, Shown::NotRunning);
    assert!(html(page.clone()).contains("Misa isn&#39;t running. Open Misa to see and change writing help."));
    assert_eq!(page.act(Act::Flip("/enabled".into())), Vec::new());
    assert_eq!(page.act(Act::Commit), Vec::new());

    let old = FakeMisa::running(Arc::new(|_, _, _| (404, json!({ "error": "No such route." }).to_string())));
    let mut page = Writing::default();
    let work = page.opened();
    carry_out(&mut page, work, &old);
    assert!(matches!(page.shown, Shown::Failed(_)));
    assert!(html(page).contains("role=\"alert\""));
}

#[test]
fn the_writing_pages_are_settings_pages_and_the_old_name_opens_the_first() {
    for page in PAGES {
        assert!(page.is_settings() && page.is_writing(), "{page:?}");
    }
    assert_eq!(Section::settings().filter(|page| page.is_writing()).collect::<Vec<_>>(), PAGES);
    assert_eq!(Section::from_argument("writing"), Some(Section::Writing));
}

#[test]
fn every_setting_is_on_exactly_one_page() {
    let state = opened(&misa());
    let drawn: Vec<String> = PAGES.into_iter().map(|section| html_of(section, state.clone())).collect();
    for path in fields().iter().map(|field| field.path).chain(OWN_CONTROLS) {
        let id = format!("id=\"{path}\"");
        assert_eq!(drawn.iter().filter(|page| page.contains(&id)).count(), 1, "{path}");
    }
}

#[test]
fn a_read_that_began_before_a_save_does_not_undo_it() {
    let misa = misa();
    let mut page = opened(&misa);
    let work = page.opened();
    let [reading] = work.as_slice() else { panic!("{work:?}") };
    let late = run(perform(reading.clone(), &misa.data_dir()));
    press(&mut page, Act::Flip("/enabled".into()), &misa);
    assert!(page.saved.enabled);
    page.act(Act::Ask(Ask::Forget));
    page.done(late);
    assert!(page.saved.enabled && page.edited.enabled, "the older answer replaced the saved change");
    assert_eq!(page.asking, Some(Ask::Forget), "a question asked since stays open");
}

#[test]
fn every_row_the_search_names_is_on_its_page() {
    let state = opened(&misa());
    for (section, label) in search_words() {
        if ["Suggestion opacity", "Suggestion font size", "Models on this Mac"].contains(&label.as_str()) {
            continue;
        }
        let label = label.trim_start_matches("Advanced: ").to_string();
        assert!(html_of(section, state.clone()).contains(&label), "{label} is not on {section:?}");
    }
}

#[test]
fn advanced_settings_are_closed_until_one_is_wrong() {
    let mut state = opened(&misa());
    let shown = html_of(Section::Writing, state.clone());
    assert!(shown.contains("aria-expanded=\"false\""));
    let (before, inside) = shown.split_once("aria-expanded").unwrap();
    for path in ["/suggestions/delay_ms", "/suggestions/min_chars", "/suggestions/timeout_ms"] {
        assert!(!before.contains(&format!("id=\"{path}\"")) && inside.contains(&format!("id=\"{path}\"")), "{path}");
    }
    state.act(typed("/suggestions/delay_ms", "5"));
    assert!(html_of(Section::Writing, state).contains("aria-expanded=\"true\""));
}

#[test]
fn the_practice_field_comes_right_after_the_main_switch() {
    let shown = html_of(Section::Writing, opened(&misa()));
    let at = |title: &str| shown.find(&format!("aria-label=\"{title}\"")).unwrap_or_else(|| panic!("{title}"));
    let order = ["Set up", "Writing help", "Try it", "Suggestions", "Look", "Battery", "Pause"].map(at);
    assert!(order[..3].is_sorted() && order[4..].is_sorted(), "{order:?}");
}

#[test]
fn the_status_line_carries_the_helper_reason_and_the_cloud_notice() {
    let mut value = status();
    value["running"] = json!(true);
    value["accessibility"] = json!(true);
    value["reason"] = json!("Choose a suggestion model in Settings, Suggestions");
    value["cloud_notice"] = json!("AI actions send the selected text to a cloud model.");
    let mut status: WritingStatus = serde_json::from_value(value).unwrap();
    assert_eq!(
        status_words(&status, NOW),
        "Writing help is running. Choose a suggestion model in Settings, Suggestions. AI actions send the selected text to a cloud model."
    );
    status.running = false;
    status.reason = Some(String::new());
    status.cloud_notice = None;
    assert_eq!(status_words(&status, NOW), "Writing help is not running.");
}

#[test]
fn the_look_group_offers_only_values_misa_takes_and_each_row_has_an_icon() {
    let look = PARTS.iter().find(|part| part.name == "appearance").expect("a Look group");
    assert_eq!(look.title, "Look");
    let misa = misa();
    for field in look.fields {
        assert!(field.icon.is_some(), "{} has no icon", field.path);
        let options: Vec<String> = match field.kind {
            Kind::Choice(choices) => choices.iter().map(|(value, _)| value.to_string()).collect(),
            Kind::Number { min, max, .. } => vec![min.to_string(), max.to_string()],
            _ => continue,
        };
        for option in options {
            let mut page = opened(&misa);
            let act = match field.kind {
                Kind::Choice(_) => Act::Pick { path: field.path.into(), value: option.clone() },
                _ => typed(field.path, &option),
            };
            press(&mut page, act, &misa);
            let settings: WritingSettings = serde_json::from_value(serde_json::to_value(&page.edited).unwrap()).unwrap();
            assert!(settings.validate().is_ok(), "{} = {option} is refused: {:?}", field.path, settings.validate());
            assert_eq!(page.text(field.path), option, "{}", field.path);
        }
    }
    let page = html(opened(&misa));
    assert!(page.contains("aria-label=\"Look\"") && page.contains("id=\"/appearance/opacity:0.45\""), "the Look group is not drawn");
}


#[test]
fn writing_reviews_bind_identity_and_revision_before_one_save() {
    let mut base = Writing { shown: Shown::Live, ..Writing::default() };
    base.edited.typos.ignore_words = vec!["First".into(), "Second".into()];
    for id in ["first", "second"] {
        base.edited.actions.custom.push(CustomAction {
            id: id.into(), title: id.into(), instruction: "Rewrite this".into(), enabled: true,
        });
        base.edited.apps.rules.insert(format!("com.example.{id}"), AppRule::default());
    }
    base.saved = base.edited.clone();
    base.typed.insert("/actions/custom/1/title".into(), "Unsent".into());
    for action in [
        Act::Remove { path: "/typos/ignore_words".into(), entry: "First".into() },
        Act::RemoveAction("first".into()),
        Act::RemoveApp("com.example.first".into()),
    ] {
        let mut state = base.clone();
        assert!(state.act(action.clone()).is_empty());
        assert!(state.removal.is_some());
        assert_eq!(state.edited, base.edited);
        let id = state.review_id;
        for invalidate in 0..7 {
            let mut stale = state.clone();
            match invalidate {
                0 => assert!(stale.act(Act::CancelRemoval(id)).is_empty()),
                1 => stale.edited.actions.custom.reverse(),
                2 => stale.edited.typos.ignore_words.reverse(),
                3 => stale.shown = Shown::NotRunning,
                4 => stale.saving = true,
                5 => assert!(stale.act(Act::RemoveAction("second".into())).is_empty()),
                _ => assert!(stale.act(draft("app", "example")).is_empty()),
            }
            let before = stale.edited.clone();
            assert!(stale.act(Act::ConfirmRemoval(id)).is_empty());
            assert_eq!(stale.edited, before);
        }
        let mut expected = state.edited.clone();
        match action {
            Act::Remove { .. } => { expected.typos.ignore_words.remove(0); }
            Act::RemoveAction(_) => { expected.actions.custom.remove(0); }
            Act::RemoveApp(app) => { expected.apps.rules.remove(&app); }
            _ => unreachable!(),
        }
        let work = state.act(Act::ConfirmRemoval(id));
        assert!(matches!(work.as_slice(), [Do::Save(value)] if value == &expected));
        assert!(state.act(Act::ConfirmRemoval(id)).is_empty());
        assert_eq!(state.edited, expected);
        let index = expected.actions.custom.len() - 1;
        assert_eq!(state.typed[&format!("/actions/custom/{index}/title")], "Unsent");
    }
    base.edited.typos.ignore_words.push("First".into());
    base.edited.actions.custom.push(base.edited.actions.custom[0].clone());
    for action in [
        Act::Remove { path: "/typos/ignore_words".into(), entry: "First".into() },
        Act::RemoveAction("first".into()),
        Act::RemoveApp("missing".into()),
    ] {
        assert!(base.act(action).is_empty());
        assert!(base.removal.is_none());
    }
}

#[test]
fn writing_view_shows_cancel_before_autosave() {
    let mut state = Writing { shown: Shown::Live, ..Writing::default() };
    state.edited.typos.ignore_words = vec!["First".into(), "Second".into()];
    state.saved = state.edited.clone();
    assert!(state.act(Act::Remove { path: "/typos/ignore_words".into(), entry: "First".into() }).is_empty());
    let body = html(state.clone());
    assert!(body.contains("Remove First?") && body.contains("Cancel"));
    crate::pages::settings::tests::sample("writing-remove", &body);
    let previous = state.review_id;
    assert!(state.act(Act::Remove { path: "/typos/ignore_words".into(), entry: "Second".into() }).is_empty());
    assert!(state.act(Act::ConfirmRemoval(previous)).is_empty());
    let replaced = html(state.clone());
    assert!(replaced.contains("Remove Second?") && !replaced.contains("Remove First?"));
    crate::pages::settings::tests::sample("writing-second", &replaced);
    state.act(Act::CancelRemoval(state.review_id));
    let body = html(state);
    assert!(!body.contains("Remove First?") && !body.contains("Remove Second?"));
    crate::pages::settings::tests::sample("writing-cancelled", &body);
}

#[test]
fn forget_cannot_approve_a_later_clear_request() {
    let mut state = Writing { shown: Shown::Live, ..Writing::default() };
    state.status = Some(serde_json::from_value(status()).unwrap());
    state.stats = Some(serde_json::from_str(&stats(4)).unwrap());
    state.act(Act::Ask(Ask::Forget));
    let stale = Act::Confirm(Ask::Forget, state.review_id);
    state.act(Act::Ask(Ask::ClearStats));
    assert!(state.act(stale.clone()).is_empty(), "old approval cleared statistics");
    let clear = Act::Confirm(Ask::ClearStats, state.review_id);
    assert!(matches!(state.act(clear.clone()).as_slice(), [Do::ClearStats]));
    assert!(state.act(clear).is_empty());
    state.act(Act::Ask(Ask::Forget));
    assert!(state.act(stale).is_empty());
    let forget = Act::Confirm(Ask::Forget, state.review_id);
    assert!(matches!(state.act(forget.clone()).as_slice(), [Do::Forget]));
    assert!(state.act(forget).is_empty());
}

#[test]
fn writing_inputs_have_visible_names() {
    let body = html(Writing { shown: Shown::Live, ..Writing::default() });
    for id in ["/suggestions/model", "action-title", "writing-app"] {
        assert!(body.contains(&format!("for=\"{id}\"")), "missing label {id}");
    }
}

#[test]
fn writing_shows_the_current_read_state() {
    for (name, shown, message) in [
        ("writing-reading", Shown::Reading, "Reading writing help"),
        ("writing-failed", Shown::Failed("Cannot read writing help".into()), "Cannot read writing help"),
        ("writing-offline", Shown::NotRunning, "Open Misa to see and change writing help"),
    ] {
        let body = html(Writing { shown, ..Writing::default() });
        assert!(body.contains(message), "{name}");
        crate::pages::settings::tests::sample(name, &body);
    }
}

#[test]
fn writing_reports_pending_refused_and_saved_edits() {
    let mut page = Writing { shown: Shown::Live, ..Writing::default() };
    assert_eq!(page.act(Act::Flip("/enabled".into())).len(), 1);
    let sent = page.edited.clone();
    assert_eq!(page.save_state(), SaveState::Saving);
    crate::pages::settings::tests::sample("writing-saving", &html(page.clone()));
    let mut refused = page.clone();
    assert!(refused.done(Done::Saved(sent.clone(), Err("Cannot save writing help".into()))).is_empty());
    assert_eq!(refused.edited, sent);
    let body = html(refused);
    assert!(body.contains("Cannot save writing help"));
    crate::pages::settings::tests::sample("writing-refused", &body);
    let reply = serde_json::from_str(&state(&serde_json::to_value(&sent).unwrap())).unwrap();
    assert!(page.done(Done::Saved(sent.clone(), Ok(reply))).is_empty());
    assert_eq!(page.saved, sent);
    let body = html(page);
    assert!(body.contains("Saved</span>"));
    crate::pages::settings::tests::sample("writing-saved", &body);
}
