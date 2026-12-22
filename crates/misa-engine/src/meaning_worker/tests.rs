use super::*;
use crate::shared_meaning_model::TextToVector;
use anyhow::bail;
use misa_db::MeaningFilter;
use std::sync::Mutex;

/// Points every text along one direction, and remembers the texts it saw.
struct FakeModel {
    seen: Arc<Mutex<Vec<String>>>,
    before: Arc<dyn Fn(&str) + Send + Sync>,
}

fn vector() -> Vec<u8> {
    let mut vector = vec![0; misa_meaning::VECTOR_LEN];
    vector[0] = 127;
    vector
}

impl TextToVector for FakeModel {
    fn vector(&mut self, text: &str) -> Result<Vec<u8>> {
        self.seen.lock().unwrap().push(text.to_string());
        (self.before)(text);
        if text.contains("unreadable") {
            bail!("cannot read this text");
        }
        Ok(vector())
    }
}

struct Setup {
    db: Arc<DatabaseManager>,
    worker: MeaningWorker,
    seen: Arc<Mutex<Vec<String>>>,
}

async fn setup(before: impl Fn(&str) + Send + Sync + 'static) -> Setup {
    let db = memory_db().await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (to_model, before) = (seen.clone(), Arc::new(before));
    let model = SharedMeaningModel::from_loader(move || {
        Ok(Box::new(FakeModel {
            seen: to_model.clone(),
            before: before.clone(),
        }))
    });
    let worker = MeaningWorker::new(db.clone(), Arc::new(model));
    Setup { db, worker, seen }
}

async fn memory_db() -> Arc<DatabaseManager> {
    let db = DatabaseManager::new("sqlite::memory:", Default::default()).await.unwrap();
    Arc::new(db)
}

async fn add_screen(db: &DatabaseManager, app: &str, text: &str) -> i64 {
    sqlx::query("INSERT INTO frames (timestamp, app_name, full_text) VALUES (?1, ?2, ?3)")
        .bind(misa_time::Utc::now())
        .bind(app)
        .bind(text)
        .execute(&db.pool)
        .await
        .unwrap()
        .last_insert_rowid()
}

async fn screens_found(db: &DatabaseManager) -> Vec<Moment> {
    let filter = MeaningFilter { screens: true, ..Default::default() };
    let near = db.nearest_meaning(&vector(), &filter, 0.5, 100).await.unwrap();
    near.into_iter().map(|near| near.moment).collect()
}

impl Setup {
    async fn prepare_next(&mut self, limit: usize) {
        let skip = &self.worker.given_up;
        let batch = self.db.pending_meaning_moments(limit, skip).await.unwrap();
        self.worker.prepare(batch).await.unwrap();
    }

    async fn waiting(&self) -> i64 {
        self.db.count_pending_meaning_moments().await.unwrap()
    }
}

#[tokio::test]
async fn the_newest_moments_are_prepared_first() {
    let mut s = setup(|_| {}).await;
    for text in ["first screen", "second screen", "third screen"] {
        add_screen(&s.db, "Safari", text).await;
    }
    s.prepare_next(2).await;
    assert_eq!(*s.seen.lock().unwrap(), ["third screen", "second screen"]);
    assert_eq!(s.waiting().await, 1);
}

#[tokio::test]
async fn a_repeated_text_goes_through_the_model_once() {
    let mut s = setup(|_| {}).await;
    add_screen(&s.db, "Safari", "same words").await;
    add_screen(&s.db, "Safari", "same words").await;
    s.prepare_next(32).await;
    add_screen(&s.db, "Safari", "same words").await;
    s.prepare_next(32).await;
    assert_eq!(s.seen.lock().unwrap().len(), 1);
    assert_eq!(s.waiting().await, 0);
    assert_eq!((s.worker.done.moments, s.worker.done.pieces), (3, 1));
}

#[tokio::test]
async fn own_windows_leave_the_waiting_list_without_being_read() {
    let mut s = setup(|_| {}).await;
    add_screen(&s.db, "Misa Timeline", "an old screen shown again").await;
    s.prepare_next(32).await;
    assert_eq!(s.waiting().await, 0);
    assert!(s.seen.lock().unwrap().is_empty());
    assert!(screens_found(&s.db).await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_moment_deleted_while_it_is_prepared_leaves_nothing() {
    let db_slot: Arc<Mutex<Option<Arc<DatabaseManager>>>> = Arc::default();
    let (slot, runtime) = (db_slot.clone(), tokio::runtime::Handle::current());
    let mut s = setup(move |_| {
        let db = slot.lock().unwrap().clone().unwrap();
        runtime.block_on(sqlx::query("DELETE FROM frames").execute(&db.pool)).unwrap();
    })
    .await;
    *db_slot.lock().unwrap() = Some(s.db.clone());
    add_screen(&s.db, "Safari", "gone soon").await;
    s.prepare_next(32).await;
    assert_eq!(s.seen.lock().unwrap().len(), 1);
    assert_eq!(s.waiting().await, 0);
    let pieces: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM meaning_pieces")
        .fetch_one(&s.db.pool)
        .await
        .unwrap();
    assert_eq!(pieces, 0);
}

#[tokio::test]
async fn a_moment_that_keeps_failing_does_not_block_the_others() {
    let mut s = setup(|_| {}).await;
    let good = add_screen(&s.db, "Safari", "a good screen").await;
    let bad = add_screen(&s.db, "Safari", "an unreadable screen").await;
    for _ in 0..5 {
        s.prepare_next(1).await;
    }
    assert_eq!(screens_found(&s.db).await, [Moment::Screen(good)]);
    assert_eq!(s.worker.given_up, HashSet::from([Moment::Screen(bad)]));
    let tries = s.seen.lock().unwrap().iter().filter(|text| text.contains("unreadable")).count();
    assert_eq!(tries, 3);
    assert_eq!(s.waiting().await, 1, "it is tried again after the next start");
}

#[test]
fn heat_and_low_power_mode_stop_the_work() {
    let state = |thermal_state, os_low_power| PowerState {
        thermal_state,
        os_low_power,
        ..Default::default()
    };
    assert!(may_work(&state(ThermalState::Nominal, false)));
    assert!(may_work(&state(ThermalState::Fair, false)));
    assert!(!may_work(&state(ThermalState::Serious, false)));
    assert!(!may_work(&state(ThermalState::Critical, false)));
    assert!(!may_work(&state(ThermalState::Nominal, true)));
}

#[tokio::test]
async fn the_worker_follows_the_setting_and_stops_at_shutdown() {
    let Setup { db, worker, .. } = setup(|_| {}).await;
    let (settings, config) = watch::channel(UserConfig { search_by_meaning: false, ..Default::default() });
    let (shutdown, stopped) = broadcast::channel(1);
    let power = PowerManagerHandle::fixed(PowerState::default());
    let first = add_screen(&db, "Safari", "recorded while off").await;
    let running = start_meaning_worker(db.clone(), worker.model.clone(), config, power, stopped);

    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(db.count_pending_meaning_moments().await.unwrap(), 1);

    settings.send_modify(|config| config.search_by_meaning = true);
    let prepared = async {
        while screens_found(&db).await != [Moment::Screen(first)] {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), prepared).await.expect("not prepared");

    settings.send_modify(|config| config.search_by_meaning = false);
    add_screen(&db, "Safari", "recorded after it was turned off").await;
    tokio::time::sleep(POLL_INTERVAL + Duration::from_millis(300)).await;
    assert_eq!(db.count_pending_meaning_moments().await.unwrap(), 1);

    shutdown.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(5), running).await.expect("still running").unwrap();
}
