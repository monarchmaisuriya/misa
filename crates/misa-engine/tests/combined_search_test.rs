//! Search by words and meaning together, through the real router. A made-up
//! model puts each text on a line at an angle, so distances are known.

use axum::body::{to_bytes, Body};
use axum::http::Request;
use axum::Router;
use misa_time::{DateTime, Duration, Utc};
use misa_audio::audio_manager::AudioManagerBuilder;
use misa_config::UserConfig;
use misa_db::{DatabaseManager, MeaningFilter, Moment, PreparedMoment};
use misa_engine::cli::search::format_response_text;
use misa_engine::routes::content::{ContentItem, MatchedBy};
use misa_engine::routes::search::SearchResponse;
use misa_engine::shared_meaning_model::{MeaningSearch, SharedMeaningModel, TextToVector};
use misa_engine::SCServer;
use misa_meaning::{cut_into_pieces, MeaningModel};
use misa_screen::OcrEngine;
use std::collections::HashSet;
use std::sync::Arc;
use tokio::sync::watch;
use tower::ServiceExt;

const PORT: u16 = 23961;
const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn at(minute: i64) -> DateTime<Utc> {
    "2026-12-20T09:00:00Z".parse::<DateTime<Utc>>().unwrap() + Duration::minutes(minute)
}

/// Texts about money point one way, and each ` aside` turns a text a little away.
/// Everything else points at right angles to money.
struct MoneyModel;

impl TextToVector for MoneyModel {
    fn vector(&mut self, text: &str) -> anyhow::Result<Vec<u8>> {
        anyhow::ensure!(!text.contains("break the model"), "made-up failure");
        let about_money = ["pricing", "charge", "कीमत"].iter().any(|word| text.contains(word));
        let angle: f32 = if about_money {
            0.02 * text.matches("aside").count() as f32
        } else {
            std::f32::consts::FRAC_PI_2
        };
        let mut vector = vec![0i8; misa_meaning::VECTOR_LEN];
        vector[0] = (angle.cos() * 127.0).round() as i8;
        vector[1] = (angle.sin() * 127.0).round() as i8;
        Ok(vector.into_iter().map(|n| n as u8).collect())
    }
}

struct Fixture {
    db: Arc<DatabaseManager>,
    router: Router,
    model: Arc<SharedMeaningModel>,
    setting: watch::Sender<UserConfig>,
}

impl Fixture {
    async fn new() -> Self {
        Self::with_model(SharedMeaningModel::from_loader(|| Ok(Box::new(MoneyModel)))).await
    }

    async fn with_model(model: SharedMeaningModel) -> Self {
        let db = Arc::new(
            DatabaseManager::new("sqlite::memory:", Default::default()).await.unwrap(),
        );
        db.insert_video_chunk("fixture.mp4", "display-1").await.unwrap();
        let folder =
            std::env::temp_dir().join(format!("misa-combined-search-{}", std::process::id()));
        let audio_manager = AudioManagerBuilder::new()
            .is_disabled(true)
            .output_path(folder)
            .build(db.clone())
            .await
            .unwrap();
        let model = Arc::new(model);
        let on = UserConfig { search_by_meaning: true, ..Default::default() };
        let (setting, config) = watch::channel(on);
        let mut server =
            SCServer::new(db.clone(), PORT, false, false, Arc::new(audio_manager), TOKEN.into());
        server.meaning_search = Some(MeaningSearch { model: model.clone(), config });
        let router = server.create_router().await;
        Self { db, router, model, setting }
    }

    async fn screen(&self, app: &str, window: &str, text: &str, minute: i64) -> i64 {
        let id = self
            .db
            .insert_frame("display-1", Some(at(minute)), None, Some(app), Some(window), true, Some(0))
            .await
            .unwrap();
        self.db
            .insert_ocr_text(id, text, "[]", Arc::new(OcrEngine::Tesseract.into()))
            .await
            .unwrap();
        id
    }

    async fn call(&self, lines: &[&str], minute: i64) -> i64 {
        let file = format!("call-{minute}.m4a");
        let id = self.db.insert_audio_chunk(&file, Some(at(minute))).await.unwrap();
        for (n, line) in lines.iter().enumerate() {
            sqlx::query(
                "INSERT INTO audio_transcriptions
                     (audio_chunk_id, offset_index, timestamp, transcription, device,
                      is_input_device, transcription_engine)
                 VALUES (?1, ?2, ?3, ?4, 'mic', 1, 'test')",
            )
            .bind(id)
            .bind(n as i64)
            .bind(at(minute))
            .bind(line)
            .execute(&self.db.pool)
            .await
            .unwrap();
        }
        id
    }

    /// Does what the background worker does.
    async fn prepare(&self) {
        let waiting = self.db.pending_meaning_moments(10_000, &HashSet::new()).await.unwrap();
        for moment in waiting {
            let mut pieces = Vec::new();
            for piece in cut_into_pieces(&moment.text, MeaningModel::ID) {
                pieces.push((piece.key.0, Some(self.model.vector(piece.text).await.unwrap())));
            }
            let prepared = PreparedMoment { moment: moment.moment, text: moment.text, pieces };
            assert_eq!(self.db.store_meaning(&[prepared]).await.unwrap(), 1);
        }
    }

    async fn ask(&self, params: &[(&str, &str)]) -> SearchResponse {
        let url = reqwest::Url::parse_with_params("http://misa/search", params).unwrap();
        let query = url.query().unwrap_or_default();
        let request = Request::builder()
            .uri(format!("/search?{query}"))
            .header("Host", format!("127.0.0.1:{PORT}"))
            .header("Authorization", format!("Bearer {TOKEN}"))
            .body(Body::empty())
            .unwrap();
        let response = self.router.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        assert!(status.is_success(), "{status}: {}", String::from_utf8_lossy(&body));
        serde_json::from_slice(&body).unwrap()
    }
}

/// What tells one row from another, and why it was found.
fn row(item: &ContentItem) -> (Moment, i64, Option<MatchedBy>) {
    match item {
        ContentItem::OCR(c) => (Moment::Screen(c.frame_id), 0, c.matched_by),
        ContentItem::Audio(c) => (Moment::Clip(c.chunk_id), c.offset_index, c.matched_by),
        other => panic!("unexpected row: {other:?}"),
    }
}

fn rows(answer: &SearchResponse) -> Vec<(Moment, i64, Option<MatchedBy>)> {
    answer.data.iter().map(row).collect()
}

fn found(answer: &SearchResponse) -> Vec<(Moment, MatchedBy)> {
    rows(answer).into_iter().map(|(moment, _, by)| (moment, by.unwrap())).collect()
}

#[tokio::test]
async fn a_call_is_found_by_its_idea_and_shown_as_one_clip() {
    let f = Fixture::new().await;
    f.screen("Safari", "Weather", "rain tomorrow", 1).await;
    let call = f.call(&["so", "how much should we charge", "let us decide on Friday"], 2).await;
    f.prepare().await;

    let answer = f.ask(&[("q", "chat about pricing")]).await;
    assert_eq!(found(&answer), [(Moment::Clip(call), MatchedBy::Meaning)]);
    let ContentItem::Audio(clip) = &answer.data[0] else { panic!() };
    let whole = "so\nhow much should we charge\nlet us decide on Friday";
    assert_eq!(clip.text, whole);
    assert_eq!(clip.transcription, whole);
    assert!(clip.matched_text.as_deref().unwrap().contains("how much should we charge"));
    assert_eq!((answer.pagination.total, answer.left_out, answer.meaning_note), (1, None, None));
}

#[tokio::test]
async fn a_moment_too_far_from_the_question_is_not_an_answer() {
    let f = Fixture::new().await;
    // Distances of 0.17 and 0.30.
    let near = f.screen("Notes", "Near", &format!("charge{}", " aside".repeat(30)), 1).await;
    f.screen("Notes", "Far", &format!("charge{}", " aside".repeat(40)), 2).await;
    f.prepare().await;
    let answer = f.ask(&[("q", "pricing talk")]).await;
    assert_eq!(found(&answer), [(Moment::Screen(near), MatchedBy::Meaning)]);
    assert_eq!(answer.pagination.total, 1);
}

#[tokio::test]
async fn hindi_and_english_find_each_other() {
    let f = Fixture::new().await;
    let hindi = f.call(&["हमें कीमत तय करनी है"], 1).await;
    let english = f.screen("Slides", "Plan", "what to charge", 2).await;
    f.prepare().await;

    let from_english = found(&f.ask(&[("q", "pricing talk")]).await);
    assert!(from_english.contains(&(Moment::Clip(hindi), MatchedBy::Meaning)));
    let from_hindi = found(&f.ask(&[("q", "कीमत की बात")]).await);
    assert!(from_hindi.contains(&(Moment::Screen(english), MatchedBy::Meaning)));
}

/// 26 moments near "pricing" and many more that only hold the word, several at
/// the same time, with calls of several lines among them.
async fn full_fixture() -> Fixture {
    let f = Fixture::new().await;
    for n in 0..26 {
        let text = format!("what to charge {n} {}", " aside".repeat(n % 7));
        f.screen("Slides", &format!("Deck {n}"), &text, n as i64 / 3).await;
    }
    for n in 0..5 {
        let last = format!("and the pricing {n}");
        f.call(&["pricing: what to charge", "more pricing", &last], 10 + n).await;
    }
    for n in 0..14 {
        f.screen("Notes", &format!("Budget {n}"), &format!("pricing sheet {n}"), 20 + n / 4).await;
    }
    f.prepare().await;
    // Not prepared: found by words only.
    for n in 0..12 {
        f.screen("Mail", &format!("Mail {n}"), &format!("old pricing mail {n}"), 40 + n / 5).await;
    }
    f.call(&["pricing again", "nothing else"], 50).await;
    f.call(&["first pricing", "second pricing"], -5).await;
    f
}

#[tokio::test]
async fn pages_of_every_size_hold_each_row_once_and_add_up_to_the_total() {
    let f = full_fixture().await;
    // Nothing is near "old" in meaning, so words alone fill its pages.
    for (question, kind) in [("pricing", "all"), ("pricing", "ocr"), ("pricing", "audio"), ("old", "all")] {
        let whole = f.ask(&[("q", question), ("content_type", kind), ("limit", "500")]).await;
        let expected = rows(&whole);
        assert_eq!(expected.len() as i64, whole.pagination.total, "{kind}");
        assert!(expected.len() > 4, "{kind}");
        assert_eq!(whole.left_out, None, "{kind}");
        let distinct: HashSet<_> =
            expected.iter().map(|(moment, line, _)| format!("{moment:?} {line}")).collect();
        assert_eq!(distinct.len(), expected.len(), "{kind}");

        for size in 1..=50usize {
            let mut paged = Vec::new();
            for offset in (0..expected.len() + size).step_by(size) {
                let page = f
                    .ask(&[
                        ("q", question),
                        ("content_type", kind),
                        ("limit", &size.to_string()),
                        ("offset", &offset.to_string()),
                    ])
                    .await;
                assert_eq!(page.pagination.total, whole.pagination.total);
                let left_out = page.left_out.as_ref().map_or(0, |left| left.screen + left.audio);
                assert_eq!(left_out, expected.len() - page.data.len());
                paged.extend(rows(&page));
            }
            assert_eq!(paged, expected, "{question}, {kind}, page size {size}");
        }
    }
}

#[tokio::test]
async fn meaning_and_words_take_turns_and_moments_with_both_come_first() {
    let f = Fixture::new().await;
    let far = f.screen("Slides", "A", "what to charge aside aside aside aside aside", 1).await;
    let near = f.screen("Slides", "B", "what to charge", 2).await;
    let both = f.screen("Slides", "C", "pricing table aside aside aside aside aside aside aside aside", 3).await;
    f.prepare().await;
    let mut words = Vec::new();
    for n in 0..4 {
        words.push(f.screen("Mail", &format!("{n}"), &format!("pricing mail {n}"), 10 + n).await);
    }

    let answer = f.ask(&[("q", "pricing")]).await;
    use MatchedBy::{Both, Meaning, Words};
    let expected = [
        (both, Both),
        (words[3], Words),
        (near, Meaning),
        (words[2], Words),
        (far, Meaning),
        (words[1], Words),
        (words[0], Words),
    ];
    assert_eq!(found(&answer), expected.map(|(id, by)| (Moment::Screen(id), by)));
}

#[tokio::test]
async fn one_window_gives_one_moment_an_hour() {
    let f = Fixture::new().await;
    for minute in 0..30 {
        f.screen("Slides", "Deck", &format!("what to charge {minute}"), minute).await;
    }
    let later = f.screen("Slides", "Deck", "what to charge later aside", 70).await;
    let other = f.screen("Slides", "Other", "what to charge other aside aside", 5).await;
    f.prepare().await;

    let moments = found(&f.ask(&[("q", "pricing")]).await);
    assert_eq!(moments.len(), 3);
    assert_eq!(moments[0].0, Moment::Screen(30));
    assert!(moments.contains(&(Moment::Screen(later), MatchedBy::Meaning)));
    assert!(moments.contains(&(Moment::Screen(other), MatchedBy::Meaning)));
}

#[tokio::test]
async fn time_app_and_kind_apply_to_both_searches() {
    let f = Fixture::new().await;
    let early = f.screen("Slides", "Deck", "what to charge", 1).await;
    let late = f.screen("Safari", "Shop", "what to charge here", 200).await;
    let call = f.call(&["what to charge now"], 201).await;
    f.prepare().await;

    let moments = |answer: SearchResponse| -> HashSet<Moment> {
        assert_eq!(answer.pagination.total as usize, answer.data.len());
        found(&answer).into_iter().map(|(moment, _)| moment).collect()
    };
    let since = at(100).to_rfc3339();
    let q = ("q", "pricing");
    let after = f.ask(&[q, ("start_time", &since)]).await;
    assert_eq!(moments(after), HashSet::from([Moment::Screen(late), Moment::Clip(call)]));
    let before = f.ask(&[q, ("end_time", &since)]).await;
    assert_eq!(moments(before), HashSet::from([Moment::Screen(early)]));
    let in_app = f.ask(&[q, ("app_name", "Safari")]).await;
    assert_eq!(moments(in_app), HashSet::from([Moment::Screen(late)]));
    let in_window = f.ask(&[q, ("window_name", "Deck")]).await;
    assert_eq!(moments(in_window), HashSet::from([Moment::Screen(early)]));
    let calls = f.ask(&[q, ("content_type", "audio")]).await;
    assert_eq!(moments(calls), HashSet::from([Moment::Clip(call)]));
    let screens = f.ask(&[q, ("content_type", "ocr")]).await;
    assert_eq!(moments(screens), HashSet::from([Moment::Screen(early), Moment::Screen(late)]));
    // A call has no app, also when it holds the word itself.
    f.call(&["pricing now"], 202).await;
    let calls_in_app = f.ask(&[q, ("content_type", "audio"), ("app_name", "Safari")]).await;
    assert_eq!(moments(calls_in_app), HashSet::new());
}

#[tokio::test]
async fn other_filters_no_question_and_the_setting_off_give_word_search() {
    let f = Fixture::new().await;
    let by_word = f.screen("Notes", "Sheet", "pricing sheet", 1).await;
    f.screen("Slides", "Deck", "what to charge", 2).await;
    f.prepare().await;

    let words_only = |answer: SearchResponse| {
        assert_eq!(rows(&answer), [(Moment::Screen(by_word), 0, None)]);
        assert_eq!((answer.pagination.total, answer.meaning_note), (1, None));
    };
    assert_eq!(f.ask(&[("q", "pricing")]).await.data.len(), 2);
    for filter in [("min_length", "2"), ("max_length", "900"), ("focused", "true")] {
        words_only(f.ask(&[("q", "pricing"), filter]).await);
    }
    let all = f.ask(&[]).await;
    assert_eq!(all.data.len(), 2);
    assert!(rows(&all).iter().all(|(_, _, by)| by.is_none()));

    // The same request right after: a stored answer must not be reused.
    f.setting.send_replace(UserConfig { search_by_meaning: false, ..Default::default() });
    words_only(f.ask(&[("q", "pricing")]).await);
}

#[tokio::test]
async fn a_moment_whose_text_changed_or_went_is_not_an_answer_by_meaning() {
    let f = Fixture::new().await;
    let kept = f.screen("Slides", "Kept", "what to charge aside", 1).await;
    let changed = f.call(&["what to charge"], 2).await;
    let deleted = f.screen("Slides", "Deleted", "what to charge them", 3).await;
    f.prepare().await;
    sqlx::query("UPDATE audio_transcriptions SET transcription = 'rain' WHERE audio_chunk_id = ?1")
        .bind(changed)
        .execute(&f.db.pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM frames WHERE id = ?1").bind(deleted).execute(&f.db.pool).await.unwrap();

    let answer = f.ask(&[("q", "pricing")]).await;
    assert_eq!(found(&answer), [(Moment::Screen(kept), MatchedBy::Meaning)]);
}

#[tokio::test]
async fn misa_itself_is_never_an_answer_by_meaning() {
    let f = Fixture::new().await;
    f.screen("Misa Timeline", "Day", "what to charge", 1).await;
    f.prepare().await;
    let answer = f.ask(&[("q", "pricing")]).await;
    assert_eq!((answer.data.len(), answer.pagination.total), (0, 0));
}

#[tokio::test]
async fn an_answer_says_what_meaning_does_not_cover_and_is_not_reused() {
    let f = Fixture::new().await;
    let sheet = f.screen("Notes", "Sheet", "pricing sheet", 1).await;
    let ask = || f.ask(&[("q", "pricing")]);

    let answer = ask().await;
    assert_eq!(found(&answer), [(Moment::Screen(sheet), MatchedBy::Words)]);
    let note = "1 moment is not yet searchable by meaning; word matches cover it.";
    assert_eq!(answer.meaning_note.as_deref(), Some(note));
    assert!(format_response_text(&answer, Some("pricing")).ends_with(&format!("{note}\n")));

    f.screen("Notes", "Other", "what to charge", 2).await;
    let note = "2 moments are not yet searchable by meaning; word matches cover them.";
    assert_eq!(ask().await.meaning_note.as_deref(), Some(note));

    f.prepare().await;
    let answer = ask().await;
    assert_eq!(answer.meaning_note, None);
    assert_eq!(found(&answer)[0], (Moment::Screen(sheet), MatchedBy::Both));
}

#[tokio::test]
async fn words_still_answer_when_the_model_fails_or_is_missing() {
    let f = Fixture::new().await;
    let id = f.screen("Notes", "Sheet", "break the model", 1).await;
    let answer = f.ask(&[("q", "break the model")]).await;
    assert_eq!(found(&answer), [(Moment::Screen(id), MatchedBy::Words)]);
    assert!(answer.meaning_note.unwrap().starts_with("Search by meaning failed"));

    let nowhere = tempfile::tempdir().unwrap();
    let f = Fixture::with_model(model_in(nowhere.path())).await;
    let id = f.screen("Notes", "Sheet", "pricing sheet", 1).await;
    let answer = f.ask(&[("q", "pricing")]).await;
    assert_eq!(found(&answer), [(Moment::Screen(id), MatchedBy::Words)]);
    assert!(answer.meaning_note.unwrap().contains("not downloaded yet"));
}

#[tokio::test]
async fn the_command_prints_the_passage_that_matched() {
    let f = Fixture::new().await;
    let filler: String = (0..60).map(|n| format!("line {n} about nothing at all, only filler\n")).collect();
    f.screen("Slides", "Deck", &format!("{filler}what to charge"), 1).await;
    f.screen("Notes", "Sheet", "the pricing sheet", 2).await;
    f.prepare().await;

    let answer = f.ask(&[("q", "pricing")]).await;
    let ContentItem::OCR(slides) = &answer.data[1] else { panic!() };
    let passage = slides.matched_text.as_deref().unwrap().replace('\n', " ");
    let text = format_response_text(&answer, Some("pricing"));
    let lines: Vec<&str> = text.lines().collect();
    assert!(lines[0].ends_with("Notes - Sheet"), "{text}");
    assert_eq!(lines[1], "    the pricing sheet");
    assert!(lines[2].ends_with("Slides - Deck (by meaning)"), "{text}");
    assert!(!passage.starts_with("line 0 "), "{passage}");
    assert!(passage.starts_with(lines[3].trim().trim_end_matches("...")), "{text}");
    assert!(lines[3].chars().count() <= 4 + 400 + 3, "{text}");
}

#[tokio::test]
async fn long_passages_are_cut_like_the_text() {
    let f = Fixture::new().await;
    f.screen("Slides", "Deck", &format!("what to charge {}", "word ".repeat(100)), 1).await;
    f.prepare().await;
    let answer = f.ask(&[("q", "pricing"), ("max_content_length", "20")]).await;
    let ContentItem::OCR(screen) = &answer.data[0] else { panic!() };
    assert!(screen.matched_text.as_deref().unwrap().contains("(truncated"));
}

fn model_in(dir: &std::path::Path) -> SharedMeaningModel {
    SharedMeaningModel::in_own_process(env!("CARGO_BIN_EXE_misa").into(), dir.into())
}

fn test_rows(file: &'static str) -> Vec<Vec<&'static str>> {
    file.lines().filter(|line| !line.starts_with('#')).map(|line| line.split('\t').collect()).collect()
}

/// Scores the real model through the real search, and prints what
/// `MAX_DISTANCE` is chosen from. Runs on request:
/// `MISA_MEANING_DIR=<a copy of ~/Library/Caches/misa/meaning>`.
#[tokio::test]
#[ignore = "needs the downloaded search model"]
async fn test_questions_find_their_moments_in_the_first_ten() {
    let dir = std::env::var("MISA_MEANING_DIR").unwrap();
    let f = Fixture::with_model(model_in(dir.as_ref())).await;
    let mut ids = std::collections::HashMap::new();
    for (n, row) in test_rows(include_str!("../../misa-meaning/tests/data/moments.tsv")).iter().enumerate() {
        let (minute, text) = (n as i64, row[3]);
        let moment = match row[1] {
            "call" => Moment::Clip(f.call(&[text], minute).await),
            _ => Moment::Screen(f.screen(row[2], &format!("Window {n}"), text, minute).await),
        };
        ids.insert(row[0], moment);
    }
    f.prepare().await;

    let filter = MeaningFilter {
        screens: true,
        clips: true,
        start_time: None,
        end_time: None,
        app_name: None,
        window_name: None,
    };
    let mut found = std::collections::BTreeMap::new();
    for row in test_rows(include_str!("../../misa-meaning/tests/data/questions.tsv")) {
        let (split, question, right) = (row[0], row[2], ids[row[3]]);
        let answer = f.ask(&[("q", question), ("limit", "10")]).await;
        let hit = rows(&answer).iter().any(|(moment, ..)| *moment == right);
        let score = found.entry(split).or_insert((0, 0));
        *score = (score.0 + usize::from(hit), score.1 + 1);
        if split == "tune" {
            let vector = f.model.vector(question.to_string()).await.unwrap();
            let near = f.db.nearest_meaning(&vector, &filter, 2.0, 1_000).await.unwrap();
            let place = near.iter().position(|moment| moment.moment == right).unwrap();
            let within = |far: f32| near.iter().filter(|moment| moment.distance <= far).count();
            println!(
                "tune: right moment at place {} and distance {:.3}; nearest {:.3}; moments within 0.14 to 0.28: {:?}",
                place + 1,
                near[place].distance,
                near[0].distance,
                [0.14, 0.16, 0.18, 0.20, 0.22, 0.24, 0.26, 0.28].map(within),
            );
        }
    }
    println!("right moment in the first 10: {found:?}");
    assert_eq!(found["exact"], (10, 10));
    assert!(found["held"].0 >= 18, "{found:?}");
}
