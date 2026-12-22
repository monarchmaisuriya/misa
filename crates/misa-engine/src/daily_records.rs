//! A day's records for note jobs, read through the local API like
//! `misa timeline`.

use crate::cli::search::{one_line, snippet};
use crate::local_api_client::{LocalApiClient, MomentFilter, MomentKind, MAX_RESULT_LIMIT};
use crate::routes::content::ContentItem;
use misa_time::{DateTime, Duration, Local, NaiveDate, Utc};
use futures::future::BoxFuture;
use misa_jobs::RecordSource;
use std::collections::HashMap;

/// A window that stays on screen is listed again after this long.
const SAME_WINDOW_MINUTES: i64 = 5;

pub struct DailyRecords(pub LocalApiClient);

impl DailyRecords {
    /// The local day, oldest first. Calls are kept word for word. A screen
    /// moment is a short preview, and each window is listed at most once every
    /// `SAME_WINDOW_MINUTES`, so a busy screen leaves room for the whole day.
    pub async fn text_for_day(&self, day: NaiveDate) -> anyhow::Result<String> {
        let mut lines: Vec<(DateTime<Utc>, String)> = Vec::new();
        let mut last_listed: HashMap<String, DateTime<Utc>> = HashMap::new();
        for hour in 0..24 {
            let start = day.and_hms_opt(hour, 0, 0).expect("valid hour");
            let Some(since) = start.and_local_timezone(Local).earliest() else {
                continue;
            };
            let since = since.with_timezone(&Utc);
            let until = since + Duration::hours(1) - Duration::milliseconds(1);
            for item in self.moments(MomentKind::Audio, since, until).await? {
                if let ContentItem::Audio(c) = item {
                    let line = format!("audio - {}\n    {}\n", c.device_name, one_line(&c.transcription));
                    lines.push((c.timestamp, line));
                }
            }
            for item in self.moments(MomentKind::Screen, since, until).await? {
                if let ContentItem::OCR(c) = item {
                    let window = format!("{} - {}", c.app_name, c.window_name);
                    let listed = last_listed.get(&window);
                    if listed.is_some_and(|at| c.timestamp - *at < Duration::minutes(SAME_WINDOW_MINUTES)) {
                        continue;
                    }
                    lines.push((c.timestamp, format!("{window}\n    {}\n", snippet(&c.text, None))));
                    last_listed.insert(window, c.timestamp);
                }
            }
        }
        lines.sort_by_key(|(at, _)| *at);
        Ok(lines
            .into_iter()
            .map(|(at, line)| format!("{}  {line}", at.with_timezone(&Local).format("%Y-%m-%d %H:%M:%S")))
            .collect())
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

impl RecordSource for DailyRecords {
    fn day_records(&self, day: NaiveDate) -> BoxFuture<'_, anyhow::Result<String>> {
        Box::pin(self.text_for_day(day))
    }
}
