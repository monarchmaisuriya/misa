//! The process-wide key belongs to this fixture alone.
use misa_db::sealed;
use misa_engine::objectives;
use serde_json::json;

#[test]
fn twenty_keyed_goals_reopen_within_the_list_budget() {
    assert!(misa_db::set_data_key([21; 32]));
    let dir = tempfile::tempdir().unwrap();
    let chats = dir.path().join("chats");
    std::fs::create_dir(&chats).unwrap();
    let goals = (0..20).map(|_| {
        let id = uuid::Uuid::new_v4().to_string();
        json!({
            "id":id, "request_id":uuid::Uuid::new_v4().to_string(), "chat_id":format!("goal-{id}"), "revision":1,
            "title":"Launch", "criteria":"Tests pass", "constraints":"Offline", "status":"active",
            "tasks":[{"id":"test","title":"Run tests","state":"doing","evidence":""}],
            "updates":[{"at_ms":1,"kind":"progress","text":"Checking","evidence":""}]
        })
    }).collect::<Vec<_>>();
    let path = chats.join("objectives.json");
    sealed::write_data_file(&path, &serde_json::to_vec(&goals).unwrap()).unwrap();
    let first = goals[0]["id"].as_str().unwrap();
    objectives::mutate(dir.path(), first, |g| {
        g.status = "paused".into();
        Ok(())
    }).unwrap();
    let stored = std::fs::read(path).unwrap();
    assert!(sealed::is_sealed(&stored));
    assert!(sealed::unseal(&[22; 32], &stored).is_err());
    let restored = tempfile::tempdir().unwrap();
    std::fs::create_dir(restored.path().join("chats")).unwrap();
    std::fs::write(restored.path().join("chats/objectives.json"), stored).unwrap();
    let mut times = Vec::new();
    for _ in 0..100 {
        let start = std::time::Instant::now();
        let reopened = objectives::list(restored.path()).unwrap();
        times.push(start.elapsed());
        assert_eq!(reopened.len(), 20);
        assert_eq!(reopened[0].status, "paused");
        assert_eq!(reopened[0].revision, 2);
    }
    times.sort();
    eprintln!("20 restored encrypted goals, 100 reads, p99 {:?}", times[98]);
    assert!(times[98] < std::time::Duration::from_secs(1));
}
