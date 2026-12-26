use super::*;
use crate::fake_misa::FakeMisa;
use serde_json::{json, Value};
use std::sync::Arc;

const NOW: i64 = 1_800_000_000_000;

fn html(page: Plugins) -> String {
    #[component]
    fn Shown(page: Plugins) -> Element {
        rsx! { PluginsView { page, now: NOW, on: |_| {} } }
    }
    let mut dom = VirtualDom::new_with_props(Shown, ShownProps { page });
    dom.rebuild_in_place();
    crate::page::keep_sample(dioxus_ssr::render(&dom))
}

fn run<T>(work: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(work)
}

fn plugin(id: &str, state: &str) -> Value {
    json!({ "id": id, "name": capitalised(id), "version": "1.0.0", "kind": "built_in", "requires": [], "state": state, "error": null, "restarts_last_hour": 0 })
}

fn plugins_json() -> Value {
    let mut outside = plugin("word-count", "failed");
    outside["kind"] = json!("outside");
    outside["error"] = json!("out of fuel");
    outside["requires"] = json!(["search", "jobs"]);
    outside["restarts_last_hour"] = json!(3);
    json!({ "plugins": [plugin("control", "active"), plugin("notes", "disabled"), plugin("chat", "running"), outside] })
}

fn job(id: i64, kind: &str, state: &str, attempts: i64) -> Value {
    json!({ "id": id, "kind": kind, "state": state, "attempts": attempts, "max_attempts": 5, "last_error": if state == "failed" { json!("the runner timed out") } else { Value::Null }, "created_at_ms": NOW - 3 * 60_000 })
}

fn jobs_json() -> Value {
    json!({ "jobs": [job(7, "notes.daily", "failed", 5), job(8, "meaning-index", "queued", 0), job(9, "notes.daily", "succeeded", 1)] })
}

/// A running Misa. A POST whose route contains `refuse` is refused with Misa's own words.
fn recorder(refuse: &'static str) -> FakeMisa {
    FakeMisa::running(Arc::new(move |method, route, _| match (method, route) {
        ("get", "/control/plugins") => (200, plugins_json().to_string()),
        ("get", "/control/jobs") => (200, jobs_json().to_string()),
        ("get", "/control/jobs?state=failed") => (200, json!({ "jobs": [job(7, "notes.daily", "failed", 5)] }).to_string()),
        ("get", "/control/jobs?state=running") => (200, json!({ "jobs": [] }).to_string()),
        ("post", route) if !refuse.is_empty() && route.contains(refuse) => (409, json!({ "error": "That job already finished." }).to_string()),
        ("post", "/control/plugins/notes/enable") => (200, json!({ "ok": true, "after_restart": true }).to_string()),
        ("post", _) => (200, json!({ "ok": true }).to_string()),
        _ => (404, "{}".to_string()),
    }))
}

fn carry_out(page: &mut Plugins, work: Vec<Do>, misa: &FakeMisa) {
    let mut queue = work;
    while let Some(next) = queue.pop() {
        let done = run(perform(next, &misa.data_dir()));
        queue.extend(page.done(done));
    }
}

fn asked(misa: &FakeMisa) -> Vec<String> {
    misa.all_sent().into_iter().map(|(method, route, _)| format!("{method} {route}")).collect()
}

fn opened(misa: &FakeMisa) -> Plugins {
    let mut page = Plugins::default();
    let work = page.opened();
    carry_out(&mut page, work, misa);
    page
}

fn tag_with<'a>(page: &'a str, id: &str) -> &'a str {
    let at = page.find(&format!(r#"id="{id}""#)).unwrap_or_else(|| panic!("no {id} in {page}"));
    let start = page[..at].rfind('<').unwrap();
    &page[start..at + page[at..].find('>').unwrap()]
}

#[test]
fn lists_plugins_with_their_state_and_the_newest_jobs() {
    let misa = recorder("");
    assert!(html(Plugins::default()).contains("Reading plugins…"));
    let page = opened(&misa);
    assert_eq!(asked(&misa), ["get /control/plugins", "get /control/jobs"]);
    let Shown::Live { plugins, jobs } = &page.shown else { panic!("{:?}", page.shown) };
    assert_eq!(plugins.iter().map(state_words).collect::<Vec<_>>(), ["On", "Off", "On", "Failed"]);
    assert_eq!(jobs.iter().map(|job| job.id).collect::<Vec<_>>(), [7, 8, 9]);

    let shown = html(page);
    for words in [
        "On · Built in · v1.0.0",
        "Off · Built in · v1.0.0",
        "Failed · Outside, sandboxed · v1.0.0",
        "out of fuel",
        "May use: search, jobs",
        "Restarted 3 times in the last hour",
        "Its Notes page is hidden while it&#39;s off.",
        "Daily note",
        "Failed · tried 5 of 5 times · 3 min ago",
        "Queued · 3 min ago",
        "the runner timed out",
    ] {
        assert!(shown.contains(words), "no {words:?} in {shown}");
    }
    assert!(!shown.contains("Its Chat page is hidden"), "an on plugin hides nothing");
    assert!(tag_with(&shown, "plugin-notes").contains(r#"aria-checked="false""#) && tag_with(&shown, "plugin-chat").contains(r#"aria-checked="true""#));
}

#[test]
fn the_window_controls_plugin_shows_on_and_locked_and_sends_nothing() {
    let misa = recorder("");
    let mut page = opened(&misa);
    let Shown::Live { plugins, jobs } = &page.shown else { panic!() };
    let keys: Vec<String> = actions(plugins, jobs).iter().map(Action::key).collect();
    assert_eq!(keys, ["plugin-notes", "plugin-chat", "plugin-word-count", "job-7-retry", "job-8-cancel"]);
    let shown = html(page.clone());
    let locked = tag_with(&shown, "locked-control");
    assert!(locked.contains("disabled=true") && locked.contains(r#"aria-checked="true""#), "{locked}");
    assert!(!shown.contains(r#"id="plugin-control""#));
    assert!(page.act(Act::Press("plugin-control".into())).is_empty());
    assert!(page.act(Act::Press("locked-control".into())).is_empty());
}

#[test]
fn a_switch_sends_enable_for_an_off_plugin_and_disable_for_an_on_one() {
    let misa = recorder("");
    let mut page = opened(&misa);
    misa.all_sent();
    let work = page.act(Act::Press("plugin-notes".into()));
    assert_eq!(work, [Do::Send(Action::Switch { id: "notes".into(), on: true })]);
    assert!(page.act(Act::Press("plugin-notes".into())).is_empty(), "a second press waits for the first");
    assert!(tag_with(&html(page.clone()), "plugin-notes").contains("disabled=true"));
    carry_out(&mut page, work, &misa);
    assert_eq!(asked(&misa), ["post /control/plugins/notes/enable", "get /control/plugins", "get /control/jobs"], "the lists are read again after a change");
    assert!(page.after_restart.contains("notes"));
    assert!(html(page.clone()).contains("Takes effect when Misa restarts."));

    let work = page.act(Act::Press("plugin-chat".into()));
    carry_out(&mut page, work, &misa);
    assert_eq!(asked(&misa)[0], "post /control/plugins/chat/disable");
    assert!(!page.after_restart.contains("chat"));
    assert!(!tag_with(&html(page), "plugin-chat").contains("disabled=true"), "the switch works again once Misa answered");
}

#[test]
fn a_failed_job_offers_retry_a_queued_one_cancel_and_a_finished_one_nothing() {
    let misa = recorder("");
    let page = opened(&misa);
    let shown = html(page);
    assert!(tag_with(&shown, "job-7-retry").contains(r#"aria-label="Retry job 7""#));
    assert!(tag_with(&shown, "job-8-cancel").contains(r#"aria-label="Cancel job 8""#));
    assert!(!shown.contains(r#"id="job-9-"#));
}

#[test]
fn a_failed_chat_reply_offers_no_retry_here_because_its_chat_owns_it() {
    let job = |kind: &str, state: &str| serde_json::from_value::<Job>(job(3, kind, state, 1)).unwrap();
    assert_eq!(actions(&[], &[job(CHAT_TURN_KIND, "failed")]), []);
    assert_eq!(actions(&[], &[job(CHAT_TURN_KIND, "running")]), [Action::Job { id: 3, act: "cancel" }]);
    assert_eq!(actions(&[], &[job("notes", "cancelled")]), [Action::Job { id: 3, act: "retry" }]);
}

#[test]
fn retry_sends_the_job_and_a_refusal_shows_misas_words_on_its_row() {
    let misa = recorder("jobs/7");
    let mut page = opened(&misa);
    misa.all_sent();
    let work = page.act(Act::Press("job-7-retry".into()));
    carry_out(&mut page, work, &misa);
    assert_eq!(asked(&misa), ["post /control/jobs/7/retry"], "a refused change reads nothing again");
    assert_eq!(page.refused.get("job-7").map(String::as_str), Some("That job already finished."));
    let shown = html(page.clone());
    let at = shown.find(r#"id="refused-job-7""#).expect("the refusal shows on its row");
    let row = &shown[at..at + shown[at..].find("</p>").unwrap()];
    assert!(row.starts_with(r#"id="refused-job-7"><p role="alert""#) && row.contains("That job already finished."), "{row}");

    // Another row's change reloads the lists and leaves the refusal in place.
    let work = page.act(Act::Press("job-8-cancel".into()));
    carry_out(&mut page, work, &misa);
    assert_eq!(asked(&misa)[0], "post /control/jobs/8/cancel");
    assert!(page.refused.contains_key("job-7"));
    // Pressing the refused row again clears it, and a row that left the list loses it.
    page.act(Act::Press("job-7-retry".into()));
    assert!(page.refused.is_empty());
    page.refused.insert("job-99".into(), "gone".into());
    page.done(Done::Read(None, Ok(Some((Vec::new(), Vec::new())))));
    assert!(page.refused.is_empty());
}

#[test]
fn a_press_the_lists_no_longer_offer_sends_nothing() {
    let mut page = Plugins::default();
    assert!(page.act(Act::Press("job-7-retry".into())).is_empty(), "nothing is offered before the lists are read");
    page.done(Done::Read(None, Ok(Some((Vec::new(), vec![serde_json::from_value(job(7, "notes.daily", "queued", 0)).unwrap()])))));
    assert!(page.act(Act::Press("job-7-retry".into())).is_empty(), "a queued job has no retry");
    assert_eq!(page.act(Act::Press("job-7-cancel".into())), [Do::Send(Action::Job { id: 7, act: "cancel" })]);
}

#[test]
fn a_filter_asks_misa_for_only_those_jobs() {
    let misa = recorder("");
    let mut page = opened(&misa);
    misa.all_sent();
    assert!(page.act(Act::Filter(None)).is_empty(), "the filter already shown reads nothing");
    let work = page.act(Act::Filter(Some("failed")));
    carry_out(&mut page, work, &misa);
    assert_eq!(asked(&misa), ["get /control/plugins", "get /control/jobs?state=failed"]);
    let shown = html(page.clone());
    assert!(shown.contains(r#"data-filter="Failed" data-state="on" aria-pressed="true""#) && shown.contains(r#"data-filter="All" data-state="off" aria-pressed="false""#), "{shown}");
    assert!(shown.contains(r#"id="job-7-retry""#) && !shown.contains(r#"id="job-8-cancel""#));

    let work = page.act(Act::Filter(Some("running")));
    // A late answer for the filter shown before is dropped.
    page.done(Done::Read(Some("failed"), Ok(None)));
    assert!(matches!(page.shown, Shown::Live { .. }));
    carry_out(&mut page, work, &misa);
    assert!(html(page.clone()).contains("No running jobs."));
    page.filter = None;
    page.done(Done::Read(None, Ok(Some((Vec::new(), Vec::new())))));
    assert!(html(page).contains("No background jobs yet."));
}

#[test]
fn says_when_misa_is_not_running_or_cannot_be_read() {
    let misa = FakeMisa::stopped();
    let page = opened(&misa);
    assert_eq!(page.shown, Shown::NotRunning);
    let shown = html(page);
    assert!(shown.contains("Misa isn&#39;t running. Open Misa to see and change plugins.") && !shown.contains("role=\"switch\""), "{shown}");

    let mut page = Plugins::default();
    page.done(Done::Read(None, Err("Misa answered 500".into())));
    assert!(html(page).contains(r#"role="alert""#));
}

#[test]
fn an_off_plugin_names_the_page_it_hides() {
    assert_eq!(section_of("notes"), Some(Section::Notes));
    assert_eq!(section_of("chat"), Some(Section::Chat));
    assert_eq!(section_of("models"), Some(Section::Models));
    assert_eq!(section_of("meaning-index"), None);
}

#[test]
fn ages_and_names_read_in_words() {
    assert_eq!(ago(0, 30_000), "just now");
    assert_eq!(ago(0, 5 * 60_000), "5 min ago");
    assert_eq!(ago(0, 3 * 3_600_000), "3 h ago");
    assert_eq!(ago(0, 2 * 86_400_000), "2 days ago");
    assert_eq!(ago(10_000, 0), "just now", "a clock that went back shows no negative age");
    let year_2025 = 1_750_000_000_000;
    assert!(ago(year_2025, year_2025 + 30 * 86_400_000).ends_with("2025"), "an old job shows its date, not thousands of days");
    assert_eq!(job_name("notes.daily"), "Daily note");
    assert_eq!(job_name(CHAT_TURN_KIND), "Chat answer");
    assert_eq!(job_name("crash.test"), "Crash test");
    let mut odd: Plugin = serde_json::from_value(plugin("x", "not_started")).unwrap();
    assert_eq!(state_words(&odd), "Not started");
    odd.state = "winding_down".into();
    assert_eq!(state_words(&odd), "Winding down");
}

#[test]
fn job_retry_stays_local_to_one_row_until_the_reply() {
    let mut page = Plugins::default();
    let plugins = serde_json::from_value(plugins_json()["plugins"].clone()).unwrap();
    let jobs = serde_json::from_value(jobs_json()["jobs"].clone()).unwrap();
    page.done(Done::Read(None, Ok(Some((plugins, jobs)))));
    crate::pages::settings::tests::sample("plugins-live", &html(page.clone()));
    let retry = Act::Press("job-7-retry".into());
    let action = Action::Job { id: 7, act: "retry" };
    assert_eq!(page.act(retry.clone()), vec![Do::Send(action.clone())]);
    assert!(page.act(retry).is_empty());
    crate::pages::settings::tests::sample("plugins-busy", &html(page.clone()));
    page.done(Done::Sent(action, Err("That job already finished.".into())));
    let body = html(page.clone());
    assert!(body.contains("That job already finished."));
    crate::pages::settings::tests::sample("plugins-refused", &body);
    page.done(Done::Read(None, Ok(None)));
    assert!(page.act(Act::Press("job-7-retry".into())).is_empty());
    crate::pages::settings::tests::sample("plugins-offline", &html(page));
}

#[test]
fn plugins_shows_the_current_read_state() {
    for (name, shown, message) in [
        ("plugins-reading", Shown::Reading, "Reading plugins"),
        ("plugins-failed", Shown::Failed("Cannot read plugins".into()), "Cannot read plugins"),
        ("plugins-empty", Shown::Live { plugins: vec![], jobs: vec![] }, "No background jobs yet."),
    ] {
        let body = html(Plugins { shown, ..Plugins::default() });
        assert!(body.contains(message), "{name}");
        crate::pages::settings::tests::sample(name, &body);
    }
}
