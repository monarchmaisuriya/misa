use super::*;
use std::fs;
use crate::objectives::Task;

const NOW: i64 = 1_800_000_000_000;

fn goal() -> Goal {
    let id = uuid::Uuid::new_v4().to_string();
    Goal {
        chat_id: format!("goal-{id}"),
        request_id: uuid::Uuid::new_v4().to_string(),
        id,
        revision: 1,
        title: "Ship".into(),
        constraints: String::new(),
        criteria: "Signed off".into(),
        status: "active".into(),
        tasks: vec![Task { id: "a".into(), title: "Approve launch".into(), state: "blocked".into(), evidence: String::new() }],
        updates: vec![],
        followup: FollowUp::default(),
    }
}

fn watch(path: &Path) -> FollowUpSettings {
    FollowUpSettings { watch_path: Some(path.to_str().unwrap().into()), alerts: true, ..Default::default() }
}

#[test]
fn a_real_edit_and_missed_reviews_coalesce_across_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap().join("notes");
    fs::write(&path, "first draft").unwrap();
    let mut g = goal();
    configure(&mut g, FollowUpSettings {
        next_review_ms: Some(NOW + 1), repeat_minutes: Some(1), ..watch(&path)
    }, NOW).unwrap();
    check(&mut g, NOW);
    assert!(g.updates.is_empty());
    fs::write(&path, "other draft").unwrap();
    check(&mut g, NOW + 180_000);
    assert_eq!(g.updates.len(), 1);
    assert!(g.updates[0].text.contains("Approve launch"));
    assert!(g.updates[0].evidence.contains("document"));
    assert_eq!(g.followup.settings.next_review_ms, Some(NOW + 180_001));
    let data = serde_json::to_string(&g).unwrap();
    assert!(!data.contains("other draft"));
    let mut restarted: Goal = serde_json::from_str(&data).unwrap();
    check(&mut restarted, NOW + 180_000);
    assert_eq!(restarted, g);
}

#[test]
fn only_an_opted_in_local_regular_document_is_watched() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let path = root.join("work");
    fs::write(&path, "local text").unwrap();
    let link = root.join("link");
    std::os::unix::fs::symlink(&root, &link).unwrap();
    let mut g = goal();
    for bad in [Path::new("work"), &root, &link.join("work"), &root.join("missing")] {
        assert!(configure(&mut g, watch(bad), NOW).is_err());
        assert_eq!(g.followup, FollowUp::default());
    }
    configure(&mut g, watch(&path), NOW).unwrap();
    configure(&mut g, FollowUpSettings::default(), NOW).unwrap();
    fs::File::create(&path).unwrap().set_len(MAX_BYTES + 1).unwrap();
    check(&mut g, NOW);
    assert_eq!(g.followup, FollowUp::default());
    assert!(configure(&mut g, watch(&path), NOW).is_err());
    assert!(g.updates.is_empty());
}

#[test]
fn pause_ignores_edits_and_a_missing_file_does_not_stop_the_schedule() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap().join("work");
    fs::write(&path, "v1").unwrap();
    let mut g = goal();
    configure(&mut g, FollowUpSettings {
        next_review_ms: Some(NOW + 1), repeat_minutes: Some(1), ..watch(&path)
    }, NOW).unwrap();
    g.status = "paused".into();
    on_edit(&mut g, "pause", NOW).unwrap();
    fs::write(&path, "v2").unwrap();
    check(&mut g, NOW + 1);
    g.status = "active".into();
    on_edit(&mut g, "resume", NOW + 2).unwrap();
    check(&mut g, NOW + 3);
    assert!(g.updates.is_empty());
    fs::rename(&path, path.with_extension("old")).unwrap();
    check(&mut g, NOW + 60_001);
    assert!(g.followup.watch_error.is_some());
    assert_eq!(g.updates.len(), 1);
    let snapshot = g.clone();
    check(&mut g, NOW + 60_002);
    assert_eq!(g, snapshot);
    g.status = "completed".into();
    on_edit(&mut g, "complete", NOW + 60_003).unwrap();
    check(&mut g, NOW + 120_001);
    assert_eq!(g.updates.len(), 1);
    assert!(g.followup.pending.is_none());
}

fn save(dir: &Path, g: &Goal) {
    fs::create_dir_all(dir.join("chats")).unwrap();
    misa_db::sealed::write_data_file(&dir.join("chats/objectives.json"), &serde_json::to_vec(&[g]).unwrap()).unwrap();
}

#[tokio::test]
async fn restart_requeues_only_an_unacknowledged_token_and_delivery_rechecks_the_document() {
    use std::time::Duration;
    use std::sync::Arc;
    use crate::notifications::NOTIFY_KIND;

    let now = now_ms();
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().canonicalize().unwrap();
    let path = dir.join("report");
    fs::write(&path, "private draft").unwrap();
    let mut g = goal();
    configure(&mut g, watch(&path), now).unwrap();
    save(&dir, &g);
    let db = misa_db::DatabaseManager::new("sqlite::memory:", Default::default()).await.unwrap();
    let queue = Queue::new(Arc::new(db));
    fs::write(&path, "new private content").unwrap();
    let pending = scan(&dir, now).unwrap();
    let (id, token) = &pending[0];
    assert_eq!(id, &g.id);
    poll(&dir, &queue, now + 10).await.unwrap();
    poll(&dir, &queue, now + 20).await.unwrap();
    assert_eq!(queue.list(None, 10).await.unwrap().len(), 1);
    let job = queue.claim(NOTIFY_KIND, 1, Duration::from_secs(60), now + 20).await.unwrap().unwrap();
    assert_eq!(job.payload, serde_json::json!({"goal_id":id, "token":token}));
    assert!(!job.payload["title"].is_string() && !job.payload["body"].is_string());
    assert!(authorize(&dir, id, token, now + 30, false).unwrap());
    fs::write(&path, "another edit").unwrap();
    assert!(!authorize(&dir, id, token, now + 31, true).unwrap());
    let new_token = scan(&dir, now + 32).unwrap()[0].1.clone();
    assert_ne!(token, &new_token);
    assert!(!authorize(&dir, id, token, now + 33, true).unwrap());
    assert!(authorize(&dir, id, &new_token, now + 34, true).unwrap());
    assert!(!authorize(&dir, id, &new_token, now + 35, true).unwrap());
    assert!(scan(&dir, now + 36).unwrap().is_empty());
    assert_eq!(objectives::list(&dir).unwrap()[0].updates.len(), 2);
}

#[test]
fn delayed_alerts_require_current_opt_in_and_an_unexpired_active_review() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let mut g = goal();
    configure(&mut g, FollowUpSettings {
        next_review_ms: Some(NOW), alerts: true, ..Default::default()
    }, NOW).unwrap();
    check(&mut g, NOW);
    let token = &g.followup.pending.as_ref().unwrap().token;
    save(dir, &g);
    assert!(authorize(dir, &g.id, token, NOW, false).unwrap());
    assert!(!authorize(dir, &g.id, token, NOW + DAY_MS, true).unwrap());
    for action in ["pause", "complete", "task", "followup"] {
        let mut edited = g.clone();
        match action {
            "pause" => edited.status = "paused".into(),
            "complete" => edited.status = "completed".into(),
            "followup" => configure(&mut edited, FollowUpSettings::default(), NOW + 1).unwrap(),
            _ => on_edit(&mut edited, action, NOW + 1).unwrap(),
        }
        save(dir, &edited);
        assert!(!authorize(dir, &g.id, token, NOW + 2, true).unwrap());
    }
}

#[test]
fn retain_user_progress_and_the_last_hundred_reviews_only() {
    let mut g = goal();
    g.updates.push(Update { kind: "progress".into(), text: "Drafted".into(), evidence: "Report".into(), at_ms: NOW });
    configure(&mut g, FollowUpSettings {
        next_review_ms: Some(NOW), repeat_minutes: Some(1), ..Default::default()
    }, NOW).unwrap();
    for i in 0..105 {
        check(&mut g, NOW + i * 60_000);
    }
    assert_eq!(g.updates.len(), 101);
    assert_eq!(g.updates[0].kind, "progress");
    assert_eq!(g.updates[1].at_ms, NOW + 5 * 60_000);
    assert!(g.updates[100].text.contains("Drafted"));
    assert!(g.followup.pending.is_none());
}

#[test]
fn a_change_discovered_after_a_long_shutdown_gets_a_review_without_a_late_alert() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().canonicalize().unwrap().join("file");
    fs::write(&path, "before").unwrap();
    let mut g = goal();
    configure(&mut g, watch(&path), NOW).unwrap();
    fs::write(&path, "after").unwrap();
    let edited = fs::metadata(&path).unwrap().modified().unwrap()
        .duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64;
    check(&mut g, edited + DAY_MS);
    assert_eq!(g.updates.len(), 1);
    assert!(g.followup.pending.is_none());
}

pub(crate) fn pending_notice(dir: &Path) -> serde_json::Value {
    let mut g = goal();
    let now = now_ms();
    configure(&mut g, FollowUpSettings {
        next_review_ms: Some(now), alerts: true, ..Default::default()
    }, now).unwrap();
    check(&mut g, now);
    save(dir, &g);
    serde_json::json!({"goal_id": g.id, "token": g.followup.pending.unwrap().token})
}

pub(crate) fn during_permission(dir: &Path, id: &str, event: &str) {
    objectives::mutate(dir, id, |g| {
        match event {
            "opt_out" => configure(g, FollowUpSettings::default(), now_ms())?,
            "expire" => g.followup.pending.as_mut().unwrap().expires_ms = now_ms(),
            _ => {}
        }
        Ok(())
    }).unwrap();
}
