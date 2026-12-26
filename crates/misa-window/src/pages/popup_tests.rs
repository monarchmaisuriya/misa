use super::*;
use crate::fake_misa::FakeMisa;
use crate::pages::settings::tests::settings_json;
use serde_json::{json, Value};
use std::sync::Arc;

fn snippet(name: &str, text: &str) -> Snippet {
    Snippet { name: name.into(), text: text.into(), trigger: None }
}

fn html(popup: Popup) -> String {
    #[component]
    fn Shown(popup: Popup) -> Element {
        rsx! { PopupView { popup, on: |_| {} } }
    }
    let mut dom = VirtualDom::new_with_props(Shown, ShownProps { popup });
    dom.rebuild_in_place();
    crate::page::keep_sample(dioxus_ssr::render(&dom))
}

#[test]
fn popup_reviews_are_bound_to_the_question_and_escape_cancels_first() {
    let mut popup=Popup::new(Mode::Selection);
    popup.done(Done::Selection(Held::Text("Long text ".repeat(80)),Some(AskState{runner:"claude".into(),blocked:None})));
    assert!(popup.act(Act::Ask).is_empty());
    let body=html(popup.clone());
    let first=selection(&popup).review_id;
    crate::app::shared_sample::preview("selection-review",&body);
    assert!(popup.act(Act::Key(Pressed::Escape)).is_empty());
    assert!(popup.act(Act::Send(first)).is_empty());
    assert!(popup.act(Act::Ask).is_empty());
    let old_send=Act::Send(selection(&popup).review_id);
    let old_cancel=Act::Cancel(selection(&popup).review_id);
    popup.act(Act::Typed("Summarise".into()));
    assert!(popup.act(old_send.clone()).is_empty());
    assert!(popup.act(Act::Ask).is_empty());
    assert!(popup.act(old_send).is_empty());
    assert!(popup.act(old_cancel).is_empty());
    assert!(selection(&popup).asking_to_send.is_some());
    let current=selection(&popup).review_id;
    assert!(matches!(popup.act(Act::Send(current)).as_slice(),[Do::Ask{runner,..}] if runner=="claude"));
    assert!(popup.act(Act::Send(current)).is_empty());
    assert!(body.contains("data-misa-review=\"question\""));
    assert!(body.contains("aria-label=\"Question about selected text\""));
}

#[test]
fn popup_keys_wait_for_composition_then_request_one_paste() {
    use dioxus::core::Mutation;
    use dioxus::html::{Code,Location,Modifiers,PlatformEventData,SerializedHtmlEventConverter,SerializedKeyboardData,set_event_converter};
    use std::{any::Any,cell::RefCell,rc::Rc};
    fn sample() -> Element {
        let work=use_context::<Rc<RefCell<Vec<Do>>>>();
        let mut state=use_signal(|| {
            let mut popup=Popup::new(Mode::Snippets);
            popup.done(Done::Snippets(Listed::List(vec![snippet("First","A"),snippet("Second","B")])));
            popup
        });
        rsx! { PopupView { popup:state(), on:move |act| work.borrow_mut().extend(state.write().act(act)) } }
    }
    set_event_converter(Box::new(SerializedHtmlEventConverter));
    let work=Rc::new(RefCell::new(Vec::<Do>::new()));
    let mut dom=VirtualDom::new(sample);
    dom.insert_any_root_context(Box::new(work.clone()));
    let changes=dom.rebuild_to_vec();
    let field=changes.edits.iter().find_map(|edit|match edit {
        Mutation::NewEventListener { name,id } if name=="input"=>Some(*id),
        _=>None,
    }).unwrap();
    for (key,code,composing,count) in [
        (Key::ArrowDown,Code::ArrowDown,false,0),
        (Key::Enter,Code::Enter,true,0),
        (Key::Enter,Code::Enter,false,1),
        (Key::Enter,Code::Enter,false,1),
    ] {
        let event=SerializedKeyboardData::new(key,code,Location::Standard,false,Modifiers::empty(),composing);
        let data=PlatformEventData::new(Box::new(event));
        dom.runtime().handle_event("keydown",Event::new(Rc::new(data) as Rc<dyn Any>,true),field);
        dom.process_events();
        dom.render_immediate_to_vec();
        assert_eq!(work.borrow().len(),count);
    }
    assert_eq!(*work.borrow(),vec![Do::Paste("Second".into())]);
}

#[test]
fn keyboard_picks_have_a_visible_marker() {
    let mut list=Popup::new(Mode::Snippets);
    list.done(Done::Snippets(Listed::List(vec![snippet(&"Long".repeat(60),"Body"),snippet("Weekly","Review")])));
    let body=html(list.clone());
    crate::app::shared_sample::preview("snippet-picker",&body);
    list.act(Act::Key(Pressed::Down));
    assert_eq!(list.act(Act::Key(Pressed::Enter)),vec![Do::Paste("Weekly".into())]);
    assert!(list.act(Act::Key(Pressed::Enter)).is_empty());
    let mut actions=Popup::new(Mode::Palette);
    actions.done(Done::Actions(Held::Text("Sample".into()),Actions::List(vec![
        Action{id:"shorten".into(),title:"Shorten".repeat(20),group:"AI".into(),needs_model:true},
    ])));
    let palette=html(actions.clone());
    crate::app::shared_sample::preview("action-picker",&palette);
    assert_eq!(actions.act(Act::Key(Pressed::Enter)),vec![Do::Run{id:"shorten".into(),text:"Sample".into()}]);
    assert!(actions.act(Act::Key(Pressed::Enter)).is_empty());
    assert!(body.contains("aria-label=\"Filter snippets\""));
    assert!(body.contains("border-l-2"));
    assert!(!palette.contains("sky-"));
}

fn run<T>(work: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(work)
}

/// Carries out `work` and everything it leads to, as the window does. True when the popup ended.
fn carry_out(popup: &mut Popup, work: Vec<Do>, data_dir: &Path) -> bool {
    let mut queue = work;
    while let Some(next) = queue.pop() {
        match run(perform(next, data_dir)) {
            Some(done) => queue.extend(popup.done(done)),
            None => return true,
        }
    }
    false
}

fn opened(mode: Mode, misa: &FakeMisa) -> Popup {
    let mut popup = Popup::new(mode);
    let work = popup.opened();
    assert!(!carry_out(&mut popup, work, &misa.data_dir()));
    popup
}

fn act(popup: &mut Popup, act: Act, misa: &FakeMisa) -> bool {
    let work = popup.act(act);
    carry_out(popup, work, &misa.data_dir())
}

/// A running Misa that holds `selected`, answers Ask through `runner`, and has two snippets.
fn misa(selected: Option<&'static str>, runner: &'static str, blocked: Option<&'static str>) -> FakeMisa {
    let misa = FakeMisa::running(Arc::new(move |method, route, body| match (method, route) {
        ("get", "/control/state") => {
            (200, json!({ "paused": false, "settings": settings_json(1), "ask": { "runner": runner, "blocked": blocked } }).to_string())
        }
        ("get", "/control/selection") => (200, json!({ "text": selected }).to_string()),
        ("get", "/control/snippets") => (
            200,
            json!({ "snippets": [
                { "name": "Address", "text": "1 Main St" },
                { "name": "Sign-off", "text": "Thanks" },
                { "name": "Zoom", "text": "main room link" },
            ] })
            .to_string(),
        ),
        ("post", "/control/snippets/paste") => (200, "{}".to_string()),
        ("get", "/control/writing/actions") => (
            200,
            json!({ "actions": [
                { "id": "rephrase", "title": "Rephrase", "group": "Rewrite", "needs_model": true },
                { "id": "case_upper", "title": "UPPERCASE", "group": "Case", "needs_model": false },
                { "id": "count", "title": "Count words", "group": "Tools", "needs_model": false },
                { "id": "custom:shout", "title": "Shout it", "group": "Yours", "needs_model": true },
            ] })
            .to_string(),
        ),
        ("post", "/control/writing/run") => match body["id"].as_str() {
            Some("count") => (200, json!({ "kind": "show", "text": "2 words, 10 characters", "pasting": false }).to_string()),
            Some("rephrase") => (500, json!({ "error": "No model is chosen for actions on selected text." }).to_string()),
            _ => (200, json!({ "kind": "replace", "text": "MILK, EGGS", "pasting": true }).to_string()),
        },
        ("post", "/control/ask") => (200, json!({ "answer": "It is a **list**.", "data": [] }).to_string()),
        ("get", route) if route.starts_with("/search?") => {
            let item = |frame: i64| json!({ "type": "OCR", "content": { "frame_id": frame, "app_name": format!("App {frame}"), "text": "the passage", "timestamp": "2026-01-05T08:00:00Z" } });
            (200, json!({ "data": (1..=8).map(item).collect::<Vec<_>>() }).to_string())
        }
        _ => (404, "{}".to_string()),
    }));
    // A search goes through the token agents use.
    std::fs::write(misa.data_dir().join("token"), "agent\n").unwrap();
    misa
}

fn changes(misa: &FakeMisa) -> Vec<(String, Value)> {
    misa.all_sent().into_iter().filter(|(method, ..)| method == "post").map(|(_, route, body)| (route, body)).collect()
}

fn selection(popup: &Popup) -> &Selection {
    let Popup::Selection(popup) = popup else { panic!("not the selected-text popup") };
    popup
}

fn palette(popup: &Popup) -> &Palette {
    let Popup::Palette(popup) = popup else { panic!("not the action list") };
    popup
}

fn snippets(popup: &Popup) -> &Snippets {
    let Popup::Snippets(popup) = popup else { panic!("not the snippets popup") };
    popup
}

#[test]
fn a_question_carries_at_most_the_start_of_a_long_selection_and_says_so() {
    let long = "é".repeat(ASKED_TEXT + 10);
    let asked = ask_question(&long, "what is this?");
    assert!(asked.starts_with("what is this?\n"));
    assert!(asked.contains(&format!("only its first {ASKED_TEXT} characters")));
    assert_eq!(asked.matches('é').count(), ASKED_TEXT);
    let short = ask_question("  hello  ", "  ");
    assert!(short.starts_with("Summarise this text"));
    assert!(short.contains("\"\"\"\nhello\n\"\"\""));
    assert!(!short.contains("only its first"));
}

#[test]
fn a_search_uses_the_start_of_the_selection_on_one_line() {
    assert_eq!(search_words("  one\n two\tthree "), "one two three");
    let long = "word ".repeat(100);
    assert!(search_words(&long).chars().count() <= SEARCHED_TEXT);
}

#[test]
fn snippets_match_by_name_or_text_ignoring_case() {
    let list = [snippet("Address", "1 Main St"), snippet("Sign-off", "Thanks, M"), snippet("Zoom", "main room link")];
    assert_eq!(matching(&list, ""), [0, 1, 2]);
    assert_eq!(matching(&list, "MAIN"), [0, 2]);
    assert_eq!(matching(&list, "sign"), [1]);
    assert!(matching(&list, "nothing").is_empty());
}

#[test]
fn moving_stops_at_either_end() {
    assert_eq!(moved(0, 3, -1), 0);
    assert_eq!(moved(0, 3, 1), 1);
    assert_eq!(moved(2, 3, 1), 2);
    assert_eq!(moved(5, 0, 1), 0);
}

#[test]
fn only_the_three_popups_are_known() {
    assert_eq!(Mode::from_argument("selection"), Some(Mode::Selection));
    assert_eq!(Mode::from_argument("snippets"), Some(Mode::Snippets));
    assert_eq!(Mode::from_argument("palette"), Some(Mode::Palette));
    assert_eq!(Mode::from_argument("notes"), None);
}

#[test]
fn the_selected_text_popup_shows_the_text_misa_held_with_its_two_actions() {
    let misa = misa(Some("the quarterly plan"), "ollama", None);
    let popup = opened(Mode::Selection, &misa);
    assert_eq!(selection(&popup).held, Held::Text("the quarterly plan".into()));
    let shown = html(popup);
    assert!(shown.contains("the quarterly plan"), "{shown}");
    assert!(shown.contains("Ask about the selected text, or leave empty to summarise"), "{shown}");
    assert!(shown.contains(">Ask<") && shown.contains(">Search Misa<"), "{shown}");
}

#[test]
fn a_long_selection_shows_only_its_start() {
    let mut popup = Popup::new(Mode::Selection);
    popup.done(Done::Selection(Held::Text("a".repeat(PREVIEW + 50)), None));
    let shown = html(popup);
    assert!(shown.contains(&format!("{}...<", "a".repeat(PREVIEW))), "{shown}");
    assert!(!shown.contains(&"a".repeat(PREVIEW + 1)));
}

#[test]
fn each_popup_says_so_when_misa_is_not_running_or_holds_nothing() {
    let stopped = FakeMisa::stopped();
    for mode in [Mode::Selection, Mode::Snippets, Mode::Palette] {
        let shown = html(opened(mode, &stopped));
        assert!(shown.contains("Misa isn&#39;t running. Start Misa, then press the shortcut again."), "{shown}");
        assert!(!shown.contains("<input"), "{shown}");
    }
    let nothing = html(opened(Mode::Selection, &misa(None, "ollama", None)));
    assert!(nothing.contains("No text was selected. Select text in any app, then press the shortcut again."), "{nothing}");
    assert!(html(Popup::new(Mode::Selection)).contains("Reading the selected text"));
    assert!(html(Popup::new(Mode::Snippets)).contains("Reading snippets"));
    assert!(html(Popup::new(Mode::Palette)).contains("Reading the actions"));
}

#[test]
fn ask_with_a_runner_on_this_mac_sends_the_question_and_shows_the_answer() {
    let misa = misa(Some("milk, eggs"), "ollama", None);
    let mut popup = opened(Mode::Selection, &misa);
    popup.act(Act::Typed("what is this?".into()));
    let work = popup.act(Act::Key(Pressed::Enter));
    assert_eq!(selection(&popup).shown, Shown::Working("Asking..."));
    assert!(html(popup.clone()).contains("disabled=true"), "the buttons stay usable while asking");
    assert!(popup.act(Act::Ask).is_empty() && popup.act(Act::Search).is_empty(), "a second request was sent while asking");
    carry_out(&mut popup, work, &misa.data_dir());
    let sent = changes(&misa);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].0, "/control/ask");
    assert_eq!(sent[0].1, json!({ "question": ask_question("milk, eggs", "what is this?"), "runner": "ollama" }));
    assert_eq!(selection(&popup).shown, Shown::Answer("It is a **list**.".into()));
    let shown = html(popup);
    assert!(shown.contains("font-semibold") && !shown.contains("**"), "the answer is not drawn as Markdown: {shown}");
}

#[test]
fn ask_with_a_cloud_runner_asks_first_once_for_each_popup() {
    let misa = misa(Some("milk, eggs"), "claude", None);
    let mut popup = opened(Mode::Selection, &misa);
    act(&mut popup, Act::Ask, &misa);
    let shown = html(popup.clone());
    assert!(shown.contains("This sends your question and the unredacted selected text to Anthropic. Send?"), "{shown}");
    act(&mut popup, Act::Key(Pressed::Enter), &misa);
    act(&mut popup, Act::Search, &misa);
    let first=selection(&popup).review_id;
    act(&mut popup, Act::Cancel(first), &misa);
    assert!(changes(&misa).is_empty(), "the text left before the reader said yes");
    assert_eq!(selection(&popup).asking_to_send, None);

    act(&mut popup, Act::Send(first), &misa);
    assert!(changes(&misa).is_empty(), "a yes with no question open sent the text");
    act(&mut popup, Act::Ask, &misa);
    let current=selection(&popup).review_id;
    act(&mut popup, Act::Send(current), &misa);
    assert_eq!(changes(&misa).len(), 1);
    assert_eq!(selection(&popup).shown, Shown::Answer("It is a **list**.".into()));

    act(&mut popup, Act::Ask, &misa);
    assert_eq!(changes(&misa).len(), 1, "the reader was asked twice in one popup");
    let again = opened(Mode::Selection, &misa);
    let mut again = again;
    act(&mut again, Act::Ask, &misa);
    assert!(selection(&again).asking_to_send.is_some(), "a new popup did not ask again");
}

#[test]
fn the_question_before_sending_replaces_an_earlier_failure() {
    let misa = misa(Some("milk"), "claude", None);
    let mut popup = opened(Mode::Selection, &misa);
    popup.done(Done::Searched(Err("no route".into())));
    assert!(matches!(selection(&popup).shown, Shown::Failed(_)));
    act(&mut popup, Act::Ask, &misa);
    assert!(selection(&popup).asking_to_send.is_some());
    assert_eq!(selection(&popup).shown, Shown::Nothing, "a failure that is over still shows under the question");
}

#[test]
fn ask_says_why_when_misa_would_refuse() {
    let blocked = misa(Some("milk"), "ollama", Some("Ollama isn't running."));
    let mut popup = opened(Mode::Selection, &blocked);
    act(&mut popup, Act::Ask, &blocked);
    assert_eq!(selection(&popup).shown, Shown::Failed("Ollama isn't running.".into()));
    assert!(changes(&blocked).is_empty());

    let mut popup = Popup::new(Mode::Selection);
    popup.done(Done::Selection(Held::Text("milk".into()), None));
    assert!(popup.act(Act::Ask).is_empty());
    assert_eq!(selection(&popup).shown, Shown::Failed(STOPPED.into()));
}

#[test]
fn search_looks_for_the_start_of_the_text_and_shows_five_places() {
    let misa = misa(Some("  the plan\n for Q3 "), "ollama", None);
    let mut popup = opened(Mode::Selection, &misa);
    misa.all_sent();
    act(&mut popup, Act::Search, &misa);
    let asked = misa.all_sent();
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert!(asked[0].1.starts_with("/search?q=the+plan+for+q3&"), "{}", asked[0].1);
    let Shown::Found(found) = &selection(&popup).shown else { panic!("{:?}", selection(&popup).shown) };
    assert_eq!(found.len(), SEARCH_RESULTS);
    let shown = html(popup.clone());
    assert!(shown.contains("App 1") && shown.contains("the passage") && !shown.contains("App 6"), "{shown}");

    popup.done(Done::Searched(Ok(Some(Vec::new()))));
    assert!(html(popup.clone()).contains("Misa found nothing like this text in your recordings."));
    popup.done(Done::Searched(Err("timed out".into())));
    assert!(html(popup).contains("Search failed: timed out"));
}

#[test]
fn the_snippet_popup_filters_moves_and_pastes_the_picked_snippet_once() {
    let misa = misa(None, "ollama", None);
    let mut popup = opened(Mode::Snippets, &misa);
    assert_eq!(snippets(&popup).rows().len(), 3);
    act(&mut popup, Act::Key(Pressed::Down), &misa);
    act(&mut popup, Act::Key(Pressed::Down), &misa);
    act(&mut popup, Act::Key(Pressed::Down), &misa);
    assert_eq!(snippets(&popup).picked, 2);
    act(&mut popup, Act::Typed("main".into()), &misa);
    assert_eq!(snippets(&popup).picked, 0, "typing kept the old pick");
    act(&mut popup, Act::Key(Pressed::Down), &misa);
    let shown = html(popup.clone());
    assert!(!shown.contains("Sign-off"), "{shown}");
    let picked = shown.split("<button").find(|row| row.contains("aria-selected=true")).expect("no picked row");
    assert!(picked.contains("Zoom") && picked.contains("main room link"), "{picked}");

    let work = popup.act(Act::Key(Pressed::Enter));
    assert_eq!(work, [Do::Paste("Zoom".into())]);
    assert!(popup.act(Act::Key(Pressed::Enter)).is_empty() && popup.act(Act::Paste(0)).is_empty(), "a second paste was sent");
    assert!(carry_out(&mut popup, work, &misa.data_dir()), "the popup stayed open after the paste");
    assert_eq!(changes(&misa), [("/control/snippets/paste".to_string(), json!({ "name": "Zoom" }))]);
}

#[test]
fn a_click_pastes_that_row_and_a_failed_paste_can_be_tried_again() {
    let refusing = FakeMisa::running(Arc::new(|method, route, _| match (method, route) {
        ("get", "/control/snippets") => (200, json!({ "snippets": [{ "name": "Address", "text": "1 Main St" }, { "name": "Zoom", "text": "link" }] }).to_string()),
        ("post", "/control/snippets/paste") => (409, json!({ "error": "Allow Accessibility for Misa first." }).to_string()),
        _ => (404, "{}".to_string()),
    }));
    let mut popup = opened(Mode::Snippets, &refusing);
    assert!(!act(&mut popup, Act::Paste(1), &refusing), "the popup ended though nothing was pasted");
    assert_eq!(changes(&refusing), [("/control/snippets/paste".to_string(), json!({ "name": "Zoom" }))]);
    let shown = html(popup.clone());
    assert!(shown.contains("Could not paste: Allow Accessibility for Misa first."), "{shown}");
    assert_eq!(popup.act(Act::Paste(0)), [Do::Paste("Address".into())]);
    assert!(popup.act(Act::Paste(9)).is_empty());
}

#[test]
fn the_snippet_popup_says_when_there_is_nothing_to_pick() {
    let mut popup = Popup::new(Mode::Snippets);
    popup.done(Done::Snippets(Listed::List(Vec::new())));
    assert!(html(popup.clone()).contains("No snippets yet. Add them in Misa&#39;s Settings, under Snippets."));
    assert!(popup.act(Act::Key(Pressed::Enter)).is_empty());
    popup.done(Done::Snippets(Listed::List(vec![snippet("Address", "1 Main St")])));
    popup.act(Act::Typed("zzz".into()));
    assert!(html(popup.clone()).contains("No snippet matches."));
    assert!(popup.act(Act::Key(Pressed::Enter)).is_empty());
    popup.done(Done::Snippets(Listed::Failed("bad answer".into())));
    assert!(html(popup).contains("Could not read the snippets: bad answer"));
}

#[test]
fn escape_ends_either_popup() {
    for mode in [Mode::Selection, Mode::Snippets, Mode::Palette] {
        assert_eq!(Popup::new(mode).act(Act::Key(Pressed::Escape)), [Do::Quit]);
    }
    assert_eq!(run(perform(Do::Quit, Path::new("/nowhere"))), None);
}

#[test]
fn the_action_palette_has_one_search_header_and_a_short_selection_preview() {
    let misa = misa(Some("milk, eggs"), "ollama", None);
    let shown = html(opened(Mode::Palette, &misa));
    assert!(shown.contains(r#"aria-label="Find an action""#));
    assert!(shown.contains(r#"title="Close (Esc)""#));
    assert!(shown.find("id=\"filter\"").unwrap() < shown.find("milk, eggs").unwrap());
    assert!(!shown.contains(">Rewrite<"));
    assert!(shown.contains("Uppercase") || shown.contains("UPPERCASE"));
}

#[test]
fn the_action_list_filters_by_loose_match_and_moves_with_the_arrow_keys() {
    let misa = misa(Some("milk, eggs"), "ollama", None);
    let mut popup = opened(Mode::Palette, &misa);
    let titles = |popup: &Popup| palette(popup).rows().into_iter().map(|action| action.title.clone()).collect::<Vec<_>>();
    assert_eq!(palette(&popup).held, Held::Text("milk, eggs".into()));
    assert_eq!(titles(&popup), ["Rephrase", "UPPERCASE", "Count words", "Shout it"]);
    let shown = html(popup.clone());
    assert!(shown.contains("milk, eggs") && shown.contains(r#"id="filter""#), "{shown}");
    assert_eq!(shown.matches(r#"role="option""#).count(), 4);
    assert_eq!(shown.matches(r#"aria-selected=true"#).count(), 1);
    popup.act(Act::Key(Pressed::Down));
    popup.act(Act::Key(Pressed::Down));
    assert_eq!(palette(&popup).picked, 2);
    popup.act(Act::Key(Pressed::Up));
    assert_eq!(palette(&popup).picked, 1);
    // Letters in order are enough, and a new filter picks the first row again.
    popup.act(Act::Typed("cnt".into()));
    assert_eq!((titles(&popup), palette(&popup).picked), (vec!["Count words".to_string()], 0));
    popup.act(Act::Typed("zzzz".into()));
    assert!(html(popup.clone()).contains("No action matches."));
    assert!(popup.act(Act::Key(Pressed::Enter)).is_empty(), "nothing is picked");
}

#[test]
fn a_replacing_action_is_run_on_the_held_text_with_paste_and_ends_the_popup() {
    let misa = misa(Some("milk, eggs"), "ollama", None);
    let mut popup = opened(Mode::Palette, &misa);
    popup.act(Act::Typed("upper".into()));
    let work = popup.act(Act::Key(Pressed::Enter));
    assert_eq!(work, [Do::Run { id: "case_upper".into(), text: "milk, eggs".into() }]);
    assert!(palette(&popup).running);
    assert!(popup.act(Act::Key(Pressed::Enter)).is_empty() && popup.act(Act::Run(0)).is_empty(), "a second run was sent");
    assert!(carry_out(&mut popup, work, &misa.data_dir()), "the popup stays open over the app Misa pastes into");
    assert_eq!(changes(&misa), [("/control/writing/run".to_string(), json!({ "id": "case_upper", "text": "milk, eggs", "paste": true }))]);
    // An action with nothing to show ends the popup too.
    let mut popup = opened(Mode::Palette, &misa);
    assert_eq!(popup.done(Done::Ran(Ok(recorder::Ran { kind: recorder::RanKind::Done, text: String::new(), pasting: false }))), [Do::Quit]);
}

#[test]
fn an_action_that_answers_shows_its_text_and_a_failed_one_says_why() {
    let misa = misa(Some("milk, eggs"), "ollama", None);
    let mut popup = opened(Mode::Palette, &misa);
    assert!(!act(&mut popup, Act::Run(2), &misa), "the popup ended before the answer was read");
    assert_eq!(palette(&popup).result.as_deref(), Some("2 words, 10 characters"));
    let shown = html(popup.clone());
    assert!(shown.contains("2 words, 10 characters") && !shown.contains(r#"role="option""#), "{shown}");
    // Typing goes back to the list.
    popup.act(Act::Typed("re".into()));
    assert_eq!(palette(&popup).result, None);
    assert!(!act(&mut popup, Act::Key(Pressed::Enter), &misa));
    assert_eq!(palette(&popup).failed.as_deref(), Some("The action did not run: No model is chosen for actions on selected text."));
    assert!(!palette(&popup).running, "a failed action could not be tried again");
    let shown = html(popup);
    assert!(shown.contains("No model is chosen for actions on selected text.") && shown.contains(r#"role="alert""#), "{shown}");
}

#[test]
fn without_selected_text_the_actions_are_listed_but_say_what_they_need() {
    let misa = misa(None, "ollama", None);
    let mut popup = opened(Mode::Palette, &misa);
    assert_eq!(palette(&popup).held, Held::Nothing);
    let shown = html(popup.clone());
    assert_eq!(shown.matches(r#"role="option""#).count(), 4);
    assert!(shown.contains("These actions need selected text. Select text in any app, then press the shortcut again."), "{shown}");
    assert!(popup.act(Act::Key(Pressed::Enter)).is_empty() && popup.act(Act::Run(1)).is_empty());
    assert!(changes(&misa).is_empty());
}
