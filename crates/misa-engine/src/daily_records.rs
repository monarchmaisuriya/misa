//! A day's records for note jobs, read through the local API like
//! `misa timeline`.

use crate::cli::search::format_moments_text;
use crate::local_api_client::{LocalApiClient, MomentFilter, MAX_RESULT_LIMIT};
use chrono::{Local, NaiveDate, Utc};
use futures::future::BoxFuture;
use misa_jobs::RecordSource;

pub struct DailyRecords(pub LocalApiClient);

impl DailyRecords {
    /// One local hour at a time, oldest first. The API returns at most
    /// `MAX_RESULT_LIMIT` moments a call and newest first, so an hour with
    /// more keeps its latest moments and says that some were left out.
    pub async fn text_for_day(&self, day: NaiveDate) -> anyhow::Result<String> {
        let mut out = String::new();
        for hour in 0..24 {
            let start = day.and_hms_opt(hour, 0, 0).expect("valid hour");
            let Some(since) = start.and_local_timezone(Local).earliest() else {
                continue;
            };
            let until = since + chrono::Duration::hours(1) - chrono::Duration::milliseconds(1);
            let filter = MomentFilter {
                since: Some(since.with_timezone(&Utc)),
                until: Some(until.with_timezone(&Utc)),
                app: None,
                kind: None,
                limit: MAX_RESULT_LIMIT,
            };
            let mut items = self.0.timeline(&filter).await?.data;
            if items.len() as u32 >= MAX_RESULT_LIMIT {
                out.push_str(&format!(
                    "[earlier moments between {:02}:00 and {:02}:00 were left out]\n",
                    hour,
                    hour + 1
                ));
            }
            items.reverse();
            out.push_str(&format_moments_text(&items, None));
        }
        Ok(out)
    }
}

impl RecordSource for DailyRecords {
    fn day_records(&self, day: NaiveDate) -> BoxFuture<'_, anyhow::Result<String>> {
        Box::pin(self.text_for_day(day))
    }
}
