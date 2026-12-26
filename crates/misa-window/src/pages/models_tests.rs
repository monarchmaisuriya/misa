use super::*;
use crate::fake_misa::FakeMisa;
use std::sync::Arc;

fn models_json() -> Value {
    json!({
        "jobs": [
            { "job": "notes", "runner": "ollama", "model": "gemma4:12b", "chosen_runner": null, "chosen_model": null, "runner_from_job_file": true },
            { "job": "ask", "runner": "codex", "model": "gpt-5", "chosen_runner": "codex", "chosen_model": "gpt-5", "runner_from_job_file": false },
            { "job": "chat", "runner": "claude", "model": null, "chosen_runner": null, "chosen_model": null, "runner_from_job_file": false },
        ],
        "runners": ["ollama", "claude", "codex", "opencode"],
        "speech_engine": "whisper-large-v3-turbo",
        "speech_engines": ["whisper-large-v3-turbo", "parakeet"],
        "meaning_model": "granite-embedding",
        "speech_on_mac": ["whisper-large-v3-turbo"],
        "suggested_speech": "parakeet",
        "ollama_models": ["gemma4:12b", "llama3.3"],
    })
}

fn state() -> ModelsState {
    serde_json::from_value(models_json()).unwrap()
}

/// The page as it is after reading a running Misa.
fn live() -> Models {
    let mut models = Models::default();
    models.read(Ok(Some(state())));
    models
}

fn html(models: Models) -> String {
    #[component]
    fn Shown(models: Models) -> Element {
        rsx! { ModelsView { models, on: |_| {} } }
    }
    let mut dom = VirtualDom::new_with_props(Shown, ShownProps { models });
    dom.rebuild_in_place();
    crate::page::keep_sample(dioxus_ssr::render(&dom))
}

fn run<T>(work: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(work)
}

fn sent(send: Option<Send>) -> (&'static str, Value) {
    let send = send.expect("a change should be sent");
    (send.route, send.body)
}

#[test]
fn speech_choices_say_which_are_on_this_mac_and_which_is_suggested() {
    let labels: Vec<_> = picks(&state()).into_iter().filter(|pick| pick.row == "speech").map(|pick| pick.label).collect();
    assert_eq!(labels, ["whisper-large-v3-turbo (on this Mac)", "parakeet (suggested)"]);
}

#[test]
fn a_job_running_on_ollama_offers_its_pulled_models_with_the_one_in_use_pressed_in() {
    // Notes run on Ollama through Settings, with the model from job.md: no choice is saved in models.toml.
    let ollama: Vec<_> = picks(&state()).into_iter().filter(|pick| pick.id.contains(":ollama:")).collect();
    let ids: Vec<_> = ollama.iter().map(|pick| pick.id.as_str()).collect();
    assert_eq!(ids, ["notes:ollama:gemma4:12b", "notes:ollama:llama3.3"]);
    assert_eq!(ollama[1].body, json!({ "job": "notes", "runner": "ollama", "model": "llama3.3" }));
    assert_eq!(ollama.iter().map(|pick| pick.picked).collect::<Vec<_>>(), [true, false]);
    assert!(ollama.iter().all(|pick| pick.route == "models"));

    let page = html(live());
    assert!(page.contains(r#"aria-label="Notes, call summaries and memory Ollama model""#));
    assert!(!page.contains(r#"aria-label="Chat Ollama model""#));
    assert!(!page.contains("Ollama needs a model"));
}

#[test]
fn ollama_without_a_model_is_said_on_the_row_and_one_press_fixes_it() {
    let mut state = state();
    state.jobs[0].model = None;
    state.jobs[0].runner_from_job_file = false;
    assert_eq!(uses(&state.jobs[0]), "Uses Ollama, no model chosen.");
    let mut models = Models::default();
    models.read(Ok(Some(state.clone())));
    let page = html(models.clone());
    assert_eq!(page.matches("Ollama needs a model. Pick one below or type its name.").count(), 1);
    assert_eq!(
        sent(models.act(Act::Press("notes:ollama:llama3.3".into()))),
        ("models", json!({ "job": "notes", "runner": "ollama", "model": "llama3.3" }))
    );
    // With Ollama not answering there is no list, and the page says to type the name.
    state.ollama_models.clear();
    models.read(Ok(Some(state)));
    let page = html(models.clone());
    assert!(page.contains("answering, so its models can"));
    models.act(Act::Type("notes", "gemma4:12b".into()));
    assert_eq!(sent(models.act(Act::Save("notes"))), ("models", json!({ "job": "notes", "runner": "ollama", "model": "gemma4:12b" })));
}

#[test]
fn the_notes_row_sets_the_notes_runner_that_settings_sets() {
    let mut models = live();
    assert_eq!(
        sent(models.act(Act::Press("notes:runner:opencode".into()))),
        ("settings", json!({ "kind": "notes_runner", "value": "opencode" }))
    );
    assert_eq!(sent(models.act(Act::Press("notes:runner:none".into()))), ("settings", json!({ "kind": "notes_runner", "value": "none" })));
    assert_eq!(models.act(Act::Press("notes:runner:ollama".into())), None, "the runner in use sends nothing");
    assert_eq!(models.act(Act::Press("notes:runner:default".into())), None, "notes have no Default");

    let mut off = state();
    off.jobs[0].runner = "none".into();
    off.jobs[0].model = None;
    off.jobs[0].runner_from_job_file = false;
    assert_eq!(uses(&off.jobs[0]), "Off. Choose a program to switch it on.");
    models.read(Ok(Some(off)));
    models.act(Act::Type("notes", "gemma4:12b".into()));
    assert_eq!(models.act(Act::Save("notes")), None, "a model is not saved for a job that is off");
}

#[test]
fn an_older_misa_without_the_new_lists_still_reads() {
    let mut old = models_json();
    for key in ["speech_on_mac", "suggested_speech", "ollama_models"] {
        old.as_object_mut().unwrap().remove(key);
    }
    let live: ModelsState = serde_json::from_value(old).unwrap();
    let labels: Vec<_> = picks(&live).into_iter().filter(|pick| pick.row == "speech").map(|pick| pick.label).collect();
    assert_eq!(labels, ["whisper-large-v3-turbo", "parakeet"]);
}

#[test]
fn choosing_a_runner_sends_its_job_and_clears_the_model() {
    let mut models = live();
    for (id, body) in [
        ("ask:runner:claude", json!({ "job": "ask", "runner": "claude", "model": null })),
        ("ask:runner:default", json!({ "job": "ask", "runner": null, "model": null })),
    ] {
        assert_eq!(sent(models.act(Act::Press(id.into()))), ("models", body), "{id}");
    }
}

#[test]
fn the_runner_already_chosen_sends_nothing() {
    let mut models = live();
    assert_eq!(models.act(Act::Press("ask:runner:codex".into())), None);
    assert_eq!(models.act(Act::Press("chat:runner:default".into())), None);
    assert_eq!(models.act(Act::Press("speech:whisper-large-v3-turbo".into())), None);
    assert_eq!(models.act(Act::Press("ask:runner:nobody".into())), None);
}

#[test]
fn every_pick_drawn_can_be_pressed_by_its_id_and_the_one_in_force_is_pressed_in() {
    let models = live();
    let page = html(models.clone());
    let all = picks(models.live().unwrap());
    assert_eq!(page.matches("data-pick=").count(), all.len());
    for pick in all {
        let tag = page.split(&format!(r#"data-pick="{}""#, pick.id)).nth(1).unwrap_or_else(|| panic!("{} is not drawn", pick.id));
        let tag = tag.split('>').next().unwrap();
        assert!(tag.contains(&format!(r#"aria-pressed="{}""#, pick.picked)), "{}: {tag}", pick.id);
    }
}

#[test]
fn each_field_shows_the_saved_model() {
    assert_eq!(live().typed, ["".to_string(), "gpt-5".to_string(), "".to_string(), "".to_string()]);
    assert!(html(live()).contains(r#"value="gpt-5""#));
}

#[test]
fn a_typed_model_is_saved_with_the_chosen_runner_and_an_empty_one_goes_back_to_the_default() {
    let mut models = live();
    // Leaving a field that still holds the saved model sends nothing.
    assert_eq!(models.act(Act::Save("ask")), None);
    assert_eq!(models.act(Act::Type("ask", " gpt-5.1 ".into())), None);
    assert_eq!(sent(models.act(Act::Save("ask"))), ("models", json!({ "job": "ask", "runner": "codex", "model": "gpt-5.1" })));
    models.act(Act::Type("ask", "".into()));
    assert_eq!(sent(models.act(Act::Save("ask"))), ("models", json!({ "job": "ask", "runner": "codex", "model": null })));
}

#[test]
fn a_read_after_a_save_keeps_a_model_still_being_typed() {
    let mut models = live();
    models.act(Act::Type("chat", "llama3.3".into()));
    let mut saved = state();
    saved.jobs[1].chosen_model = Some("gpt-5.1".into());
    models.read(Ok(Some(saved)));
    assert_eq!(models.typed, ["".to_string(), "gpt-5.1".to_string(), "llama3.3".to_string(), "".to_string()]);
}

#[test]
fn a_model_typed_for_a_job_on_default_is_saved_with_the_runner_it_uses_now() {
    let mut models = live();
    // Nothing typed and nothing saved: there is nothing to change.
    assert_eq!(models.act(Act::Save("chat")), None);
    models.act(Act::Type("chat", "sonnet".into()));
    assert_eq!(sent(models.act(Act::Save("chat"))), ("models", json!({ "job": "chat", "runner": "claude", "model": "sonnet" })));
    // Every field can be used with no button to press, and each empty field shows what is in use.
    let page = html(models);
    assert!(!page.contains("-model-save") && !page.contains(">Save<"), "a model saves when its field is left");
    for id in ["notes-model", "ask-model", "chat-model"] {
        let tag = page.split(&format!(r#"id="{id}""#)).nth(1).unwrap().split('>').next().unwrap().to_string();
        let before = page.split(&format!(r#"id="{id}""#)).next().unwrap().rsplit('<').next().unwrap().to_string();
        assert!(!format!("{before}{tag}").contains(" disabled=true"), "{id}");
    }
    assert!(page.contains(r#"placeholder="gemma4:12b""#), "the model from job.md shows as the one in use");
}

#[test]
fn a_model_saved_for_another_runner_is_not_shown_as_this_runner_s() {
    let mut state = state();
    state.jobs[0].chosen_runner = Some("claude".into());
    state.jobs[0].chosen_model = Some("sonnet".into());
    let mut models = Models::default();
    models.read(Ok(Some(state)));
    assert_eq!(models.typed[0], "");
}

#[test]
fn the_speech_engine_goes_to_its_own_route() {
    let mut models = live();
    assert_eq!(sent(models.act(Act::Press("speech:parakeet".into()))), ("models/speech", json!({ "engine": "parakeet" })));
}

#[test]
fn changes_reach_misas_routes_and_a_refusal_shows_misas_words_under_its_row() {
    let misa = FakeMisa::running(Arc::new(|_, _, body| {
        if body.to_string().contains("bad name") {
            (400, r#"{"error":"a model name has no spaces"}"#.to_string())
        } else {
            (200, r#"{"ok":true}"#.to_string())
        }
    }));
    let mut models = live();

    let send = models.act(Act::Press("speech:parakeet".into())).unwrap();
    let answer = run(recorder::change(&misa.data_dir(), send.route, send.body));
    assert_eq!(misa.sent(), ("post".into(), "/control/models/speech".into(), json!({ "engine": "parakeet" })));
    assert!(models.sent(send.row, answer), "an accepted change reads again");

    models.act(Act::Type("ask", "bad name".into()));
    let send = models.act(Act::Save("ask")).unwrap();
    let answer = run(recorder::change(&misa.data_dir(), send.route, send.body));
    assert_eq!(misa.sent(), ("post".into(), "/control/models".into(), json!({ "job": "ask", "runner": "codex", "model": "bad name" })));
    assert!(!models.sent(send.row, answer), "a refused change does not read again");
    assert_eq!(models.refused.get("ask").map(String::as_str), Some("a model name has no spaces"));
    assert_eq!(models.refused.len(), 1);
    assert_eq!(html(models.clone()).matches("a model name has no spaces").count(), 1);

    // The next successful read clears it and leaves the typed text alone.
    models.read(Ok(Some(state())));
    assert!(models.refused.is_empty());
    assert_eq!(models.typed[1], "bad name");
}

#[test]
fn a_runner_named_in_job_md_is_said_in_the_hint() {
    let live = state();
    assert!(uses(job_of(&live, "notes").unwrap()).contains("job.md names its runner"));
    assert_eq!(uses(job_of(&live, "ask").unwrap()), "Uses Codex, gpt-5.");
    assert_eq!(uses(job_of(&live, "chat").unwrap()), "Uses Claude, its default model.");
}

#[test]
fn without_misa_the_page_says_so_and_offers_nothing() {
    let mut models = Models::default();
    models.read(Ok(None));
    assert_eq!(models.shown, Shown::NotRunning);
    assert_eq!(models.act(Act::Press("ask:runner:claude".into())), None);
    assert_eq!(models.act(Act::Save("ask")), None);
    let page = html(models.clone());
    assert!(page.contains("Open Misa to see and change models."));
    assert!(!page.contains("data-pick="));

    models.read(Err(anyhow::anyhow!("the answer was not JSON")));
    assert!(html(models).contains("the answer was not JSON"));
    assert!(html(Models::default()).contains("Reading models"));
}

#[test]
fn draws_every_group_and_the_fixed_search_model() {
    let page = html(live());
    for title in ["Agent jobs", "Speech", "Search"] {
        assert_eq!(page.matches(&format!(r#"aria-label="{title}""#)).count(), 1, "{title}");
    }
    for label in ["Notes, call summaries and memory", "Ask", "Chat", "Speech to text", "Search by meaning"] {
        assert!(page.contains(&format!(">{label}<")), "{label}");
    }
    assert!(page.contains("granite-embedding"));
}

#[test]
fn the_selected_text_actions_job_has_its_own_row_once_misa_lists_it() {
    assert!(!html(live()).contains(">Actions on selected text<"), "a Misa without the job shows no row for it");
    let mut state = models_json();
    state["jobs"].as_array_mut().unwrap().push(json!(
        { "job": "writing", "runner": "claude", "model": null, "chosen_runner": null, "chosen_model": null, "runner_from_job_file": false }
    ));
    let mut models = Models::default();
    models.read(Ok(Some(serde_json::from_value(state).unwrap())));
    assert!(html(models.clone()).contains(">Actions on selected text<"));
    models.act(Act::Type("writing", "sonnet".into()));
    assert_eq!(sent(models.act(Act::Save("writing"))), ("models", json!({ "job": "writing", "runner": "claude", "model": "sonnet" })));
}

#[test]
fn catalog_explains_the_choice_and_keeps_a_rescan_visible() {
    let page = html(live());
    assert!(page.contains("Rescan"), "No rescan button in the speech catalog");
    assert!(page.contains("Multilingual"), "No language coverage");
    assert!(page.contains("On this Mac"), "No local model filter");
}

#[test]
fn actions_follow_current_download_state_and_reject_unavailable_choices() {
    let mut models = live();
    models.speech = Some(Ok(serde_json::from_value(json!({
        "active": "whisper-large-v3-turbo", "languages": ["hindi"], "microphone": true, "accessibility": true,
        "local": ["whisper-large-v3-turbo"], "transfers": {}
    })).unwrap()));
    assert!(models.act(Act::Download("unknown".into(), false)).is_none());
    assert!(models.act(Act::Download("whisper-large-v3-turbo".into(), false)).is_none());
    assert!(models.act(Act::Download("parakeet".into(), true)).is_none());
    assert_eq!(sent(models.act(Act::Download("parakeet".into(), false))), ("models/download", json!({"engine":"parakeet","cancel":false})));
    let page = html(models.clone());
    assert!(page.contains("Download parakeet"));
    assert!(page.contains("Hindi"));
    models.speech.as_mut().unwrap().as_mut().unwrap().transfers.insert("parakeet".into(), super::super::voice_setup::Transfer {
        active: true, cancelled: false, written: 50, total: 200, error: None,
    });
    assert!(models.act(Act::Download("parakeet".into(), false)).is_none());
    assert_eq!(sent(models.act(Act::Download("parakeet".into(), true))), ("models/download", json!({"engine":"parakeet","cancel":true})));
    let page = html(models);
    assert!(page.contains("Cancel parakeet"));
    assert!(page.contains("Downloading 25%"));
}

#[test]
fn delete_only_appears_for_a_managed_model_outside_both_selections() {
    let mut models = live();
    models.speech = Some(Ok(serde_json::from_value(json!({
        "active": "whisper-tiny", "languages": [], "microphone": true, "accessibility": true,
        "local": ["whisper-large-v3-turbo", "parakeet", "whisper-tiny"],
        "managed": ["whisper-large-v3-turbo", "whisper-tiny"], "transfers": {}
    })).unwrap()));
    assert!(models.act(Act::RemoveConfirmed("whisper-large-v3-turbo".into())).is_none());
    assert!(models.act(Act::RemoveConfirmed("whisper-tiny".into())).is_none());
    assert!(models.act(Act::RemoveConfirmed("parakeet".into())).is_none());
    assert!(!html(models.clone()).contains("Delete parakeet"));
    models.speech.as_mut().unwrap().as_mut().unwrap().managed.push("parakeet".into());
    assert!(html(models.clone()).contains("Delete parakeet"));
    assert_eq!(sent(models.act(Act::RemoveConfirmed("parakeet".into()))), ("models/remove", json!({"engine":"parakeet","confirmed":true})));
}

#[test]
fn ai_models_lists_every_dictation_engine_above_call_models() {
    fn catalog() -> Element {
        let folder = use_hook(|| Arc::new(tempfile::tempdir().unwrap()));
        use_context_provider(|| Start {
            data_dir: folder.path().to_owned(), section: None, readers: Default::default(),
        });
        rsx! { ModelsView { models: live(), on: |_| {} } }
    }
    let mut dom = VirtualDom::new(catalog);
    dom.rebuild_in_place();
    let page = crate::page::keep_sample(dioxus_ssr::render(&dom));
    let calls = page.find("Speech to text").unwrap();
    for (_, label) in crate::pages::dictation::ENGINES {
        assert!(page[..calls].contains(label), "{label}");
    }
    assert!(page.contains("Save dictation model"));
}
