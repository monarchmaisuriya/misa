use super::*;

fn goal() -> Goal {
    Goal::create(Uuid::new_v4().to_string(), Description { title: "Ship".into(), constraints: "Offline".into(), criteria: "QA passed".into() })
}

#[test]
fn the_prompt_includes_progress_but_never_automatic_or_private_file_metadata() {
    let mut g = goal();
    g.followup.settings.watch_path = Some("/private/file".into());
    g.apply(Action::AddTask { title: "Review launch".into() }).unwrap();
    g.apply(Action::Decision(Report { text: "Check today".into(), evidence: "private link".into() })).unwrap();
    g.updates.push(Update { at_ms: 1, kind: "review".into(), text: "hidden review".into(), evidence: "private".into() });
    let prompt = g.prompt();
    for expected in ["Ship", "Offline", "QA passed", "Review launch", "Check today"] {
        assert!(prompt.contains(expected));
    }
    assert!(!prompt.contains("private"));
    assert!(!prompt.contains("hidden review"));
}

#[test]
fn malformed_or_duplicate_links_never_resolve_to_another_goal() {
    let dir = tempfile::tempdir().unwrap();
    let g = goal();
    let mut different = goal();
    different.chat_id = g.chat_id.clone();
    for other in [g.clone(), different] {
        save(dir.path(), &[g.clone(), other]).unwrap();
        assert!(for_chat(dir.path(), &g.chat_id).is_err());
        assert!(for_chat(dir.path(), "aa11").unwrap().is_none());
    }
}

#[test]
fn a_failed_automatic_update_leaves_the_revision_and_goal_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let g = goal();
    save(dir.path(), std::slice::from_ref(&g)).unwrap();
    let refused = mutate(dir.path(), &g.id, |goal| {
        goal.status = "paused".into();
        Err::<(), _>("failed check".into())
    });
    assert_eq!(refused.unwrap_err(), "failed check");
    assert_eq!(list(dir.path()).unwrap(), vec![g]);
}

#[test]
fn a_restored_zero_repeat_is_rejected_before_the_first_poll() {
    let dir = tempfile::tempdir().unwrap();
    let mut g = goal();
    g.followup.settings.next_review_ms = Some(1);
    g.followup.settings.repeat_minutes = Some(0);
    save(dir.path(), &[g]).unwrap();
    assert!(list(dir.path()).is_err());
}
