use super::*;
use crate::fake_misa::FakeMisa;
use std::sync::Arc;

/// A running Misa's settings, as `/control/state` gives them. Other pages' tests use it too.
pub(crate) fn settings_json(port: u16) -> Value {
    json!({
        "capture_mode": "changes",
        "keep_media_days": 14,
        "keep_text_days": 90,
        "transcript_language": "english",
        "menu_bar_icon_active": "misa",
        "menu_bar_icon_inactive": "misa-dimmed",
        "start_at_login": true,
        "notes_runner": "ollama",
        "spoken_languages": ["english", "hindi"],
        "excluded_apps": ["1Password", "Notes App"],
        "built_in_excluded_apps": ["1Password"],
        "continuous_interval_seconds": 5,
        "search_by_meaning": true,
        "api_port": port,
        "apps": {"Slack": {"record": true, "pictures": true, "call_audio": true, "instructions": "Work chat"}},
        "call_summary": true,
        "memory_notes": true,
        "notifications": {"enabled": true, "quiet_start": "22:00", "quiet_end": "08:00"},
        "voice": {"shortcut": "ctrl+option+space", "spoken_replies": false},
        "shortcuts": {"selection_popup": true, "snippet_picker": true},
        "shortcut_status": {
            "dictation": {"key": "Control+Option+Space", "state": "ok", "message": ""},
            "selection_popup": {"key": "Control+Option+S", "state": "taken", "message": "Another app already uses this key."},
            "snippet_picker": {"key": "Control+Option+V", "state": "owned_by_macos", "message": "macOS already uses this key (Finder search window)"},
            "palette": {"key": "Option+Command+C", "state": "ok", "message": ""},
        },
    })
}

fn values() -> SettingsState {
    serde_json::from_value(settings_json(3131)).unwrap()
}

/// The pages as they are with Misa running, snippets and goals read.
fn live() -> Settings {
    let mut settings = Settings::default();
    assert!(settings.read(Ok(Some(values())), Path::new("/nowhere")));
    settings.heard_snippets(Ok(Some(vec![
        Snippet { name: "Address".into(), text: "1 Main St".into(), trigger: None },
        Snippet { name: "Sign-off".into(), text: "Thanks".into(), trigger: None },
    ])));
    settings.heard_goals(Ok(Some("Ship the billing page".into())));
    settings.heard_daily_note(Ok(Some(daily(true, "18:00", "Write what I did today."))));
    settings
}

fn daily(enabled: bool, time: &str, instructions: &str) -> DailyNote {
    DailyNote { enabled, time: time.into(), instructions: instructions.into(), problem: None }
}

fn setting(sent: Option<Send>) -> Value {
    match sent {
        Some(Send::Setting { kind, value, .. }) => json!({"kind": kind, "value": value}),
        other => panic!("expected a setting change, got {other:?}"),
    }
}

fn html(page: SettingsPage, settings: Settings) -> String {
    #[component]
    fn Shown(page: SettingsPage, settings: Settings) -> Element {
        rsx! { SettingsView { page, settings, appearance: rsx! { p { id: "appearance-stand-in" } }, on: |_| {} } }
    }
    let mut dom = VirtualDom::new_with_props(Shown, ShownProps { page, settings });
    dom.rebuild_in_place();
    crate::page::keep_sample(dioxus_ssr::render(&dom))
}

#[test]
fn beat_icons_keep_their_tooltips_at_the_lower_limit() {
    let mut config = settings_json(3131);
    config["continuous_interval_seconds"] = json!(1);
    let settings = Settings { shown: Shown::Live(serde_json::from_value(config).unwrap()), ..Settings::default() };
    let page = html(SettingsPage::Recording, settings);
    for (id, hint, off) in [("less", "One second less", true), ("more", "One second more", false)] {
        let button = page.split_once(&format!("id=\"continuous_interval_seconds:{id}\"")).unwrap().1.split('>').next().unwrap();
        assert!(button.contains(&format!("title=\"{hint}\"")));
        assert_eq!(disabled(button), off);
    }
}

#[test]
fn the_app_page_alone_shows_the_windows_appearance_whatever_misa_says() {
    let states = [Shown::Reading, Shown::Failed("no answer".into()), Shown::Live(values()), Shown::FromFile(values())];
    for shown in states {
        let settings = Settings { shown, ..Settings::default() };
        assert!(html(SettingsPage::App, settings.clone()).contains("appearance-stand-in"), "{:?}", settings.shown);
        assert!(!html(SettingsPage::Recording, settings).contains("appearance-stand-in"));
    }
}

/// Whether the element whose text starts `tag` cannot be pressed.
fn disabled(tag: &str) -> bool {
    tag.split('>').next().unwrap().contains(" disabled=true")
}

fn run<T>(work: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(work)
}

/// A Misa that accepts everything except a body that contains `refuse`.
fn misa(refuse: Option<&'static str>) -> FakeMisa {
    FakeMisa::running(Arc::new(move |_, _, body| {
        if refuse.is_some_and(|word| body.to_string().contains(word)) {
            (400, r#"{"error":"keep_text_days must cover keep_media_days"}"#.to_string())
        } else {
            (200, r#"{"ok":true}"#.to_string())
        }
    }))
}

/// The whole shortcuts table as the fixture's Misa has it, with `changed` laid over it.
fn shortcuts(changed: Value) -> Value {
    let mut all = json!({
        "selection_popup": true,
        "snippet_picker": true,
        "palette": true,
        "selection_popup_key": "Control+Option+S",
        "snippet_picker_key": "Control+Option+V",
        "palette_key": "Option+Command+C",
    });
    for (name, value) in changed.as_object().unwrap() {
        all[name] = value.clone();
    }
    all
}

fn reviewed(settings: &mut Settings, act: Act) -> Option<Send> {
    assert_eq!(settings.act(act), None);
    let id = settings.review_id;
    let result = settings.act(Act::Confirm(id));
    assert_eq!(settings.act(Act::Confirm(id)), None);
    result
}

#[test]
fn each_control_sends_its_kind_and_value() {
    let mut settings = live();
    for (id, sent) in [
        ("capture_mode:continuous", json!({"kind":"capture_mode","value":"continuous"})),
        ("continuous_interval_seconds:more", json!({"kind":"continuous_interval_seconds","value":6})),
        ("continuous_interval_seconds:less", json!({"kind":"continuous_interval_seconds","value":4})),
        ("keep_media_days:30 days", json!({"kind":"keep_media_days","value":30})),
        ("keep_text_days:Forever", json!({"kind":"keep_text_days","value":"forever"})),
        ("transcript_language:spoken", json!({"kind":"transcript_language","value":"spoken"})),
        ("spoken_languages:remove:hindi", json!({"kind":"spoken_languages","value":["english"]})),
        ("menu_bar_icon_active:eye", json!({"kind":"menu_bar_icon_active","value":"eye"})),
        ("menu_bar_icon_inactive:circle-empty", json!({"kind":"menu_bar_icon_inactive","value":"circle-empty"})),
        ("start_at_login", json!({"kind":"start_at_login","value":false})),
        ("notes_runner:claude", json!({"kind":"notes_runner","value":"claude"})),
        ("search_by_meaning", json!({"kind":"search_by_meaning","value":false})),
        ("excluded_apps_removed:Notes App", json!({"kind":"excluded_apps_removed","value":"Notes App"})),
        ("call_summary", json!({"kind":"call_summary","value":false})),
        ("memory_notes", json!({"kind":"memory_notes","value":false})),
        ("notifications", json!({"kind":"notifications","value":{"enabled":false,"quiet_end":"08:00","quiet_start":"22:00"}})),
        ("notifications:quiet_start:21:00", json!({"kind":"notifications","value":{"enabled":true,"quiet_end":"08:00","quiet_start":"21:00"}})),
        ("notifications:quiet_start:off", json!({"kind":"notifications","value":{"enabled":true,"quiet_end":"08:00","quiet_start":"08:00"}})),
        ("notifications:quiet_end:07:00", json!({"kind":"notifications","value":{"enabled":true,"quiet_end":"07:00","quiet_start":"22:00"}})),
        ("voice:Auto", json!({"kind":"voice","value":{"mode":"auto","shortcut":"ctrl+option+space","spoken_replies":false}})),
        ("voice:spoken_replies", json!({"kind":"voice","value":{"mode":"hold","shortcut":"ctrl+option+space","spoken_replies":true}})),
        ("shortcuts:selection_popup", json!({"kind":"shortcuts","value":shortcuts(json!({"selection_popup":false}))})),
        ("shortcuts:snippet_picker", json!({"kind":"shortcuts","value":shortcuts(json!({"snippet_picker":false}))})),
        ("shortcuts:palette", json!({"kind":"shortcuts","value":shortcuts(json!({"palette":false}))})),
    ] {
        let act = Act::Press(id.to_string());
        let change = if id.starts_with("spoken_languages:remove:") || id.starts_with("excluded_apps_removed:") {
            reviewed(&mut settings, act)
        } else {
            settings.act(act)
        };
        assert_eq!(setting(change), sent, "pressing {id}");
    }
    assert_eq!(settings.act(Act::Press("no_such_control".into())), None);
}

#[test]
fn every_pick_the_pages_draw_can_be_pressed_by_its_id() {
    let settings = live();
    let drawn: String = SettingsPage::ALL.iter().map(|page| html(*page, settings.clone())).collect();
    let all: Vec<Pick> = layout(&values()).into_iter().flat_map(|(_, rows)| rows).flat_map(|row| picks(row.control)).collect();
    assert!(all.len() > 40, "only {} picks", all.len());
    for pick in all {
        let id = pick.id.replace('&', "&amp;").replace('"', "&quot;");
        let found = [format!("data-pick=\"{id}\""), format!("id=\"{id}\"")].iter().any(|mark| drawn.contains(mark));
        assert!(found, "{} is not drawn", pick.id);
    }
}

#[test]
fn typed_entries_are_added_through_misa() {
    let mut settings = live();
    for (field, adds, typed, sent) in [
        (Field::Language, Adds::Language, " Tamil ", json!({"kind":"spoken_languages","value":["english","hindi","Tamil"]})),
        (Field::App, Adds::App, "Signal", json!({"kind":"excluded_apps_added","value":"Signal"})),
    ] {
        assert_eq!(settings.act(Act::Add(adds)), None, "an empty field sent something");
        assert_eq!(settings.act(Act::Type(field, typed.to_string())), None);
        assert_eq!(setting(settings.act(Act::Add(adds))), sent);
    }
    // The fields empty once their text is sent.
    assert_eq!((settings.typed.language.as_str(), settings.typed.app.as_str()), ("", ""));
}

#[test]
fn replacing_a_saved_snippet_keeps_the_draft_until_review() {
    let mut settings = live();
    settings.act(Act::EditSnippet("Address".into()));
    settings.act(Act::Type(Field::SnippetText, "2 Side St".into()));
    assert_eq!(settings.act(Act::SaveSnippet), None, "replacement sent before review");
    assert_eq!(settings.typed.snippet_name, "Address");
    assert_eq!(settings.typed.snippet_text, "2 Side St");
}

#[test]
fn snippets_are_saved_by_name_and_removed_as_a_whole_list() {
    let mut settings = live();
    let list = |sent: Option<Send>| match sent {
        Some(Send::Snippets(list, _)) => list.into_iter().map(|snippet| (snippet.name, snippet.text)).collect::<Vec<_>>(),
        other => panic!("expected the snippet list, got {other:?}"),
    };
    let pair = |name: &str, text: &str| (name.to_string(), text.to_string());
    // A new name is added at the end.
    settings.act(Act::Type(Field::SnippetName, "Zoom".into()));
    settings.act(Act::Type(Field::SnippetText, "link".into()));
    assert_eq!(list(settings.act(Act::SaveSnippet)), [pair("Address", "1 Main St"), pair("Sign-off", "Thanks"), pair("Zoom", "link")]);
    // A saved name is replaced in place, not added twice.
    assert_eq!(settings.act(Act::EditSnippet("Address".into())), None);
    assert_eq!((settings.typed.snippet_name.as_str(), settings.typed.snippet_text.as_str()), ("Address", "1 Main St"));
    settings.act(Act::Type(Field::SnippetText, "2 Side St".into()));
    assert_eq!(list(reviewed(&mut settings, Act::SaveSnippet)), [pair("Address", "2 Side St"), pair("Sign-off", "Thanks")]);
    settings.act(Act::Type(Field::SnippetName, String::new()));
    // An empty name or text sends nothing.
    settings.act(Act::Type(Field::SnippetText, "text".into()));
    assert_eq!(settings.act(Act::SaveSnippet), None);
    settings.act(Act::Type(Field::SnippetName, "Name".into()));
    settings.act(Act::Type(Field::SnippetText, "  ".into()));
    assert_eq!(settings.act(Act::SaveSnippet), None);
    assert_eq!(list(reviewed(&mut settings, Act::RemoveSnippet("Sign-off".into()))), [pair("Address", "1 Main St")]);
}

#[test]
fn a_snippet_s_trigger_is_optional_and_checked_before_it_is_sent() {
    let triggers = |sent: Option<Send>| match sent {
        Some(Send::Snippets(list, _)) => list.into_iter().map(|snippet| (snippet.name, snippet.trigger)).collect::<Vec<_>>(),
        other => panic!("expected the snippet list, got {other:?}"),
    };
    let mut settings = live();
    settings.act(Act::Type(Field::SnippetName, "Zoom".into()));
    settings.act(Act::Type(Field::SnippetText, "link".into()));
    for (typed, problem) in [("a b", "A trigger cannot contain spaces"), (";", "A trigger needs 2 to 32 characters")] {
        settings.act(Act::Type(Field::SnippetTrigger, typed.into()));
        assert_eq!(settings.act(Act::SaveSnippet), None, "{typed:?}");
        assert_eq!(settings.refused.get("snippets").map(String::as_str), Some(problem));
        // The typed snippet stays so it can be corrected.
        assert_eq!((settings.typed.snippet_name.as_str(), settings.typed.snippet_trigger.as_str()), ("Zoom", typed));
        assert!(html(SettingsPage::NotesMemory, settings.clone()).contains(problem));
    }
    settings.act(Act::Type(Field::SnippetTrigger, " ;zoom ".into()));
    let saved = settings.act(Act::SaveSnippet).unwrap();
    assert_eq!(triggers(Some(saved.clone())).last(), Some(&("Zoom".to_string(), Some(";zoom".to_string()))));
    assert_eq!(settings.refused.get("snippets"), None);
    assert!(settings.finish_change(saved, Ok(())));
    assert_eq!(settings.typed.snippet_trigger, "");
    // A snippet saved without a trigger has none, and picking a saved one shows its trigger.
    settings.heard_snippets(Ok(Some(vec![Snippet { name: "Address".into(), text: "1 Main St".into(), trigger: Some(";addr".into()) }])));
    assert!(html(SettingsPage::NotesMemory, settings.clone()).contains(";addr"));
    settings.act(Act::EditSnippet("Address".into()));
    assert_eq!(settings.typed.snippet_trigger, ";addr");
    settings.act(Act::Type(Field::SnippetTrigger, "".into()));
    assert_eq!(triggers(reviewed(&mut settings, Act::SaveSnippet)), [("Address".to_string(), None)]);
}

#[test]
fn a_recorded_popup_key_is_checked_then_sent_with_the_whole_shortcuts_table() {
    let misa = misa(Some("Command+K"));
    let mut settings = live();
    let drawn = html(SettingsPage::App, settings.clone());
    for kind in ["voice", "selection_popup_key", "snippet_picker_key", "palette_key"] {
        assert!(drawn.contains(&format!("id=\"key:{kind}\"")), "{kind} has no recorder");
    }
    assert!(drawn.contains("Action list: Option+Command+C. Press to record another key."));
    // The key already saved sends nothing, in any spelling.
    assert_eq!(settings.act(Act::RecordKey("palette_key", "cmd+option+c".into())), None);
    assert_eq!(settings.act(Act::RecordKey("palette_key", "Option+Banana".into())), None);
    let problem = settings.refused.get("palette_key").cloned().unwrap();
    assert!(problem.contains("\"Banana\" is not a key name"), "{problem}");
    assert!(html(SettingsPage::App, settings.clone()).contains("is not a key name"), "the problem shows under the row");
    // A bare key would fire while typing, so a global shortcut needs a modifier; so does switching a popup's key off.
    for bare in ["K", "Shift+K", "off"] {
        assert_eq!(settings.act(Act::RecordKey("palette_key", bare.into())), None);
        assert!(settings.refused.contains_key("palette_key"), "{bare}");
    }
    assert_eq!(settings.act(Act::RecordKey("palette_key", "K".into())), None);
    assert_eq!(settings.refused.get("palette_key").map(String::as_str), Some(crate::key_recorder::NEEDS_MODIFIER));
    // A good key is sent in its plain spelling with the rest of the table.
    let change = settings.act(Act::RecordKey("palette_key", "Command+K".into())).unwrap();
    assert_eq!(settings.refused.get("palette_key"), None);
    assert_eq!(change, Send::ShortcutKey { name: "palette_key", value: shortcuts(json!({"palette_key": "Command+K"})) });
    let ended = run(send(&misa.data_dir(), change.clone()));
    assert_eq!(misa.sent(), ("post".into(), "/control/settings".into(), json!({"kind": "shortcuts", "value": shortcuts(json!({"palette_key": "Command+K"}))})));
    assert!(!settings.sent(change.kind(), ended));
    assert!(settings.refused.contains_key("palette_key"));
}

#[test]
fn the_dictation_key_is_recorded_or_switched_off_and_keeps_the_spoken_replies_switch() {
    let mut settings = live();
    assert_eq!(settings.act(Act::RecordKey("voice", "Control+Option+Space".into())), None, "the saved key in another spelling");
    assert_eq!(settings.act(Act::RecordKey("voice", "Space".into())), None);
    assert_eq!(settings.refused.get("voice").map(String::as_str), Some(crate::key_recorder::NEEDS_MODIFIER));
    let voice = |shortcut: &str| Send::Setting { kind: "voice", under: "voice", value: json!({"mode":"hold","shortcut": shortcut, "spoken_replies": false}) };
    assert_eq!(settings.act(Act::RecordKey("voice", "Control+Option+D".into())), Some(voice("Control+Option+D")));
    assert_eq!(settings.refused.get("voice"), None);
    assert_eq!(settings.act(Act::RecordKey("voice", "off".into())), Some(voice("off")));
    let drawn = html(SettingsPage::App, settings);
    assert!(drawn.contains("aria-label=\"Try dictation\""));
    assert!(drawn.contains("id=\"key:voice:off\""), "dictation can be switched off");
    assert!(!drawn.contains("id=\"key:palette_key:off\""), "a popup is switched off by its switch");
}

#[test]
fn each_shortcut_says_whether_it_works_in_words() {
    use crate::recorder::ShortcutStatusState;
    let status = |key: &str, state: &str, message: &str| ShortcutStatusState { key: key.into(), state: state.into(), message: message.into() };
    let key = "Control+Option+S";
    assert_eq!(shortcut_check(key, true, &status("ctrl+option+s", "ok", "")), ShortcutCheck::Works);
    assert_eq!(shortcut_check(key, true, &status(key, "taken", "Another app already uses this key.")), ShortcutCheck::Broken("Another app already uses this key.".into()));
    assert_eq!(shortcut_check(key, true, &status(key, "failed", "")), ShortcutCheck::Broken("This shortcut is not working.".into()));
    // Misa checks a new key a few seconds after it is saved; until then its answer is about the old one.
    assert_eq!(shortcut_check(key, true, &status("Control+Option+X", "ok", "")), ShortcutCheck::Checking);
    assert_eq!(shortcut_check(key, true, &status(key, "off", "")), ShortcutCheck::Checking);
    assert_eq!(shortcut_check(key, false, &status(key, "taken", "x")), ShortcutCheck::Quiet);
    assert_eq!(shortcut_check("off", true, &status("off", "off", "")), ShortcutCheck::Quiet);
    assert_eq!(shortcut_check(key, true, &ShortcutStatusState::default()), ShortcutCheck::Quiet, "a Misa that sends no status");

    let drawn = html(SettingsPage::App, live());
    let line = |kind: &str| {
        let from = drawn.find(&format!("id=\"status:{kind}\"")).unwrap_or_else(|| panic!("{kind} has no status line"));
        drawn[from..from + drawn[from..].find("</p>").unwrap()].to_string()
    };
    assert!(line("voice").contains("data-name=\"Check\"") && line("voice").contains("This shortcut works."));
    assert!(line("selection_popup_key").contains("data-name=\"TriangleAlert\"") && line("selection_popup_key").contains("Another app already uses this key."));
    assert!(line("snippet_picker_key").contains("macOS already uses this key (Finder search window)"));
    for icon in ["Mic", "TextSelect", "ClipboardList", "Command"] {
        assert!(drawn.contains(&format!("data-name=\"{icon}\"")), "no {icon} icon on a shortcut row");
    }
    // Each row has its switch beside the recorder; dictation has none.
    for switch in ["shortcuts:selection_popup", "shortcuts:snippet_picker", "shortcuts:palette"] {
        assert!(drawn.contains(&format!("id=\"{switch}\"")), "{switch}");
    }
    // Read from config.toml, nothing is checked and nothing can be recorded.
    let mut from_file = live();
    from_file.shown = Shown::FromFile(values());
    if let Shown::FromFile(values) = &mut from_file.shown {
        values.shortcut_status = Default::default();
    }
    let drawn = html(SettingsPage::App, from_file);
    assert!(!drawn.contains("id=\"status:") && !drawn.contains("key:voice:off"));
}

#[test]
fn goals_are_shown_as_saved_and_sent_whole_only_when_changed() {
    let mut settings = live();
    assert_eq!(settings.typed.goals, "Ship the billing page");
    assert!(html(SettingsPage::NotesMemory, settings.clone()).contains("Ship the billing page"));
    // Unchanged goals send nothing.
    assert!(!settings.goals_changed());
    assert_eq!(settings.act(Act::SaveGoals), None);
    settings.act(Act::Type(Field::Goals, "Ship billing\nHire a designer".into()));
    assert!(settings.goals_changed());
    assert_eq!(settings.act(Act::SaveGoals), Some(Send::Goals("Ship billing\nHire a designer".into())));
    // A later read never wipes goals being typed.
    settings.heard_goals(Ok(Some("Ship the billing page".into())));
    assert_eq!(settings.typed.goals, "Ship billing\nHire a designer");
}

#[test]
fn app_rules_send_the_whole_rule_with_one_switch_turned() {
    let mut settings = live();
    let slack = |record: bool, pictures: bool, call_audio: bool, instructions: &str| {
        json!({"kind": "app_rule", "value": {"app": "Slack", "record": record, "pictures": pictures, "call_audio": call_audio, "instructions": instructions}})
    };
    let mut press = |id: &str| setting(settings.act(Act::Press(id.to_string())));
    assert_eq!(press("app_rule:Slack:record"), slack(false, true, true, "Work chat"));
    assert_eq!(press("app_rule:Slack:pictures"), slack(true, false, true, "Work chat"));
    assert_eq!(press("app_rule:Slack:call_audio"), slack(true, true, false, "Work chat"));
    assert_eq!(setting(reviewed(&mut settings, Act::Press("app_rule_removed:Slack".into()))), json!({"kind": "app_rule_removed", "value": "Slack"}));
    // A switch sends the instructions on screen, so it cannot undo an edit that was saved a moment before it.
    settings.act(Act::Type(Field::Instructions("Slack".into()), "Team chat".into()));
    assert_eq!(setting(settings.act(Act::Press("app_rule:Slack:record".into()))), slack(false, true, true, "Team chat"));
}

#[test]
fn an_app_added_to_the_rules_starts_with_everything_on_and_instructions_are_saved() {
    let mut settings = live();
    settings.act(Act::Type(Field::RuleApp, "Zoom".into()));
    assert_eq!(
        setting(settings.act(Act::Add(Adds::RuleApp))),
        json!({"kind": "app_rule", "value": {"app": "Zoom", "record": true, "pictures": true, "call_audio": true, "instructions": ""}})
    );
    assert!(html(SettingsPage::Recording, settings.clone()).contains("Work chat"));
    // Leaving a field that still holds the saved instructions sends nothing.
    assert_eq!(settings.act(Act::SaveInstructions("Slack".into())), None);
    settings.act(Act::Type(Field::Instructions("Slack".into()), "Coworkers only".into()));
    assert_eq!(
        setting(settings.act(Act::SaveInstructions("Slack".into()))),
        json!({"kind": "app_rule", "value": {"app": "Slack", "record": true, "pictures": true, "call_audio": true, "instructions": "Coworkers only"}})
    );
    assert_eq!(settings.act(Act::SaveInstructions("No such app".into())), None);
}

#[test]
fn a_refused_change_shows_misas_words_until_the_next_read() {
    let misa = misa(Some("keep_text_days"));
    let mut settings = live();
    let change = settings.act(Act::Press("keep_text_days:Forever".into())).unwrap();
    let kind = change.kind();
    let ended = run(send(&misa.data_dir(), change));
    assert!(!settings.sent(kind, ended));
    assert_eq!(settings.refused.get("keep_text_days").map(String::as_str), Some("keep_text_days must cover keep_media_days"));
    assert!(html(SettingsPage::Recording, settings.clone()).contains("keep_text_days must cover keep_media_days"));
    // An accepted change asks for a new read, and that read drops the words.
    let other = settings.act(Act::Press("start_at_login".into())).unwrap();
    let ended = run(send(&misa.data_dir(), other));
    assert!(settings.sent("start_at_login", ended));
    assert!(!settings.refused.is_empty());
    settings.read(Ok(Some(values())), &misa.data_dir());
    assert!(settings.refused.is_empty());
    assert!(!html(SettingsPage::Recording, settings).contains("must cover"));
}

#[test]
fn keep_choices_that_would_keep_text_shorter_than_media_cannot_be_pressed() {
    let mut settings = live();
    let allowed = |kind: &str| -> Vec<String> {
        layout(&values())
            .into_iter()
            .flat_map(|(_, rows)| rows)
            .flat_map(|row| picks(row.control))
            .filter(|pick| pick.kind == kind && pick.allowed)
            .map(|pick| pick.label)
            .collect()
    };
    // Text is kept 90 days, media 14.
    assert_eq!(allowed("keep_media_days"), ["7 days", "14 days", "30 days", "90 days"]);
    assert_eq!(allowed("keep_text_days"), ["14 days", "30 days", "90 days", "365 days", "Forever"]);
    assert_eq!(settings.act(Act::Press("keep_media_days:365 days".into())), None, "a disallowed pair was sent");
    // The choice is drawn, and cannot be pressed.
    let drawn = html(SettingsPage::Recording, settings);
    let button = drawn.split("<button").find(|button| button.contains("data-pick=\"keep_media_days:365 days\"")).unwrap();
    assert!(disabled(button), "{button}");
    let button = drawn.split("<button").find(|button| button.contains("data-pick=\"keep_media_days:30 days\"")).unwrap();
    assert!(!disabled(button), "{button}");
}

#[test]
fn the_choice_in_force_is_pressed_in() {
    let drawn = html(SettingsPage::Recording, live());
    let state = |id: &str| {
        let button = drawn.split("<button").find(|button| button.contains(&format!("data-pick=\"{id}\""))).unwrap();
        button.contains("aria-pressed=\"true\"")
    };
    assert!(state("capture_mode:changes"));
    assert!(!state("capture_mode:continuous"));
    assert!(state("keep_media_days:14 days"));
}

/// Every kind Settings can send.
fn settings_kinds() -> Vec<&'static str> {
    layout(&values()).into_iter().flat_map(|(_, rows)| rows).flat_map(|row| picks(row.control)).map(|pick| pick.kind).collect()
}

#[test]
fn the_api_port_is_shown_but_cannot_be_changed() {
    let row = layout(&values()).into_iter().flat_map(|(_, rows)| rows).find(|row| row.label == "Local API port").unwrap();
    assert_eq!(row.control, Control::Port(3131));
    assert!(picks(row.control).is_empty());
    assert!(!settings_kinds().contains(&"api_port"));
    assert!(html(SettingsPage::App, live()).contains("3131"));
}

#[test]
fn every_setting_kind_misa_takes_can_be_sent() {
    let mut kinds = settings_kinds();
    kinds.extend(["excluded_apps_added", "menu_bar_icon_active", "menu_bar_icon_inactive"]);
    for kind in [
        "capture_mode",
        "keep_media_days",
        "keep_text_days",
        "transcript_language",
        "menu_bar_icon_active",
        "menu_bar_icon_inactive",
        "start_at_login",
        "notes_runner",
        "spoken_languages",
        "excluded_apps_added",
        "excluded_apps_removed",
        "continuous_interval_seconds",
        "search_by_meaning",
        "app_rule",
        "app_rule_removed",
        "call_summary",
        "memory_notes",
        "notifications",
        "voice",
        "shortcuts",
    ] {
        assert!(kinds.contains(&kind), "{kind} cannot be changed in Settings");
    }
}

#[test]
fn each_change_goes_to_its_own_route() {
    let misa = misa(None);
    let mut settings = live();
    let dir = misa.data_dir();
    let mut sent = |change: Option<Send>| {
        run(send(&dir, change.unwrap())).unwrap();
        misa.sent()
    };
    assert_eq!(
        sent(settings.act(Act::Press("capture_mode:continuous".into()))),
        ("post".into(), "/control/settings".into(), json!({"kind": "capture_mode", "value": "continuous"}))
    );
    assert_eq!(sent(settings.act(Act::Quit)), ("post".into(), "/control/quit".into(), json!({})));
    assert_eq!(
        sent(settings.use_image("inactive", "menu_bar_icon_inactive", PathBuf::from("/tmp/icon.png"))),
        ("post".into(), "/control/menu-icon-image".into(), json!({"state": "inactive", "source_path": "/tmp/icon.png"}))
    );
    assert_eq!(
        sent(reviewed(&mut settings, Act::RemoveSnippet("Sign-off".into()))),
        ("put".into(), "/control/snippets".into(), json!({"snippets": [{"name": "Address", "text": "1 Main St"}]}))
    );
    settings.act(Act::Type(Field::Goals, "Hire a designer".into()));
    assert_eq!(sent(settings.act(Act::SaveGoals)), ("put".into(), "/control/goals".into(), json!({"text": "Hire a designer"})));
    assert_eq!(
        sent(settings.act(Act::FlipDailyNote)),
        ("put".into(), "/control/daily-note".into(), json!({"enabled": false, "time": "18:00", "instructions": "Write what I did today."}))
    );
}

#[test]
fn the_daily_note_s_switch_saves_at_once_and_its_fields_save_when_one_is_left() {
    let mut settings = live();
    assert_eq!(settings.act(Act::SaveDailyNote), None, "nothing changed");
    settings.act(Act::Type(Field::DailyTime, "07:30".into()));
    // The switch sends the time on screen, so it cannot undo an edit that was saved a moment before it.
    assert_eq!(
        settings.act(Act::FlipDailyNote),
        Some(Send::DailyNote { enabled: false, time: "07:30".into(), instructions: "Write what I did today.".into() })
    );
    settings.act(Act::Type(Field::DailyInstructions, "List my calls.".into()));
    let save = settings.act(Act::SaveDailyNote);
    assert_eq!(save, Some(Send::DailyNote { enabled: true, time: "07:30".into(), instructions: "List my calls.".into() }));
    assert_eq!(save.unwrap().kind(), "daily_note");

    // A read while typing keeps the typed fields; an untouched field takes the saved value.
    let mut settings = live();
    settings.act(Act::Type(Field::DailyInstructions, "List my calls.".into()));
    settings.heard_daily_note(Ok(Some(daily(false, "09:00", "Write what I did today."))));
    assert_eq!((settings.typed.daily_time.as_str(), settings.typed.daily_instructions.as_str()), ("09:00", "List my calls."));
    assert!(settings.daily_note_changed());
}

#[test]
fn the_daily_note_is_drawn_with_its_switch_time_and_instructions() {
    let page = html(SettingsPage::NotesMemory, live());
    let switch = page.split(r#"id="daily-note-on""#).nth(1).unwrap().split('>').next().unwrap().to_string();
    assert!(switch.contains(r#"aria-checked="true""#), "{switch}");
    let time = page.split(r#"id="daily-note-time""#).nth(1).unwrap().split('>').next().unwrap().to_string();
    assert!(time.contains(r#"type="time""#) && time.contains(r#"value="18:00""#), "{time}");
    assert!(page.contains("Write what I did today."));
    let recording = html(SettingsPage::Recording, live());
    for button in ["Save daily note", "Save goals", "save-daily-note", "save-goals", "save-instructions:"] {
        assert!(!page.contains(button) && !recording.contains(button), "{button}: fields save when they are left");
    }

    // A refusal shows Misa's words under the row, and a broken job.md is said.
    let mut settings = live();
    settings.sent("daily_note", Err(anyhow::anyhow!("the time must be HH:MM, such as 18:00")));
    let mut broken = daily(false, "18:00", "Write a note.");
    broken.problem = Some("no schedule line".into());
    settings.heard_daily_note(Ok(Some(broken)));
    let page = html(SettingsPage::NotesMemory, settings.clone());
    assert_eq!(page.matches("the time must be HH:MM, such as 18:00").count(), 1);
    assert!(page.contains("be read (no schedule line). Misa leaves it as it is."));
    // A broken file is never saved over: neither control sends anything.
    settings.act(Act::Type(Field::DailyTime, "07:00".into()));
    assert_eq!(settings.act(Act::FlipDailyNote), None);
    assert_eq!(settings.act(Act::SaveDailyNote), None);

    // Without a running Misa the job cannot be read, and the page says so.
    let mut settings = Settings::default();
    settings.read(Ok(None), tempfile::tempdir().unwrap().path());
    let page = html(SettingsPage::NotesMemory, settings);
    assert!(page.contains("Open Misa to see and change the daily note."));
    assert!(!page.contains(r#"id="daily-note-on""#));
}

#[test]
fn choosing_an_image_sends_nothing_until_a_file_is_picked() {
    let mut settings = live();
    assert_eq!(settings.act(Act::ChooseImage { state: "active", kind: "menu_bar_icon_active" }), None);
    assert_eq!(
        settings.use_image("active", "menu_bar_icon_active", PathBuf::from("/tmp/a.png")).map(|send| send.kind()),
        Some("menu_bar_icon_active")
    );
    let drawn = html(SettingsPage::App, settings);
    assert!(drawn.contains("data-pick=\"menu_bar_icon_active:choose\"") && drawn.contains("data-pick=\"menu_bar_icon_inactive:choose\""));
}

#[test]
fn without_misa_the_settings_come_from_config_toml_and_cannot_be_changed() {
    let misa = FakeMisa::stopped();
    let dir = misa.data_dir();
    let port: toml_port::Port = toml_port::read(&dir);
    std::fs::write(dir.join("config.toml"), format!("api_port = {}\ncapture_mode = \"continuous\"\nkeep_media_days = 30\n", port.0)).unwrap();
    let mut settings = Settings::default();
    let read = run(recorder::settings(&dir));
    assert!(!settings.read(read, &dir));
    let Shown::FromFile(values) = settings.shown.clone() else { panic!("expected settings from config.toml, got {:?}", settings.shown) };
    assert_eq!((values.capture_mode.as_str(), values.keep_media_days.clone()), ("continuous", json!(30)));
    assert_eq!((settings.snippets.clone(), settings.goals_saved.clone()), (None, None));
    // Nothing can be sent.
    for act in [
        Act::Press("capture_mode:changes".into()),
        Act::Add(Adds::App),
        Act::Quit,
        Act::SaveGoals,
        Act::SaveSnippet,
        Act::RemoveSnippet("Address".into()),
        Act::RecordKey("palette_key", "Command+K".into()),
        Act::RecordKey("voice", "off".into()),
        Act::SaveInstructions("Slack".into()),
    ] {
        settings.typed.app = "Signal".into();
        assert_eq!(settings.act(act.clone()), None, "{act:?} was sent while Misa is not running");
    }
    assert_eq!(settings.use_image("active", "menu_bar_icon_active", PathBuf::from("/tmp/a.png")), None);
    // Each page says so, and no control can be pressed.
    for page in SettingsPage::ALL {
        let drawn = html(page, settings.clone());
        assert!(drawn.contains("These are the settings in config.toml; open Misa to change them."), "{page:?}");
        for button in drawn.split("<button").skip(1) {
            assert!(disabled(button), "{page:?} has a live control: {button:.200}");
        }
        assert!(!drawn.contains("<input") && !drawn.contains("<textarea"), "{page:?} has a field");
    }
}

/// The port the stopped Misa's config.toml names.
mod toml_port {
    pub struct Port(pub u16);
    pub fn read(dir: &std::path::Path) -> Port {
        let text = std::fs::read_to_string(dir.join("config.toml")).unwrap();
        Port(text.trim().strip_prefix("api_port = ").unwrap().parse().unwrap())
    }
}

#[test]
fn a_failed_read_keeps_the_refusals_and_says_what_failed() {
    let mut settings = live();
    settings.sent("goals", Err(anyhow::anyhow!("no room")));
    assert!(!settings.read(Err(anyhow::anyhow!("Misa replied 500")), Path::new("/nowhere")));
    assert_eq!(settings.shown, Shown::Failed("Misa replied 500".into()));
    assert_eq!(settings.refused.len(), 1);
    assert!(html(SettingsPage::App, settings).contains("Misa replied 500"));
    assert!(html(SettingsPage::App, Settings::default()).contains("Reading settings"));
}

#[test]
fn the_running_config_replaces_what_is_shown_and_asks_for_the_rest_once() {
    let mut settings = Settings::default();
    assert_eq!(settings.heard(values()), Refresh::Lists);
    assert_eq!(settings.heard(values()), Refresh::None);
    let mut changed = values();
    changed.capture_mode = "continuous".into();
    assert_eq!(settings.heard(changed.clone()), Refresh::None);
    assert_eq!(settings.live(), Some(&changed));
}

#[test]
fn the_five_pages_show_every_group_exactly_once() {
    let values = from_file(&misa_config::UserConfig::default());
    let mut shown: Vec<&str> = SettingsPage::ALL.iter().flat_map(|page| page.groups().iter().copied()).collect();
    let mut all: Vec<&str> = layout(&values).into_iter().map(|(title, _)| title).collect();
    shown.sort();
    all.sort();
    assert_eq!(shown, all);
    // Each page draws its own groups and no other page's.
    let settings = live();
    for page in SettingsPage::ALL {
        let drawn = html(page, settings.clone());
        for title in &all {
            let heading = format!(">{title}</");
            assert_eq!(drawn.contains(&heading), page.groups().contains(title), "{title} on {page:?}");
        }
    }
    for (section, page) in [
        (Section::Recording, SettingsPage::Recording),
        (Section::CallsVoice, SettingsPage::CallsVoice),
        (Section::NotesMemory, SettingsPage::NotesMemory),
        (Section::App, SettingsPage::App),
        (Section::About, SettingsPage::About),
    ] {
        assert_eq!(SettingsPage::of(section), Some(page));
    }
    assert_eq!(SettingsPage::of(Section::Chat), None);
}

#[test]
fn the_app_page_says_when_macos_has_the_login_item_off() {
    let shown = |login_item: Option<&str>| {
        let mut settings = live();
        settings.login_item = login_item.map(str::to_string);
        html(SettingsPage::App, settings)
    };
    assert!(shown(Some("needs_approval")).contains("Allow Misa in System Settings"));
    assert!(shown(Some("off")).contains("login item off. Switch Start at login off and on"));
    for quiet in [Some("on"), None] {
        let page = shown(quiet);
        assert!(!page.contains("Login Items"), "{quiet:?}");
    }
    // The setting is off, so macOS having no login item is what was asked for.
    assert_eq!(login_item_note(false, Some("off")), None);
}

#[test]
fn a_refused_press_is_said_on_the_row_that_holds_the_pressed_control_and_on_no_other() {
    let rows: Vec<Row> = layout(&values()).into_iter().flat_map(|(_, rows)| rows).collect();
    let mut pressed = 0;
    let mut removals = Vec::new();
    for row in &rows {
        for pick in picks(row.control.clone()).into_iter().filter(|pick| pick.allowed) {
            let mut settings = live();
            let sent = settings.act(Act::Press(pick.id.clone()));
            let change = if matches!(pick.kind, "app_rule_removed" | "excluded_apps_removed" | "spoken_languages") {
                assert_eq!(sent, None, "{} sent before approval", pick.id);
                let review = settings.review.as_ref().expect("removal needs approval");
                assert_eq!(review.trigger, pick.id);
                let expected = Send::Setting { kind: pick.kind, under: pick.under, value: pick.value };
                assert_eq!(review.change, expected);
                let id = settings.review_id;
                let approved = settings.act(Act::Confirm(id)).expect("approved removal must send");
                assert_eq!(approved, expected);
                assert_eq!(settings.act(Act::Confirm(id)), None);
                removals.push(pick.id.clone());
                approved
            } else {
                assert!(settings.review.is_none(), "{} unexpectedly needs approval", pick.id);
                sent.unwrap_or_else(|| panic!("{} cannot be pressed", pick.id))
            };
            let under = change.kind();
            assert!(!settings.sent(under, Err(anyhow::anyhow!("refused"))));
            assert_eq!(settings.refused.get(under).map(String::as_str), Some("refused"));
            let shown_on: Vec<&str> = rows.iter().filter(|row| row.kinds.contains(&under)).map(|row| row.label).collect();
            assert_eq!(shown_on, [row.label], "a refused press of {} is stored under {under}", pick.id);
            pressed += 1;
        }
    }
    removals.sort();
    assert_eq!(removals, ["app_rule_removed:Slack", "excluded_apps_removed:Notes App", "spoken_languages:remove:english", "spoken_languages:remove:hindi"]);
    assert!(pressed >= 60, "{pressed}");
}

#[test]
fn about_has_its_own_page_and_says_what_misa_is_its_version_and_who_made_it() {
    assert_eq!(SettingsPage::About.groups(), ["About"]);
    assert_eq!(Section::settings().last(), Some(Section::About), "About ends the Settings list");
    let (_, rows) = layout(&values()).into_iter().find(|(title, _)| *title == "About").unwrap();
    assert_eq!(rows.iter().map(|row| row.label).collect::<Vec<_>>(), ["Version", "Made by", "Source"]);
    assert_eq!(rows[0].control, Control::Words(format!("Misa {}", env!("CARGO_PKG_VERSION"))));
    let links: Vec<&str> = rows.iter().filter_map(|row| if let Control::Link { url, .. } = &row.control { Some(*url) } else { None }).collect();
    assert_eq!(links, ["https://github.com/monarchmaisuriya", env!("CARGO_PKG_REPOSITORY")]);
    assert!(links.iter().all(|link| crate::open::is_safe_link(link)));
    assert!(rows.iter().all(|row| picks(row.control.clone()).is_empty() && row.kinds.is_empty()), "About changes nothing");
    let drawn = html(SettingsPage::About, live());
    for words in ["About", "Monarch Maisuriya", concat!("Misa ", env!("CARGO_PKG_VERSION")), "MITNC-1.0", "Intelligent Service Assistant"] {
        assert!(drawn.contains(words), "{words}");
    }
    assert!(!html(SettingsPage::App, live()).contains("Made by"));
}

#[test]
fn settings_reviews_expire_on_cancel_edit_refresh_or_target_change() {
    for action in [
        Act::Press("spoken_languages:remove:hindi".into()),
        Act::Press("excluded_apps_removed:Notes App".into()),
        Act::Press("app_rule_removed:Slack".into()),
        Act::RemoveSnippet("Address".into()),
        Act::SaveSnippet,
    ] {
        let mut state = live();
        state.act(Act::EditSnippet("Address".into()));
        state.act(Act::Type(Field::SnippetText, "Changed".into()));
        let draft = state.typed.clone();
        assert_eq!(state.act(action.clone()), None);
        let first = state.review_id;
        assert!(state.review.is_some());
        assert_eq!(state.act(Act::Cancel(first)), None);
        assert_eq!(state.act(Act::Confirm(first)), None);
        assert_eq!(state.typed, draft);
        for invalidate in 0..5 {
            let mut state = state.clone();
            assert_eq!(state.act(action.clone()), None);
            let id = state.review_id;
            match invalidate {
                0 => assert_eq!(state.act(Act::Type(Field::SnippetText, "Another".into())), None),
                1 => assert_eq!(state.act(Act::RemoveSnippet("Sign-off".into())), None),
                2 => state.shown = Shown::Reading,
                3 => state.snippets.as_mut().unwrap().reverse(),
                _ => { state.read(Ok(Some(values())), Path::new("/nowhere")); }
            }
            assert_eq!(state.act(Act::Confirm(id)), None);
        }
        assert!(reviewed(&mut state, action).is_some());
    }
}

#[test]
fn saved_snippets_require_unique_targets_and_an_idle_sender() {
    let mut state = live();
    let remove = Act::RemoveSnippet("Address".into());
    assert_eq!(state.act(remove.clone()), None);
    let busy = state.sends.start(Send::Goals("Draft".into()));
    assert!(busy.is_some());
    assert_eq!(state.act(Act::Confirm(state.review_id)), None);
    assert_eq!(state.sends.ended(true), None);
    let list = state.snippets.as_mut().unwrap();
    list.push(list[0].clone());
    assert_eq!(state.act(remove), None);
    assert!(state.review.is_none());
    assert_eq!(state.act(Act::RemoveSnippet("Missing".into())), None);
    assert!(state.review.is_none());
}

pub(crate) fn sample(name: &str, body: &str) {
    use crate::window_prefs::{Theme, WindowPrefs};
    for theme in [Theme::Light, Theme::Dark] {
        let prefs = WindowPrefs { theme, ..WindowPrefs::default() };
        crate::page::keep_case(name, format!(r#"<div class="flex h-full">{body}</div>"#), &prefs);
    }
}

#[test]
fn settings_views_show_live_offline_and_review_controls() {
    for (page, name) in [
        (SettingsPage::Recording, "recording"),
        (SettingsPage::CallsVoice, "calls-voice"),
        (SettingsPage::NotesMemory, "notes-memory"),
        (SettingsPage::App, "app"),
        (SettingsPage::About, "about"),
    ] {
        let mut state = live();
        let body = html(page, state.clone());
        assert!(body.contains(page.title()));
        sample(&format!("settings-{name}"), &body);
        state.shown = Shown::FromFile(values());
        state.snippets = None;
        let body = html(page, state);
        assert!(body.contains("open Misa to change them"));
        sample(&format!("offline-{name}"), &body);
    }
    let mut state = live();
    state.act(Act::EditSnippet("Address".into()));
    state.act(Act::Type(Field::SnippetText, "Changed".into()));
    assert_eq!(state.act(Act::SaveSnippet), None);
    let body = html(SettingsPage::NotesMemory, state);
    assert!(body.contains("Replace Address") && body.contains("Cancel"));
    sample("replace-snippet", &body);
}

#[test]
fn snippet_changes_never_queue_an_older_list() {
    let mut state = live();
    let old = state.snippets.clone();
    let version = state.begin_snippets();
    let removal = reviewed(&mut state, Act::RemoveSnippet("Address".into())).unwrap();
    let change = state.sends.start(removal).unwrap();
    state.act(Act::Type(Field::SnippetName, "New".into()));
    state.act(Act::Type(Field::SnippetText, "Third".into()));
    assert_eq!(state.act(Act::SaveSnippet), None, "older list submitted while saving");
    assert!(state.finish_change(change, Ok(())));
    assert_eq!(state.sends.ended(true), None);
    state.finish_snippets(version, Ok(old));
    let Some(Send::Snippets(list, _)) = state.act(Act::SaveSnippet) else { panic!("expected next list") };
    assert_eq!(list.iter().map(|item| item.name.as_str()).collect::<Vec<_>>(), ["Sign-off", "New"]);
}

#[test]
fn refused_replacement_retains_the_draft_for_retry() {
    let mut state = live();
    state.act(Act::EditSnippet("Address".into()));
    state.act(Act::Type(Field::SnippetText, "Replacement".into()));
    let draft = state.typed.clone();
    let replacement = reviewed(&mut state, Act::SaveSnippet).unwrap();
    let change = state.sends.start(replacement).unwrap();
    assert!(!state.finish_change(change.clone(), Err(anyhow::anyhow!("Not saved"))));
    assert_eq!(state.sends.ended(false), None);
    assert_eq!(state.typed, draft, "refusal lost the edited snippet");
    assert_eq!(reviewed(&mut state, Act::SaveSnippet), Some(change));
}

#[test]
fn app_and_language_fields_have_visible_names() {
    let recording = html(SettingsPage::Recording, live());
    let voice = html(SettingsPage::CallsVoice, live());
    for id in ["add-app-field", "add-rule-app-field", "instructions-Slack", "add-language-field"] {
        let label = format!("for=\"{id}\"");
        assert!(recording.contains(&label) || voice.contains(&label), "missing label {id}");
    }
}

#[test]
fn adding_a_rule_never_replaces_an_existing_privacy_choice() {
    let mut state = live();
    let mut saved = values();
    saved.apps.get_mut("Slack").unwrap().record = false;
    state.read(Ok(Some(saved)), Path::new("/nowhere"));
    state.act(Act::Type(Field::RuleApp, " slack ".into()));
    assert_eq!(state.act(Act::Add(Adds::RuleApp)), None, "adding an existing app enabled recording");
    assert_eq!(state.typed.rule_app, " slack ");
    assert!(!state.live().unwrap().apps["Slack"].record);
}

#[test]
fn adding_a_language_never_restores_a_removed_language() {
    let mut state = live();
    let version = state.begin_read();
    let removal = reviewed(&mut state, Act::Press("spoken_languages:remove:hindi".into())).unwrap();
    let change = state.sends.start(removal).unwrap();
    state.act(Act::Type(Field::Language, "Tamil".into()));
    assert_eq!(state.act(Act::Add(Adds::Language)), None, "language add queued the old list");
    assert!(state.finish_change(change, Ok(())));
    assert_eq!(state.sends.ended(true), None);
    assert!(!state.finish_read(version, Ok(Some(values())), Path::new("/nowhere")));
    assert_eq!(state.heard(values()), Refresh::None);
    assert_eq!(state.act(Act::Add(Adds::Language)), None);
    let accepted = state.live().unwrap().clone();
    assert_eq!(accepted.spoken_languages, vec!["english"]);
    let latest = state.begin_read();
    assert!(state.finish_read(latest, Ok(Some(accepted)), Path::new("/nowhere")));
    assert_eq!(setting(state.act(Act::Add(Adds::Language))), json!({"kind":"spoken_languages","value":["english","Tamil"]}));
}

#[test]
fn successful_snippet_write_preserves_a_newer_draft() {
    let mut state = live();
    state.act(Act::EditSnippet("Address".into()));
    state.act(Act::Type(Field::SnippetText, "Replacement".into()));
    let request = reviewed(&mut state, Act::SaveSnippet).unwrap();
    let change = state.sends.start(request).unwrap();
    state.act(Act::Type(Field::SnippetText, "Still typing".into()));
    assert!(state.finish_change(change, Ok(())));
    assert_eq!(state.sends.ended(true), None);
    assert_eq!(state.typed.snippet_text, "Still typing");
    assert_eq!(state.snippets.unwrap()[0].text, "Replacement");
}

#[test]
fn a_second_switch_cannot_restore_recording_and_blur_cannot_restore_a_rule() {
    let mut state = live();
    let record = state.act(Act::Press("app_rule:Slack:record".into())).unwrap();
    let first = state.sends.start(record).unwrap();
    let pictures = Act::Press("app_rule:Slack:pictures".into());
    assert_eq!(state.act(pictures.clone()), None, "old rule submitted while saving");
    assert!(state.finish_change(first, Ok(())));
    assert_eq!(state.sends.ended(true), None);
    assert_eq!(state.act(pictures.clone()), None);
    let mut fresh = values();
    fresh.apps.get_mut("Slack").unwrap().record = false;
    let version = state.begin_read();
    assert!(state.finish_read(version, Ok(Some(fresh)), Path::new("/nowhere")));
    assert_eq!(setting(state.act(pictures))["value"]["record"], false);
    let remove = reviewed(&mut state, Act::Press("app_rule_removed:Slack".into())).unwrap();
    let request = state.sends.start(remove).unwrap();
    state.act(Act::Type(Field::Instructions("Slack".into()), "Keep this draft".into()));
    let blur = Act::SaveInstructions("Slack".into());
    assert_eq!(state.act(blur.clone()), None);
    assert!(state.finish_change(request, Ok(())));
    assert_eq!(state.sends.ended(true), None);
    assert_eq!(state.act(blur.clone()), None);
    let mut fresh = values();
    fresh.apps.remove("Slack");
    let version = state.begin_read();
    assert!(state.finish_read(version, Ok(Some(fresh)), Path::new("/nowhere")));
    assert_eq!(state.heard(values()), Refresh::Settings);
    assert_eq!(state.act(blur), None);
    assert_eq!(state.typed.instructions["Slack"], "Keep this draft");
}

#[test]
fn an_older_shell_poll_cannot_restore_a_language_after_reload() {
    let mut state = live();
    let removal = reviewed(&mut state, Act::Press("spoken_languages:remove:hindi".into())).unwrap();
    let request = state.sends.start(removal).unwrap();
    assert!(state.finish_change(request, Ok(())));
    state.sends.ended(true);
    let version = state.begin_read();
    let mut fresh = values();
    fresh.spoken_languages = vec!["english".into()];
    assert!(state.finish_read(version, Ok(Some(fresh)), Path::new("/nowhere")));
    let accepted = state.live().unwrap().clone();
    assert_eq!(state.heard(values()), Refresh::Settings);
    state.act(Act::Type(Field::Language, "Tamil".into()));
    assert_eq!(state.act(Act::Add(Adds::Language)), None);
    let latest = state.begin_read();
    assert!(state.finish_read(latest, Ok(Some(accepted)), Path::new("/nowhere")));
    assert_eq!(setting(state.act(Act::Add(Adds::Language)))["value"], json!(["english", "Tamil"]));
}

#[test]
fn switching_snippets_mounts_a_fresh_cancel_and_rejects_old_approval() {
    use crate::app::shared_sample::{activate, click, target};
    use dioxus::html::{set_event_converter, SerializedHtmlEventConverter};
    use std::{cell::RefCell, rc::Rc};
    type Changes = Rc<RefCell<Vec<Send>>>;
    fn fixture() -> Element {
        let changes = use_context::<Changes>();
        let mut state = use_signal(live);
        rsx! {
            SettingsView {
                page: SettingsPage::NotesMemory,
                settings: state(),
                appearance: rsx! {},
                on: move |act| {
                    if let Some(change) = state.write().act(act) {
                        changes.borrow_mut().push(change);
                    }
                }
            }
        }
    }
    set_event_converter(Box::new(SerializedHtmlEventConverter));
    let changes = Changes::default();
    let mut dom = VirtualDom::new(fixture);
    dom.insert_any_root_context(Box::new(changes.clone()));
    let first = dom.rebuild_to_vec();
    let address = target(&first, "remove-snippet:Address");
    let sign_off = target(&first, "remove-snippet:Sign-off");
    let start = activate(&mut dom, address);
    sample("snippet-first", &dioxus_ssr::render(&dom));
    click(&dom, sign_off);
    let replaced = activate(&mut dom, target(&start, "Remove Address after review"));
    assert!(changes.borrow().is_empty());
    let body = dioxus_ssr::render(&dom);
    assert!(body.contains("data-misa-review=\"remove-snippet:Sign-off\""));
    sample("snippet-second", &body);
    activate(&mut dom, target(&replaced, "Cancel"));
    assert!(changes.borrow().is_empty());
    let prompt = activate(&mut dom, sign_off);
    let confirm = target(&prompt, "Remove Sign-off after review");
    click(&dom, confirm);
    activate(&mut dom, confirm);
    assert!(matches!(changes.borrow().as_slice(), [Send::Snippets(list, None)] if list.len() == 1 && list[0].name == "Address"));
}

#[test]
fn a_shell_change_blocks_writes_from_old_rules_and_languages_until_readback() {
    let mut state = live();
    let mut fresh = values();
    fresh.apps.get_mut("Slack").unwrap().record = false;
    fresh.spoken_languages = vec!["english".into()];
    let older = state.begin_read();
    assert_eq!(state.heard(fresh.clone()), Refresh::Settings);
    let latest = state.begin_read();
    state.act(Act::Type(Field::Language, "Tamil".into()));
    let pictures = Act::Press("app_rule:Slack:pictures".into());
    assert_eq!(state.act(pictures.clone()), None);
    assert_eq!(state.act(Act::Add(Adds::Language)), None);
    assert_eq!(state.typed.language, "Tamil");
    for id in ["app_rule_removed:Slack", "spoken_languages:remove:hindi", "excluded_apps_removed:Notes App"] {
        assert_eq!(state.act(Act::Press(id.into())), None);
        assert!(state.review.is_none());
    }
    state.act(Act::Type(Field::Instructions("Slack".into()), "New draft".into()));
    assert_eq!(state.act(Act::SaveInstructions("Slack".into())), None);
    assert!(!state.finish_read(older, Ok(Some(values())), Path::new("/nowhere")));
    assert_eq!(state.act(pictures.clone()), None);
    assert!(state.finish_read(latest, Ok(Some(fresh)), Path::new("/nowhere")));
    let rule = setting(state.act(pictures));
    assert_eq!(rule["value"]["record"], false);
    assert_eq!(rule["value"]["instructions"], "New draft");
    assert_eq!(setting(state.act(Act::Add(Adds::Language)))["value"], json!(["english", "Tamil"]));
}

#[test]
fn toggling_shortcut_listening_does_not_send_a_setting() {
    use crate::app::shared_sample::{activate, target};
    use dioxus::html::{set_event_converter, SerializedHtmlEventConverter};
    fn fixture() -> Element {
        rsx! {
            SettingsView {
                page: SettingsPage::App,
                settings: live(),
                appearance: rsx! {},
                on: |_| -> () { panic!("listening alone should not change settings") },
            }
        }
    }
    set_event_converter(Box::new(SerializedHtmlEventConverter));
    let mut dom = VirtualDom::new(fixture);
    let button = target(&dom.rebuild_to_vec(), "key:voice");
    activate(&mut dom, button);
    let listening = dioxus_ssr::render(&dom);
    assert!(listening.contains("Press the new key"));
    sample("shortcut-listening", &listening);
    activate(&mut dom, button);
    assert!(!dioxus_ssr::render(&dom).contains("Press the new key"));
}

#[test]
fn overlapping_shortcut_voice_and_quiet_hours_edits_wait_for_fresh_values() {
    for (first, second, key) in [
        ("shortcuts:selection_popup", "shortcuts:snippet_picker", Some("palette_key")),
        ("voice:Toggle", "voice:spoken_replies", Some("voice")),
        ("notifications", "notifications:quiet_end:07:00", None),
    ] {
        let mut state = live();
        let change = state.act(Act::Press(first.into())).unwrap();
        let request = state.sends.start(change).unwrap();
        let next = Act::Press(second.into());
        let record = key.map(|name| Act::RecordKey(name, "Command+K".into()));
        assert_eq!(state.act(next.clone()), None, "{first} still saving");
        if let Some(act) = record.clone() {
            assert_eq!(state.act(act), None);
        }
        assert!(state.finish_change(request, Ok(())));
        assert_eq!(state.sends.ended(true), None);
        assert_eq!(state.act(next.clone()), None, "{first} awaiting readback");
        if let Some(act) = record.clone() {
            assert_eq!(state.act(act), None);
        }
        let mut fresh = values();
        fresh.shortcuts.selection_popup = false;
        fresh.voice.mode = misa_config::DictationMode::Toggle;
        fresh.notifications.enabled = false;
        let version = state.begin_read();
        assert!(state.finish_read(version, Ok(Some(fresh)), Path::new("/nowhere")));
        let value = setting(state.act(next));
        match first {
            "shortcuts:selection_popup" => {
                assert_eq!(value["value"]["selection_popup"], false);
                assert_eq!(value["value"]["snippet_picker"], false);
                let Some(Send::ShortcutKey { value, .. }) = state.act(record.unwrap()) else { panic!("missing key change") };
                assert_eq!(value["selection_popup"], false);
            }
            "voice:Toggle" => {
                assert_eq!(value["value"]["mode"], "toggle");
                assert_eq!(setting(state.act(record.unwrap()))["value"]["mode"], "toggle");
            }
            _ => assert_eq!(value["value"]["enabled"], false),
        }
    }
}

#[test]
fn a_late_shell_poll_cannot_restore_shortcuts_voice_or_notifications() {
    for id in ["shortcuts:snippet_picker", "voice:spoken_replies", "notifications:quiet_end:07:00"] {
        let mut state = live();
        let mut fresh = values();
        match id {
            "shortcuts:snippet_picker" => fresh.shortcuts.selection_popup = false,
            "voice:spoken_replies" => fresh.voice.mode = misa_config::DictationMode::Toggle,
            _ => fresh.notifications.enabled = false,
        }
        let version = state.begin_read();
        assert!(state.finish_read(version, Ok(Some(fresh.clone())), Path::new("/nowhere")));
        assert_eq!(state.heard(values()), Refresh::Settings, "{id}");
        assert_eq!(state.live(), Some(&fresh));
        let next = Act::Press(id.into());
        assert_eq!(state.act(next.clone()), None);
        assert_eq!(state.act(Act::RecordKey("voice", "Command+K".into())), None);
        let latest = state.begin_read();
        assert!(state.finish_read(latest, Ok(Some(fresh)), Path::new("/nowhere")));
        let change = setting(state.act(next));
        match id {
            "shortcuts:snippet_picker" => assert_eq!(change["value"]["selection_popup"], false),
            "voice:spoken_replies" => assert_eq!(change["value"]["mode"], "toggle"),
            _ => assert_eq!(change["value"]["enabled"], false),
        }
    }
}

#[test]
fn app_appearance_remains_available_during_reads_and_failures() {
    use crate::pages::appearance::AppearanceView;
    use crate::window_prefs::{Theme, WindowPrefs};

    #[component]
    fn AppSample(settings: Settings, prefs: WindowPrefs) -> Element {
        rsx! { SettingsView {
            page: SettingsPage::App, settings,
            appearance: rsx! { AppearanceView { prefs, on: |_| {} } },
            on: |_| {}
        } }
    }
    for (case, shown, message) in [
        ("app-appearance", Shown::Live(values()), "Start at login"),
        ("app-reading", Shown::Reading, "Reading settings"),
        ("app-failed", Shown::Failed("Cannot read settings".into()), "Cannot read settings"),
        ("app-offline", Shown::FromFile(values()), "open Misa to change them"),
    ] {
        for theme in [Theme::Light, Theme::Dark] {
            let prefs = WindowPrefs { theme, ..WindowPrefs::default() };
            let settings = Settings { shown: shown.clone(), ..Settings::default() };
            let mut dom = VirtualDom::new_with_props(AppSample, AppSampleProps { settings, prefs });
            dom.rebuild_in_place();
            let body = dioxus_ssr::render(&dom);
            assert!(body.contains(message) && body.contains("data-pick=\"data-theme:"), "{case}");
            crate::page::keep_case(case, format!(r#"<div class="flex h-full">{body}</div>"#), &prefs);
        }
    }
}
