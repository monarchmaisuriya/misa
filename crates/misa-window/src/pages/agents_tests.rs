use super::*;
use crate::fake_misa::FakeMisa;
use crate::pages::settings::tests::settings_json;
use serde_json::{json, Value};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Arc;

const LIST: &str = "claude    installed: /skills/claude/misa\ncodex     not installed: /skills/codex/misa\n";

fn html(agents: Agents) -> String {
    #[component]
    fn Shown(agents: Agents) -> Element {
        rsx! { AgentsView { agents, on: |_| {} } }
    }
    let mut dom = VirtualDom::new_with_props(Shown, ShownProps { agents });
    dom.rebuild_in_place();
    crate::page::keep_sample(dioxus_ssr::render(&dom))
}

fn run<T>(work: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(work)
}

/// A stand-in for `misa` that writes its arguments to `runs` and then runs `body`.
fn misa(folder: &Path, body: &str) -> PathBuf {
    let program = folder.join("misa");
    let runs = folder.join("runs");
    std::fs::write(&program, format!("#!/bin/sh\necho \"$@\" >> '{}'\n{body}\n", runs.display())).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    program
}

fn runs(folder: &Path) -> String {
    std::fs::read_to_string(folder.join("runs")).unwrap_or_default()
}

/// Carries out `work` and everything it leads to, as the page does. Copies are
/// kept instead of put on this Mac's clipboard.
fn carry_out(agents: &mut Agents, work: Vec<Do>, data_dir: &Path, misa: Option<&Path>) -> Vec<String> {
    let mut copied = Vec::new();
    let mut queue = work;
    while let Some(next) = queue.pop() {
        if let Do::Copy(text) = next {
            copied.push(text);
            continue;
        }
        let done = run(perform(next, data_dir, misa, 1_800_000_000_000));
        queue.extend(agents.done(done));
    }
    copied
}

fn reads_json() -> Value {
    json!({ "reads": [
        { "at": "2026-12-24T10:02:00Z", "caller": "codex", "tool": "search", "allowed": false, "query": "the billing page" },
        { "at": "2026-12-24T10:01:00Z", "caller": "chat", "tool": "timeline", "allowed": true, "query": "today" },
        { "at": "2026-12-24T10:00:00Z", "caller": "misa-window", "tool": "search", "allowed": true, "query": "standup" },
    ] })
}

fn state_json(runner: Option<&str>, agent_tools: Value) -> Value {
    let mut settings = settings_json(3131);
    settings["agent_tools"] = agent_tools;
    json!({
        "paused": false, "status": "Recording", "login_item": "on", "last_note_failure": null,
        "settings": settings,
        "ask": null,
        "chat": runner.map(|runner| json!({ "runner": runner, "blocked": null })),
    })
}

/// A running Misa with chat on `runner`, the three reads, and codex refused search.
fn recorder(runner: Option<&'static str>) -> FakeMisa {
    FakeMisa::running(Arc::new(move |method, route, _| {
        let reply = match (method, route) {
            ("get", "/control/state") => state_json(runner, json!({ "codex": ["search"] })),
            ("get", "/control/agent-reads?days=7") => reads_json(),
            ("get", "/control/skill-drafts") => json!({ "drafts": [{ "name": "file-expenses", "text": "---\nname: file-expenses\n---\nOpen the form." }] }),
            ("post", _) => json!({ "ok": true }),
            _ => return (404, "{}".to_string()),
        };
        (200, reply.to_string())
    }))
}

fn posts(misa: &FakeMisa) -> Vec<(String, Value)> {
    misa.all_sent().into_iter().filter(|(method, _, _)| method == "post").map(|(_, route, body)| (route, body)).collect()
}

#[test]
fn the_list_shows_each_agent_and_install_runs_for_every_agent() {
    let folder = tempfile::tempdir().unwrap();
    let misa = misa(folder.path(), &format!("printf '{}'", LIST.replace('\n', "\\n")));
    let mut agents = Agents::default();
    let work = agents.opened();
    assert_eq!(agents.list, Some(Run::Running));
    carry_out(&mut agents, work, folder.path(), Some(&misa));
    assert_eq!(runs(folder.path()), "install-skills --list\n");
    assert_eq!(agents.skills.iter().map(|skill| (skill.agent.as_str(), skill.state.as_str())).collect::<Vec<_>>(), [("claude", "installed"), ("codex", "not installed")]);
    let page = html(agents.clone());
    assert!(page.contains("Installed: /skills/claude/misa") && page.contains("Not installed: /skills/codex/misa"), "{page}");
    assert!(page.contains(r#"id="remove-claude""#) && !page.contains(r#"id="remove-codex""#), "only an installed skill can be removed");

    let work = agents.act(Act::Install);
    assert!(!html(agents.clone()).contains(r#"id="install""#), "Install hides while it runs");
    assert!(agents.act(Act::Install).is_empty(), "a second press starts nothing while the first runs");
    carry_out(&mut agents, work, folder.path(), Some(&misa));
    assert_eq!(runs(folder.path()), "install-skills --list\ninstall-skills\ninstall-skills --list\n", "the list is read again after the install");
    assert!(matches!(&agents.change, Some((what, Run::Finished(Outcome::Done { .. }))) if what == "Install"));
}

#[test]
fn remove_runs_for_one_agent_only_after_the_confirm() {
    let folder = tempfile::tempdir().unwrap();
    let misa = misa(folder.path(), "true");
    let mut agents = Agents::default();
    agents.done(Done::Listed(Outcome::Done { output: format!("increased a limit from 1 to 2 (hard limit: 3)\n{LIST}"), printed: LIST.into() }));

    assert!(agents.act(Act::Remove("claude".into())).is_empty(), "the first press only asks");
    assert_eq!(agents.asking_remove.as_deref(), Some("claude"));
    assert!(html(agents.clone()).contains("Remove the Misa skill from Claude?"));
    assert!(agents.act(Act::CancelRemove).is_empty());
    assert!(agents.change.is_none() && agents.asking_remove.is_none(), "Cancel ran a removal");

    agents.act(Act::Remove("claude".into()));
    let work = agents.act(Act::ConfirmRemove(agents.review_id));
    assert!(!html(agents.clone()).contains(r#"id="remove-claude""#), "Remove hides while it runs");
    carry_out(&mut agents, work, folder.path(), Some(&misa));
    assert_eq!(runs(folder.path()), "install-skills --remove --agent claude\ninstall-skills --list\n");
}

#[test]
fn the_token_stays_hidden_until_show_and_copy_gives_it_to_the_clipboard() {
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join("token"), "agent-token\n").unwrap();
    std::fs::write(folder.path().join("control-token"), "window-token\n").unwrap();
    let mut agents = Agents::default();
    assert!(agents.act(Act::CopyToken).is_empty(), "nothing to copy while hidden");
    assert!(!html(agents.clone()).contains("agent-token"));

    let work = agents.act(Act::ShowToken);
    carry_out(&mut agents, work, folder.path(), None);
    assert_eq!(agents.token.as_deref(), Some("agent-token"));
    let page = html(agents.clone());
    assert!(page.contains("agent-token") && !page.contains("window-token") && page.contains(r#"id="token-hide""#), "{page}");
    assert_eq!(agents.act(Act::CopyToken), [Do::Copy("agent-token".into())]);

    agents.done(Done::Changed("Install".into(), Outcome::Done { output: String::new(), printed: String::new() }));
    assert_eq!(agents.token.as_deref(), Some("agent-token"), "a change keeps the token shown");
    agents.opened();
    assert_eq!(agents.token, None, "the token stays shown after the page reopens");
    agents.act(Act::ShowToken);
    agents.done(Done::Token(Ok(Some("agent-token".into()))));
    agents.act(Act::HideToken);
    assert!(!html(agents.clone()).contains("agent-token"));

    agents.act(Act::ShowToken);
    agents.done(Done::Token(Ok(Some("agent-token".into()))));
    agents.left();
    assert!(!html(agents).contains("agent-token"), "a hidden page holds no token");
}

#[test]
fn a_missing_token_file_says_when_misa_writes_it() {
    let folder = tempfile::tempdir().unwrap();
    let mut agents = Agents::default();
    let work = agents.act(Act::ShowToken);
    carry_out(&mut agents, work, folder.path(), None);
    assert_eq!(agents.token, None);
    assert!(html(agents).contains("Misa writes the token the first time it starts."));
}

#[test]
fn a_failing_list_shows_its_last_lines() {
    let folder = tempfile::tempdir().unwrap();
    let misa = misa(folder.path(), "echo 'Error: could not find the home folder' >&2\nexit 2");
    let mut agents = Agents::default();
    carry_out(&mut agents, vec![Do::List], folder.path(), Some(&misa));
    assert!(matches!(&agents.list, Some(Run::Finished(Outcome::Failed { code: Some(2), .. }))));
    assert!(agents.skills.is_empty());
    let page = html(agents);
    assert!(page.contains("Error: could not find the home folder") && page.contains("exit code 2"), "{page}");
}

#[test]
fn a_draft_goes_to_a_cloud_runner_only_after_a_confirm_that_names_its_service() {
    let misa = recorder(Some("claude"));
    let mut agents = Agents::default();
    agents.act(Act::TypeName("  file-expenses ".into()));
    let work = agents.act(Act::Draft(60));
    assert_eq!(agents.draft_status, Some(DraftStatus::Sending));
    assert!(agents.act(Act::Draft(30)).is_empty(), "a second press starts nothing while the first is sent");
    assert!(html(agents.clone()).matches(" disabled=true").count() >= 3, "the range buttons are off while sending");
    carry_out(&mut agents, work, &misa.data_dir(), None);
    assert_eq!(agents.draft_ask.as_ref().map(|ask| ask.service), Some("Anthropic"));
    assert!(posts(&misa).is_empty(), "nothing is sent before the confirm");
    let page = html(agents.clone());
    assert!(page.contains("Send what Misa recorded in the last 60 minutes to Anthropic?") && page.contains("Send to Anthropic"), "{page}");

    let work = agents.act(Act::SendDraft(agents.draft_id));
    carry_out(&mut agents, work, &misa.data_dir(), None);
    let sent = posts(&misa);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].0, "/control/skill-draft");
    assert_eq!(sent[0].1, json!({ "name": "file-expenses", "from_ms": 1_800_000_000_000_i64 - 60 * 60 * 1000, "to_ms": 1_800_000_000_000_i64, "runner": "claude" }));
    assert_eq!(agents.draft_status, Some(DraftStatus::Queued("file-expenses".into())));
    assert_eq!(agents.draft_name, "", "the name field empties once the draft is queued");
}

#[test]
fn cancelling_the_cloud_ask_sends_nothing() {
    let misa = recorder(Some("codex"));
    let mut agents = Agents::default();
    agents.act(Act::TypeName("file-expenses".into()));
    let work = agents.act(Act::Draft(30));
    carry_out(&mut agents, work, &misa.data_dir(), None);
    assert_eq!(agents.draft_ask.as_ref().map(|ask| ask.service), Some("OpenAI"));
    assert!(agents.act(Act::CancelDraft(agents.draft_id)).is_empty());
    assert!(agents.act(Act::SendDraft(agents.draft_id)).is_empty(), "nothing is left to send after Cancel");
    assert!(posts(&misa).is_empty());
}

#[test]
fn a_draft_with_a_local_runner_is_sent_without_a_confirm() {
    let misa = recorder(Some("ollama"));
    let mut agents = Agents::default();
    agents.act(Act::TypeName("file-expenses".into()));
    let work = agents.act(Act::Draft(120));
    carry_out(&mut agents, work, &misa.data_dir(), None);
    let sent = posts(&misa);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].1["runner"], "ollama");
    assert_eq!(sent[0].1["to_ms"].as_i64().unwrap() - sent[0].1["from_ms"].as_i64().unwrap(), 120 * 60 * 1000);
    assert!(agents.draft_ask.is_none());
}

#[test]
fn a_draft_is_refused_in_words_when_it_cannot_start() {
    let mut agents = Agents::default();
    agents.act(Act::TypeName("   ".into()));
    assert!(agents.act(Act::Draft(30)).is_empty(), "an empty name asks Misa nothing");
    assert_eq!(agents.draft_status, Some(DraftStatus::Refused("Name the skill first, such as file-expenses.".into())));
    assert!(html(agents.clone()).contains(r#"id="draft-note""#));

    agents.act(Act::TypeName("file-expenses".into()));
    for (misa, words) in [(FakeMisa::stopped(), "Misa is not running."), (recorder(None), "This Misa has no chat runner to draft with.")] {
        let work = agents.act(Act::Draft(30));
        carry_out(&mut agents, work, &misa.data_dir(), None);
        assert_eq!(agents.draft_status, Some(DraftStatus::Refused(words.into())));
        assert_eq!(agents.draft_name, "file-expenses", "a refused draft keeps its name");
    }
    agents.act(Act::TypeName("x".into()));
    agents.act(Act::Draft(30));
    let blocked = Done::Runner { name: "x".into(), minutes: 30, read: Ok(Some(Some(AskState { runner: "claude".into(), blocked: Some("Claude is not signed in.".into()) }))) };
    assert!(agents.done(blocked).is_empty());
    assert_eq!(agents.draft_status, Some(DraftStatus::Refused("Claude is not signed in.".into())));
}

#[test]
fn saved_drafts_show_and_copy_gives_the_text_to_the_clipboard() {
    let misa = recorder(Some("ollama"));
    let mut agents = Agents::default();
    assert!(html(agents.clone()).contains("Reading saved drafts…"));
    carry_out(&mut agents, vec![Do::ReadDrafts], &misa.data_dir(), None);
    let page = html(agents.clone());
    assert!(page.contains("file-expenses") && page.contains(r#"id="draft-copy-0""#), "{page}");
    let work = agents.act(Act::CopyDraft(0));
    let copied = carry_out(&mut agents, work, &misa.data_dir(), None);
    assert_eq!(copied.len(), 1);
    assert!(copied[0].starts_with("---\nname: file-expenses\n"), "{}", copied[0]);
    assert!(agents.act(Act::CopyDraft(5)).is_empty());

    let stopped = FakeMisa::stopped();
    carry_out(&mut agents, vec![Do::ReadDrafts], &stopped.data_dir(), None);
    assert!(html(agents).contains("Misa is not running, so saved drafts can&#39;t be shown."));
}

#[test]
fn recent_reads_show_and_a_tool_switch_sends_the_change() {
    let misa = recorder(Some("ollama"));
    let mut agents = Agents::default();
    carry_out(&mut agents, vec![Do::ReadTrust], &misa.data_dir(), None);
    let Trust::Live { reads, refused } = agents.trust.clone() else { panic!("{:?}", agents.trust) };
    assert_eq!(reads.len(), 3);
    assert_eq!(limited_agents(&reads, &refused), ["chat", "codex"], "Misa's own readers are never limited, so they get no switches");
    assert_eq!(known_tools(&reads, &refused), ["search", "timeline", "get_note"]);
    assert!(!agents.may_use("codex", "search") && agents.may_use("codex", "timeline"));
    let page = html(agents.clone());
    assert_eq!(page.matches("data-read=").count(), 3);
    assert!(page.contains("refused") && page.contains("the billing page"), "{page}");
    assert!(page.contains(r#"id="tool-codex-search""#) && !page.contains(r#"id="tool-misa-window-search""#), "{page}");
    let codex_search = page.split(r#"id="tool-codex-search""#).nth(1).unwrap();
    assert!(codex_search[..codex_search.find('>').unwrap()].contains(r#"aria-checked="false""#), "a refused tool's switch is off");

    let work = agents.act(Act::Allow { agent: "codex".into(), tool: "search".into(), allowed: true });
    carry_out(&mut agents, work, &misa.data_dir(), None);
    let asked: Vec<(String, String, Value)> = misa.all_sent().into_iter().filter(|(_, route, _)| route != "/control/state").collect();
    let change = json!({ "kind": "agent_tool_allowed", "value": { "agent": "codex", "tool": "search", "allowed": true } });
    assert_eq!(asked[1..], [
        ("post".to_string(), "/control/settings".to_string(), change),
        ("get".to_string(), "/control/agent-reads?days=7".to_string(), Value::Null),
    ], "the switch is sent, then the log is read again");
}

#[test]
fn a_tool_named_only_in_the_log_or_the_refused_list_gets_a_switch() {
    let reads: Vec<AgentRead> = serde_json::from_value(json!([{ "at": "x", "caller": "codex", "tool": "open_page", "allowed": true, "query": "" }])).unwrap();
    let refused = BTreeMap::from([("cursor".to_string(), vec!["export".to_string()])]);
    assert_eq!(known_tools(&reads, &refused), ["search", "timeline", "get_note", "export", "open_page"]);
    assert_eq!(limited_agents(&reads, &refused), ["codex", "cursor"]);
}

#[test]
fn a_refused_tool_switch_says_why_and_the_read_log_says_when_it_cannot_be_read() {
    let mut agents = Agents::default();
    assert!(html(agents.clone()).contains("Reading the read log…"));
    assert_eq!(agents.done(Done::Allowed(Err("the agent is unknown".into()))), [Do::ReadTrust]);
    agents.done(Done::Trust(Ok(Some((Vec::new(), BTreeMap::new())))));
    let page = html(agents.clone());
    assert!(page.contains("Could not change the tool: the agent is unknown"), "{page}");
    assert!(page.contains("No agent reads yet.") && page.contains("Switches show for each agent after its first read."), "{page}");
    agents.act(Act::Allow { agent: "codex".into(), tool: "search".into(), allowed: false });
    assert_eq!(agents.trust_note, None, "the next switch clears the last refusal");

    let stopped = FakeMisa::stopped();
    carry_out(&mut agents, vec![Do::ReadTrust], &stopped.data_dir(), None);
    assert_eq!(agents.trust, Trust::NotRunning);
    let page = html(agents);
    assert!(page.contains("Misa is not running, so its read log can&#39;t be shown.") && !page.contains("Tools each agent may use"), "{page}");
}

#[test]
fn a_skill_line_is_read_only_in_the_shape_misa_prints() {
    assert_eq!(Skill::read("claude    installed: /a b/c"), Some(Skill { agent: "claude".into(), state: "installed".into(), path: "/a b/c".into() }));
    assert_eq!(Skill::read("Installing Misa's skill"), None);
    assert_eq!(Skill::read(""), None);
    assert_eq!(draft_stretch(30, 2_000_000), (200_000, 2_000_000));
}

#[test]
fn repeating_remove_cannot_confirm_a_skill_change() {
    let mut agents = Agents::default();
    agents.done(Done::Listed(Outcome::Done { output: LIST.into(), printed: LIST.into() }));
    for _ in 0..2 {
        assert!(agents.act(Act::Remove("claude".into())).is_empty(), "repeated trigger removed the skill");
    }
    assert!(agents.change.is_none());
    let id = agents.review_id;
    assert!(agents.act(Act::ConfirmRemove(id - 1)).is_empty());
    crate::pages::settings::tests::sample("agents-remove", &html(agents.clone()));
    let mut hidden = agents.clone();
    hidden.left();
    assert!(hidden.act(Act::ConfirmRemove(id)).is_empty());
    let mut uninstalled = agents.clone();
    uninstalled.skills.clear();
    assert!(uninstalled.act(Act::ConfirmRemove(id)).is_empty());
    let work = agents.act(Act::ConfirmRemove(id));
    assert!(matches!(work.as_slice(), [Do::Change { arguments, .. }] if arguments.as_slice() == ["install-skills", "--remove", "--agent", "claude"]));
    assert!(agents.act(Act::ConfirmRemove(id)).is_empty());
}

#[test]
fn leaving_invalidates_pending_agent_reads() {
    let mut agents = Agents::default();
    agents.act(Act::ShowToken);
    agents.act(Act::TypeName("first".into()));
    agents.act(Act::Draft(30));
    agents.left();
    agents.opened();
    agents.done(Done::Token(Ok(Some(String::new()))));
    agents.done(Done::Runner { name: "first".into(), minutes: 30, read: Ok(Some(Some(AskState { runner: "claude".into(), blocked: None }))) });
    assert!(agents.token.is_none() && agents.draft_ask.is_none(), "prior visit restored private state");
}

#[test]
fn changing_a_draft_expires_approval_and_keeps_new_edits() {
    let mut agents = Agents::default();
    agents.act(Act::TypeName("first".into()));
    agents.act(Act::Draft(30));
    agents.done(Done::Runner { name: "first".into(), minutes: 30, read: Ok(Some(Some(AskState { runner: "claude".into(), blocked: None }))) });
    assert!(agents.draft_ask.is_some());
    agents.act(Act::TypeName("second".into()));
    assert!(agents.act(Act::SendDraft(agents.draft_id)).is_empty(), "edited draft kept prior consent");
    agents.done(Done::Drafted("first".into(), Ok(())));
    assert_eq!(agents.draft_name, "second");
}

#[test]
fn identical_replacement_intents_reject_old_work_and_approval() {
    let mut agents = Agents::default();
    let first = agents.act(Act::ShowToken);
    let current = agents.intent(&first[0]);
    agents.left();
    agents.opened();
    agents.act(Act::ShowToken);
    assert!(!current(&agents));
    agents.act(Act::HideToken);

    let runner = || Done::Runner {
        name: "plan".into(), minutes: 30,
        read: Ok(Some(Some(AskState { runner: "claude".into(), blocked: None }))),
    };
    agents.act(Act::TypeName("plan".into()));
    let read = agents.act(Act::Draft(30));
    let first_read = agents.intent(&read[0]);
    agents.done(runner());
    let old = agents.draft_id;
    agents.act(Act::TypeName("other".into()));
    agents.act(Act::TypeName("plan".into()));
    agents.act(Act::Draft(30));
    assert!(!first_read(&agents));
    agents.done(runner());
    assert!(agents.act(Act::SendDraft(old)).is_empty());
    let id = agents.draft_id;
    let send = agents.act(Act::SendDraft(id));
    assert!(matches!(send.as_slice(), [Do::Draft(_)]));
    assert!(agents.act(Act::SendDraft(id)).is_empty());
    let active = agents.intent(&send[0]);
    assert!(active(&agents));
    agents.act(Act::TypeName("changed".into()));
    assert!(!active(&agents));
    agents.done(Done::Drafted("plan".into(), Ok(())));
    assert_eq!(agents.draft_name, "changed");
    assert!(html(agents).contains("for=\"draft-name\""));
}

#[test]
fn a_completed_skill_change_invalidates_lists_from_before_completion() {
    let mut agents = Agents::default();
    let installed = || Done::Listed(Outcome::Done { output: LIST.into(), printed: LIST.into() });
    agents.done(installed());
    agents.act(Act::Remove("claude".into()));
    assert_eq!(agents.act(Act::ConfirmRemove(agents.review_id)).len(), 1);
    agents.left();
    agents.opened();
    let earlier = agents.intent(&Do::List);
    agents.done(installed());
    let changed = || Done::Changed("Remove".into(), Outcome::Done { output: String::new(), printed: String::new() });
    let mut away = agents.clone();
    away.left();
    assert!(away.finish(changed(), false, false).is_empty());
    assert!(away.list.is_none() && away.skills.is_empty() && !away.changing());
    assert!(away.opened().contains(&Do::List));
    let refresh = agents.finish(changed(), false, true);
    assert!(!agents.can_remove("claude"), "previous list still permits removal");
    assert!(!earlier(&agents), "older list can still replace the new snapshot");
    assert!(refresh.contains(&Do::List));
    let latest = agents.intent(&Do::List);
    agents.finish(Done::Listed(Outcome::Done { output: String::new(), printed: String::new() }), latest(&agents), true);
    agents.finish(installed(), earlier(&agents), true);
    assert!(!agents.can_remove("claude"));
    agents.opened();
    agents.done(installed());
    assert!(agents.can_remove("claude"));
}

#[test]
fn agent_read_states_keep_skills_visible_and_the_token_hidden() {
    let mut agents = Agents::default();
    agents.done(Done::Listed(Outcome::Done { output: LIST.into(), printed: LIST.into() }));
    agents.done(Done::Trust(Ok(Some((Vec::new(), BTreeMap::new())))));
    agents.done(Done::Drafts(Ok(Some(Vec::new()))));
    let live = html(agents.clone());
    assert!(live.contains("No agent reads yet.") && live.contains("remove-claude"));
    assert!(!live.contains("token-copy"));
    crate::pages::settings::tests::sample("agents-live", &live);

    agents.done(Done::Trust(Ok(None)));
    agents.done(Done::Drafts(Ok(None)));
    let offline = html(agents);
    assert!(offline.matches("Misa is not running").count() >= 2);
    assert!(offline.contains("remove-claude") && !offline.contains("token-copy"));
    crate::pages::settings::tests::sample("agents-offline", &offline);
}
