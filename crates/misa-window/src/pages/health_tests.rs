use super::*;
use crate::fake_misa::FakeMisa;
use crate::pages::settings::tests::settings_json;
use serde_json::json;
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;

fn html(page: Health) -> String {
    #[component]
    fn Shown(page: Health) -> Element {
        rsx! { HealthView { page, on: |_| {} } }
    }
    let mut dom = VirtualDom::new_with_props(Shown, ShownProps { page });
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

/// Carries out `work` and everything it leads to, as the page does.
fn carry_out(page: &mut Health, work: Vec<Do>, data_dir: &Path, misa: &Path) {
    let mut queue = work;
    while let Some(next) = queue.pop() {
        let done = run(perform(next, data_dir, Some(misa)));
        queue.extend(page.done(done));
    }
}

/// The page for `data_dir`, with `misa db` working on that same folder, after its first read.
fn opened(data_dir: &Path, misa: &Path) -> Health {
    let mut page = Health::new(data_dir, data_dir);
    let work = page.opened();
    carry_out(&mut page, work, data_dir, misa);
    page
}

fn press(page: &mut Health, command: Command, data_dir: &Path, misa: &Path) {
    let work = page.act(Act::Press(command));
    carry_out(page, work, data_dir, misa);
}

fn running_misa() -> FakeMisa {
    FakeMisa::running(Arc::new(|method, route, _| match (method, route) {
        ("get", "/control/state") => (200, json!({ "paused": false, "settings": settings_json(1) }).to_string()),
        ("get", "/control/timings") => (200, json!({ "text_reading_ms": 120.4, "first_picture_ms": 2440.0, "segments_waiting": 3 }).to_string()),
        _ => (404, "{}".to_string()),
    }))
}

#[test]
fn timings_read_in_plain_units_and_a_step_not_run_yet_says_so() {
    let timings = Timings {
        text_reading_ms: Some(120.4),
        database_write_ms: None,
        first_picture_ms: Some(2440.0),
        speech_to_text_ms: Some(999.6),
        segments_waiting: 3,
    };
    assert_eq!(
        timing_rows(&timings),
        [
            ("Text reading", "120 ms".to_string()),
            ("Database write", "Not measured yet".to_string()),
            ("First picture", "2.4 s".to_string()),
            ("Speech to text", "1.0 s".to_string()),
            ("Segments waiting", "3".to_string()),
        ]
    );
}

#[test]
fn an_older_misa_without_timings_still_reads() {
    let timings: Timings = serde_json::from_str(r#"{"paused":false}"#).unwrap();
    assert_eq!(timing_rows(&timings)[0].1, "Not measured yet");
    assert_eq!(timing_rows(&timings)[4].1, "0");
}

#[test]
fn each_row_is_named_by_a_noun_and_its_button_by_a_verb() {
    let all = || Command::CHECKS.into_iter().chain(Command::REPAIRS);
    let pairs: Vec<_> = all().map(|command| (command.name(), command.button())).collect();
    assert_eq!(
        pairs,
        [
            ("Recorder status", "Show"),
            ("Doctor", "Run"),
            ("Database check", "Check"),
            ("Backup", "Back up"),
            ("Repair lock", "Clear"),
            ("Clean-up preview", "Preview"),
            ("Clean up old data", "Clean up"),
            ("Repair database", "Repair"),
        ]
    );
    let red: Vec<_> = all().filter(|command| command.destructive()).collect();
    assert_eq!(red, [Command::Cleanup, Command::Repair]);
}

#[test]
fn each_button_runs_its_fixed_arguments_and_never_force() {
    let folder = tempfile::tempdir().unwrap();
    let stopped = FakeMisa::stopped();
    let data_dir = stopped.data_dir();
    let misa = misa(folder.path(), "");
    let mut page = opened(&data_dir, &misa);
    assert_eq!(page.misa_is, MisaIs::Quit);
    for command in [Command::Status, Command::Doctor, Command::Check, Command::Backup, Command::Unlock, Command::CleanupPreview] {
        press(&mut page, command, &data_dir, &misa);
        assert!(matches!(page.runs.get(&command), Some(Run::Finished(Outcome::Done { .. }))), "{}", command.name());
    }
    let runs = runs(folder.path());
    let d = data_dir.display();
    let lines: Vec<&str> = runs.lines().collect();
    assert_eq!(lines[..3], [format!("status --data-dir {d}"), format!("doctor --data-dir {d}"), "db check".into()]);
    assert!(lines[3].starts_with(&format!("backup --data-dir {d} export --output {d}/backup-")), "{}", lines[3]);
    assert!(lines[3].ends_with(".sqlite"));
    assert_eq!(lines[4..], ["db unlock", "db cleanup"]);
    assert!(!runs.contains("--force"));
}

#[test]
fn cleanup_and_repair_run_only_after_the_confirm() {
    let folder = tempfile::tempdir().unwrap();
    let stopped = FakeMisa::stopped();
    let data_dir = stopped.data_dir();
    let misa = misa(folder.path(), "");
    let mut page = opened(&data_dir, &misa);
    for command in [Command::Cleanup, Command::Repair] {
        press(&mut page, command, &data_dir, &misa);
        assert_eq!(page.asking, Some(command));
        let asked = html(page.clone());
        assert!(asked.contains(command.question().unwrap()), "{asked}");
        assert_eq!(page.act(Act::Cancel), vec![]);
        assert!(page.runs.is_empty(), "Cancel ran {}", command.name());
        assert!(!html(page.clone()).contains(command.question().unwrap()));
    }
    assert_eq!(runs(folder.path()), "");
    for command in [Command::Cleanup, Command::Repair] {
        press(&mut page, command, &data_dir, &misa);
        let work = page.act(Act::Confirm(command, page.review_id));
        carry_out(&mut page, work, &data_dir, &misa);
    }
    assert_eq!(runs(folder.path()), "db cleanup --apply\ndb recover\n");
}

#[test]
fn cleanup_and_repair_are_hidden_while_misa_runs_and_its_timings_show() {
    let folder = tempfile::tempdir().unwrap();
    let running = running_misa();
    let data_dir = running.data_dir();
    let misa = misa(folder.path(), "");
    let mut page = opened(&data_dir, &misa);
    assert_eq!(page.misa_is, MisaIs::Running);
    for command in [Command::CleanupPreview, Command::Cleanup, Command::Repair] {
        assert!(!page.offered(command), "{} offered", command.name());
        press(&mut page, command, &data_dir, &misa);
        press(&mut page, command, &data_dir, &misa);
    }
    assert!(page.offered(Command::Unlock));
    assert_eq!(runs(folder.path()), "");
    let html = html(page);
    assert!(html.contains("Quit Misa first to preview, clean up or repair the database."), "{html}");
    for id in ["cleanup-preview", "cleanup", "repair"] {
        assert!(!html.contains(&format!("id=\"{id}\"")), "{id} shows");
    }
    assert!(html.contains("id=\"unlock\"") && html.contains("id=\"backup\""));
    assert!(html.contains("120 ms") && html.contains("2.4 s") && html.contains("Not measured yet"), "{html}");
}

#[test]
fn a_question_goes_away_when_misa_starts_while_it_is_asked() {
    let folder = tempfile::tempdir().unwrap();
    let misa = misa(folder.path(), "");
    let running = running_misa();
    let data_dir = running.data_dir();
    let mut page = Health::new(&data_dir, &data_dir);
    page.done(Done::Read(MisaIs::Quit, None));
    press(&mut page, Command::Repair, &data_dir, &misa);
    assert_eq!(page.asking, Some(Command::Repair));
    let work = page.opened();
    carry_out(&mut page, work, &data_dir, &misa);
    assert_eq!(page.asking, None);
    press(&mut page, Command::Repair, &data_dir, &misa);
    assert_eq!(runs(folder.path()), "");
}

#[test]
fn database_actions_are_hidden_for_a_folder_misa_db_does_not_work_on() {
    let other = tempfile::tempdir().unwrap();
    let stopped = FakeMisa::stopped();
    let data_dir = stopped.data_dir();
    let mut page = Health::new(&data_dir, other.path());
    page.done(Done::Read(MisaIs::Quit, None));
    let offered: Vec<_> = Command::CHECKS.into_iter().chain(Command::REPAIRS).filter(|command| page.offered(*command)).collect();
    assert_eq!(offered, [Command::Status, Command::Doctor, Command::Backup]);
    assert_eq!(page.act(Act::Press(Command::Check)), vec![]);
    let html = html(page);
    assert!(html.contains("Database actions work only on") && html.contains("and this window shows another folder."), "{html}");
    assert!(!html.contains("id=\"check\"") && !html.contains("id=\"unlock\""));
}

#[test]
fn a_running_command_locks_its_button_and_a_second_press_sends_nothing() {
    let stopped = FakeMisa::stopped();
    let data_dir = stopped.data_dir();
    let mut page = Health::new(&data_dir, &data_dir);
    page.done(Done::Read(MisaIs::Quit, None));
    assert_eq!(page.act(Act::Press(Command::Doctor)), vec![Do::Run(Command::Doctor)]);
    assert_eq!(page.act(Act::Press(Command::Doctor)), vec![]);
    let html = html(page);
    let button = &html[html.find("id=\"doctor\"").unwrap()..];
    let button = &button[..button.find("</button>").unwrap()];
    assert!(button.contains("disabled=true") && button.contains("Running…"), "{button}");
    assert!(html.contains("Doctor is running."), "{html}");
}

#[test]
fn a_failing_command_shows_its_last_lines() {
    let folder = tempfile::tempdir().unwrap();
    let stopped = FakeMisa::stopped();
    let data_dir = stopped.data_dir();
    let misa = misa(folder.path(), "echo checking; echo 'Error: database disk image is malformed' >&2; exit 1");
    let mut page = opened(&data_dir, &misa);
    press(&mut page, Command::Check, &data_dir, &misa);
    let Some(Run::Finished(Outcome::Failed { code, last_lines })) = page.runs.get(&Command::Check).cloned() else {
        panic!("{:?}", page.runs)
    };
    assert_eq!(code, Some(1));
    assert!(last_lines.contains("Error: database disk image is malformed"));
    let html = html(page);
    let result = &html[html.find("id=\"check-result\"").unwrap()..];
    assert!(result.contains("Failed. Ended with exit code 1.") && result.contains("database disk image is malformed"), "{result}");
}

#[test]
fn says_when_misas_state_cannot_be_read_and_keeps_repairs_hidden() {
    let stopped = FakeMisa::stopped();
    let data_dir = stopped.data_dir();
    let mut page = Health::new(&data_dir, &data_dir);
    assert_eq!(page.repairs_note().as_deref(), Some("Checking whether Misa is running…"));
    page.done(Done::Read(MisaIs::Unknown("the control token is missing".into()), None));
    assert!(!page.offered(Command::Repair) && page.offered(Command::Unlock));
    let html = html(page);
    assert!(html.contains("so clean up and repair stay hidden. the control token is missing"), "{html}");
}

#[test]
fn repeating_cleanup_cannot_confirm_a_command() {
    let mut page = Health::new(Path::new("/nowhere"), Path::new("/nowhere"));
    page.done(Done::Read(MisaIs::Quit, None));
    for _ in 0..2 {
        assert!(page.act(Act::Press(Command::Cleanup)).is_empty(), "repeated trigger started cleanup");
    }
    assert!(page.runs.is_empty());
    let id = page.review_id;
    crate::pages::settings::tests::sample("maintenance-cleanup", &html(page.clone()));
    assert!(page.act(Act::Confirm(Command::Cleanup, id - 1)).is_empty());
    assert!(page.act(Act::Confirm(Command::Repair, id)).is_empty());
    let mut stale = page.clone();
    stale.done(Done::Read(MisaIs::Running, None));
    assert!(stale.act(Act::Confirm(Command::Cleanup, id)).is_empty());
    assert_eq!(page.act(Act::Confirm(Command::Cleanup, id)), [Do::Run(Command::Cleanup)]);
    assert!(page.act(Act::Confirm(Command::Cleanup, id)).is_empty());
}

#[test]
fn maintenance_hides_repairs_until_misa_is_known_to_have_quit() {
    let mut page = Health::new(Path::new("/nowhere"), Path::new("/nowhere"));
    for (name, state, message) in [
        ("maintenance-reading", MisaIs::NotRead, "Checking whether Misa is running"),
        ("maintenance-live", MisaIs::Running, "Quit Misa first"),
        ("maintenance-failed", MisaIs::Unknown("Missing control token".into()), "Missing control token"),
    ] {
        page.done(Done::Read(state, None));
        assert!(!page.offered(Command::Repair) && !page.offered(Command::Cleanup));
        let body = html(page.clone());
        assert!(body.contains(message), "{name}");
        crate::pages::settings::tests::sample(name, &body);
    }
}
