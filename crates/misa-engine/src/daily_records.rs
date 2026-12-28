//! A day's records for note jobs, read through the local API like
//! `misa timeline`.

use crate::cli::search::one_line;
use crate::local_api_client::{LocalApiClient, MomentFilter, MomentKind, MAX_RESULT_LIMIT};
use crate::routes::content::ContentItem;
use misa_time::{DateTime, Duration, Local, NaiveDate, Utc};
use futures::future::BoxFuture;
use misa_jobs::{DayText, RecordSource};
use std::collections::{BTreeMap, HashMap, HashSet};

/// A window that stays on screen with nothing new is named again after this
/// long, so the times it was in use can be told.
const SAME_WINDOW_MINUTES: i64 = 5;

/// The part of a long day's text that calls may fill, so the screen is never
/// left out entirely.
const CALLS_SHARE: f64 = 5.0 / 6.0;

/// A moment that has to be shortened keeps at least this much, header
/// included. With less room, fewer moments are kept.
const MIN_MOMENT_CHARS: usize = 400;

/// The time in front of each moment, two spaces and the line break after it.
const STAMP_CHARS: usize = 22;

/// One screen or one piece of speech, without its time.
#[derive(Clone)]
struct Moment {
    at: DateTime<Utc>,
    text: String,
}

impl Moment {
    fn chars(&self) -> usize {
        self.text.chars().count() + STAMP_CHARS
    }
}

/// The lines of a screen that were not on the same window's screen before it,
/// as one line. `GAP` stands where a line was left out, so words that were
/// apart on screen never read as one sentence.
fn new_lines(text: &str, before: &mut HashSet<String>) -> String {
    let lines: Vec<String> = text.lines().map(one_line).filter(|line| !line.is_empty()).collect();
    let mut out = String::new();
    let mut gap = false;
    for line in &lines {
        if before.contains(line) {
            gap = true;
            continue;
        }
        if !out.is_empty() {
            out.push_str(if gap { GAP } else { " " });
        }
        out.push_str(line);
        gap = false;
    }
    *before = lines.into_iter().collect();
    out
}

const GAP: &str = " \u{2026} ";

/// The most each size may have so that all of them fit in `most`. Sizes under
/// it stay whole, and the room they leave goes to the others.
fn fair_share(sizes: &[usize], most: usize) -> usize {
    let mut sorted = sizes.to_vec();
    sorted.sort_unstable();
    let mut left = most;
    for (index, size) in sorted.iter().enumerate() {
        let share = left / (sorted.len() - index);
        if *size > share {
            return share;
        }
        left -= size;
    }
    usize::MAX
}

/// Shortens `moments`, in order of time, to `most` characters. Each hour gets
/// an equal part, and so does each moment within its hour.
fn spread(moments: Vec<Moment>, most: usize) -> Vec<Moment> {
    let mut hours: BTreeMap<i64, Vec<Moment>> = BTreeMap::new();
    for moment in moments {
        hours.entry(moment.at.timestamp().div_euclid(3_600)).or_default().push(moment);
    }
    let sizes: Vec<usize> = hours.values().map(|hour| hour.iter().map(Moment::chars).sum()).collect();
    let for_hour = fair_share(&sizes, most);
    let mut kept = Vec::new();
    for (mut hour, size) in hours.into_values().zip(sizes) {
        if size > for_hour {
            // Moments that are short anyway need no more than their own size.
            let room = for_hour / MIN_MOMENT_CHARS.min(size / hour.len());
            if hour.len() > room {
                hour = (0..room).map(|index| hour[index * hour.len() / room].clone()).collect();
            }
            let sizes: Vec<usize> = hour.iter().map(Moment::chars).collect();
            let for_moment = fair_share(&sizes, for_hour);
            for moment in &mut hour {
                if moment.chars() > for_moment {
                    moment.text = moment.text.chars().take(for_moment - STAMP_CHARS).collect();
                }
            }
        }
        kept.append(&mut hour);
    }
    kept
}

/// A day's text in at most `most` characters: the calls first, then what fits
/// of the screens, both from across the whole day.
fn fit_day(calls: Vec<Moment>, screens: Vec<Moment>, most: usize) -> DayText {
    let total = |moments: &[Moment]| moments.iter().map(Moment::chars).sum::<usize>();
    let (all_calls, all_screens) = (total(&calls), total(&screens));
    let (mut kept, left_out) = if all_calls + all_screens <= most {
        ([calls, screens].concat(), None)
    } else {
        let calls = spread(calls, most - all_screens.min((most as f64 * (1.0 - CALLS_SHARE)) as usize));
        let kept_calls = total(&calls);
        let screens = spread(screens, most - kept_calls);
        let percent = |kept: usize, all: usize| (kept * 100 / all.max(1)).max(1);
        let read_calls = match all_calls {
            0 => String::new(),
            all if kept_calls == all => "Calls were read in full. ".into(),
            all => format!("About {}% of the calls was read. ", percent(kept_calls, all)),
        };
        let read_screens = match all_screens {
            0 => String::new(),
            all if total(&screens) == all => "New screen text was read in full. ".into(),
            all => format!("About {}% of the new screen text was read, from every recorded hour. ", percent(total(&screens), all)),
        };
        let said = format!("There was more recorded text than fits. {read_calls}{read_screens}");
        ([calls, screens].concat(), Some(said.trim_end().to_string()))
    };
    kept.sort_by_key(|moment| moment.at);
    let line = |moment: Moment| format!("{}  {}\n", moment.at.with_timezone(&Local).format("%Y-%m-%d %H:%M:%S"), moment.text);
    DayText { text: kept.into_iter().map(line).collect(), left_out }
}

pub struct DailyRecords(pub LocalApiClient);

impl DailyRecords {
    /// The local day, oldest first, in at most `most` characters: its calls,
    /// and the lines that changed on each window's screen.
    pub async fn text_for_day(&self, day: NaiveDate, most: usize) -> anyhow::Result<DayText> {
        let hours = (0..24).filter_map(|hour| {
            let start = day.and_hms_opt(hour, 0, 0).expect("valid hour");
            let since = start.and_local_timezone(Local).earliest()?.with_timezone(&Utc);
            Some((since, since + Duration::hours(1) - Duration::milliseconds(1)))
        });
        self.text_for_slices(hours.collect(), most).await
    }

    /// The records from `since` to `until`, in the same form as a day's.
    pub async fn text_between(&self, since: DateTime<Utc>, until: DateTime<Utc>, most: usize) -> anyhow::Result<DayText> {
        self.text_for_slices(hour_slices(since, until), most).await
    }

    /// Reads each slice in turn, an hour at most, so no single call asks
    /// for more than the API returns at once.
    async fn text_for_slices(&self, slices: Vec<(DateTime<Utc>, DateTime<Utc>)>, most: usize) -> anyhow::Result<DayText> {
        let (mut calls, mut screens) = (Vec::new(), Vec::new());
        let mut before: HashMap<(String, String), HashSet<String>> = HashMap::new();
        let mut listed: HashMap<(String, String), DateTime<Utc>> = HashMap::new();
        for (since, until) in slices {
            for item in self.moments(MomentKind::Audio, since, until).await? {
                if let ContentItem::Audio(c) = item {
                    let text = format!("audio - {}\n    {}", c.device_name, one_line(&c.transcription));
                    calls.push(Moment { at: c.timestamp, text });
                }
            }
            for item in self.moments(MomentKind::Screen, since, until).await? {
                if let ContentItem::OCR(c) = item {
                    let window = (c.app_name, c.window_name);
                    let text = new_lines(&c.text, before.entry(window.clone()).or_default());
                    let named = listed.get(&window).is_some_and(|at| c.timestamp - *at < Duration::minutes(SAME_WINDOW_MINUTES));
                    if text.is_empty() && named {
                        continue;
                    }
                    let shown = if text.is_empty() { "(same text as before)" } else { &text };
                    screens.push(Moment { at: c.timestamp, text: format!("{} - {}\n    {shown}", window.0, window.1) });
                    listed.insert(window, c.timestamp);
                }
            }
        }
        Ok(fit_day(calls, screens, most))
    }

    /// Every moment of one kind in the range, oldest first. The API returns at
    /// most `MAX_RESULT_LIMIT` a call, so a full answer is asked for again as
    /// two halves, down to one second.
    async fn moments(
        &self,
        kind: MomentKind,
        since: DateTime<Utc>,
        until: DateTime<Utc>,
    ) -> anyhow::Result<Vec<ContentItem>> {
        let mut found = Vec::new();
        let mut ranges = vec![(since, until)];
        while let Some((since, until)) = ranges.pop() {
            let filter = MomentFilter {
                since: Some(since),
                until: Some(until),
                app: None,
                kind: Some(kind),
                limit: MAX_RESULT_LIMIT,
            };
            let mut items = self.0.timeline(&filter).await?.data;
            if items.len() as u32 >= MAX_RESULT_LIMIT && until - since > Duration::seconds(1) {
                let middle = since + (until - since) / 2;
                ranges.push((middle + Duration::nanoseconds(1), until));
                ranges.push((since, middle));
                continue;
            }
            items.reverse();
            found.append(&mut items);
        }
        Ok(found)
    }
}

/// `since` to `until` as back-to-back slices of an hour at most, each
/// ending 1 ms before the next starts, the last ending at `until`.
fn hour_slices(since: DateTime<Utc>, until: DateTime<Utc>) -> Vec<(DateTime<Utc>, DateTime<Utc>)> {
    let mut slices = Vec::new();
    let mut start = since;
    while start < until {
        let end = (start + Duration::hours(1) - Duration::milliseconds(1)).min(until);
        slices.push((start, end));
        start = end + Duration::milliseconds(1);
    }
    slices
}

impl RecordSource for DailyRecords {
    fn day_records(&self, day: NaiveDate, most: usize) -> BoxFuture<'_, anyhow::Result<DayText>> {
        Box::pin(self.text_for_day(day, most))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use misa_time::TimeZone;

    fn at(ms: i64) -> DateTime<Utc> {
        Utc.timestamp_millis_opt(ms).single().unwrap()
    }

    fn moment(minute: i64, text: String) -> Moment {
        Moment { at: at(minute * 60_000), text }
    }

    fn day_of(calls: Vec<Moment>, screens: Vec<Moment>, most: usize) -> DayText {
        fit_day(calls, screens, most)
    }

    #[test]
    fn a_day_that_fits_is_kept_whole_and_in_order() {
        let day = day_of(vec![moment(5, "call".into())], vec![moment(1, "first".into()), moment(9, "last".into())], 1_000);
        let place = |word: &str| day.text.find(word).unwrap();
        assert!(place("first") < place("call") && place("call") < place("last"));
        assert_eq!(day.left_out, None);
    }

    #[test]
    fn a_long_day_keeps_its_calls_and_some_of_every_hour() {
        // The morning alone could fill the limit many times over.
        let mut screens: Vec<Moment> = (0..400).map(|i| moment(i / 2, format!("morning{i} {}", "word ".repeat(400)))).collect();
        screens.extend((0..8).map(|hour| moment(240 + hour * 60, format!("hour{hour} {}", "word ".repeat(400)))));
        let calls: Vec<Moment> = (0..50).map(|i| moment(300 + i, format!("spoken{i}."))).collect();
        let day = day_of(calls, screens, 60_000);
        assert!(day.text.chars().count() <= 60_000, "{}", day.text.chars().count());
        assert!(day.text.chars().count() > 45_000, "the room is used: {}", day.text.chars().count());
        for i in 0..50 {
            assert!(day.text.contains(&format!("spoken{i}.")), "a call was cut");
        }
        for hour in 0..8 {
            assert!(day.text.contains(&format!("hour{hour} ")), "hour {hour} is missing");
        }
        let said = day.left_out.expect("it says that text was left out");
        assert!(said.contains("Calls were read in full"), "{said}");
    }

    #[test]
    fn calls_longer_than_the_limit_are_thinned_across_the_day_and_say_so() {
        let calls: Vec<Moment> = (0..2_000).map(|i| moment(i / 2, format!("said{i}. {}", "talk ".repeat(20)))).collect();
        let day = day_of(calls, vec![moment(990, "on screen".into())], 20_000);
        assert!(day.text.chars().count() <= 20_000);
        assert!(day.text.contains("on screen"), "calls leave room for the screen");
        let minutes: Vec<i64> = (0..2_000).filter(|i| day.text.contains(&format!("said{i}. "))).map(|i| i / 2).collect();
        assert!(minutes.first().unwrap() < &60 && minutes.last().unwrap() > &940, "{minutes:?}");
        assert!(day.left_out.unwrap().contains("calls"));
    }

    #[test]
    fn a_moment_that_is_kept_has_enough_text_to_read() {
        let screens: Vec<Moment> = (0..600).map(|i| moment(i / 40, format!("m{i} {}", "word ".repeat(200)))).collect();
        let day = day_of(Vec::new(), screens, 6_000);
        for line in day.text.lines() {
            assert!(line.chars().count() + 1 >= MIN_MOMENT_CHARS, "{line}");
        }
    }

    #[test]
    fn only_lines_that_changed_since_the_windows_last_screen_are_listed() {
        let mut before = HashSet::new();
        assert_eq!(new_lines("File  Edit\nBuild failed\n\n", &mut before), "File Edit Build failed");
        assert_eq!(new_lines("File Edit\nBuild passed", &mut before), "Build passed");
        assert_eq!(new_lines("File Edit\nBuild passed", &mut before), "");
        assert_eq!(new_lines("File Edit\nBuild failed", &mut before), "Build failed", "a state that comes back is said again");
    }

    #[test]
    fn a_line_left_out_leaves_a_mark_between_its_neighbours() {
        let mut before = HashSet::from(["Rejected".to_string()]);
        assert_eq!(new_lines("Invoice 88\nRejected\nInvoice 89\nApproved", &mut before), "Invoice 88 \u{2026} Invoice 89 Approved");
    }

    #[test]
    fn short_moments_fill_the_room_too() {
        let said = |i: i64| moment(i / 7, format!("said{i}. {}", "talk ".repeat(20)));
        for most in [40_000, 200_000] {
            let day = day_of((0..3_200).map(said).collect(), Vec::new(), most);
            let used = day.text.chars().count();
            assert!(used <= most && used * 10 > most * 9, "{used} of {most}");
        }
        let one_less = day_of((0..100).map(|i| moment(i / 2, "x".repeat(128))).collect(), Vec::new(), 14_999);
        assert!(one_less.text.chars().count() > 14_500, "{}", one_less.text.chars().count());
    }

    #[test]
    fn a_range_is_read_in_back_to_back_slices_of_an_hour_at_most() {
        let hour = 3_600_000;
        let slices = hour_slices(at(0), at(2 * hour + 5));
        assert_eq!(
            slices,
            vec![(at(0), at(hour - 1)), (at(hour), at(2 * hour - 1)), (at(2 * hour), at(2 * hour + 5))]
        );
        assert_eq!(hour_slices(at(0), at(30)), vec![(at(0), at(30))]);
        assert!(hour_slices(at(5), at(5)).is_empty());
    }
}
