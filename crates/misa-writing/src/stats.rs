//! Decides how writing-help events are counted per day and how many days
//! of counts are kept.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

pub const KEEP_DAYS: usize = 90;

#[derive(Default, Clone, Serialize, Deserialize, PartialEq, Debug)]
#[serde(default)]
pub struct Day {
    pub shown: u64,
    pub accepted: u64,
    pub words_accepted: u64,
    pub typos_fixed: u64,
    pub snippets_expanded: u64,
    pub emoji_inserted: u64,
    pub actions_run: u64,
    pub wait_ms_total: u64,
    pub waits: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Shown { wait_ms: u64 },
    Accepted { words: u64 },
    TypoFixed,
    SnippetExpanded,
    EmojiInserted,
    ActionRun,
}

#[derive(Default, Clone, Serialize, Deserialize, PartialEq, Debug)]
#[serde(default)]
pub struct Stats {
    pub days: BTreeMap<String, Day>,
}

fn is_day_key(day: &str) -> bool {
    day.len() == 10
        && day.bytes().enumerate().all(|(index, byte)| match index {
            4 | 7 => byte == b'-',
            _ => byte.is_ascii_digit(),
        })
}

impl Day {
    fn add(&mut self, other: &Day) {
        self.shown = self.shown.saturating_add(other.shown);
        self.accepted = self.accepted.saturating_add(other.accepted);
        self.words_accepted = self.words_accepted.saturating_add(other.words_accepted);
        self.typos_fixed = self.typos_fixed.saturating_add(other.typos_fixed);
        self.snippets_expanded = self.snippets_expanded.saturating_add(other.snippets_expanded);
        self.emoji_inserted = self.emoji_inserted.saturating_add(other.emoji_inserted);
        self.actions_run = self.actions_run.saturating_add(other.actions_run);
        self.wait_ms_total = self.wait_ms_total.saturating_add(other.wait_ms_total);
        self.waits = self.waits.saturating_add(other.waits);
    }
}

impl Stats {
    pub fn record(&mut self, day: &str, event: Event) {
        if !is_day_key(day) {
            return;
        }
        let none = Day::default();
        let counted = match event {
            Event::Shown { wait_ms } => Day { shown: 1, wait_ms_total: wait_ms, waits: 1, ..none },
            Event::Accepted { words } => Day { accepted: 1, words_accepted: words, ..none },
            Event::TypoFixed => Day { typos_fixed: 1, ..none },
            Event::SnippetExpanded => Day { snippets_expanded: 1, ..none },
            Event::EmojiInserted => Day { emoji_inserted: 1, ..none },
            Event::ActionRun => Day { actions_run: 1, ..none },
        };
        self.days.entry(day.to_string()).or_default().add(&counted);
        // Keys sort by date, so the first key is the oldest day.
        while self.days.len() > KEEP_DAYS {
            self.days.pop_first();
        }
    }

    pub fn total(&self) -> Day {
        let mut total = Day::default();
        for day in self.days.values() {
            total.add(day);
        }
        total
    }

    pub fn average_wait_ms(&self) -> Option<u64> {
        let total = self.total();
        total.wait_ms_total.checked_div(total.waits)
    }

    pub fn clear(&mut self) {
        self.days.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: &str = "2026-12-25";

    #[test]
    fn record_adds_each_event_to_its_counter() {
        let mut stats = Stats::default();
        stats.record(DAY, Event::Shown { wait_ms: 100 });
        stats.record(DAY, Event::Shown { wait_ms: 200 });
        stats.record(DAY, Event::Accepted { words: 3 });
        stats.record(DAY, Event::TypoFixed);
        stats.record(DAY, Event::SnippetExpanded);
        stats.record(DAY, Event::EmojiInserted);
        stats.record(DAY, Event::ActionRun);
        let expected = Day {
            shown: 2,
            accepted: 1,
            words_accepted: 3,
            typos_fixed: 1,
            snippets_expanded: 1,
            emoji_inserted: 1,
            actions_run: 1,
            wait_ms_total: 300,
            waits: 2,
        };
        assert_eq!(stats.days.get(DAY), Some(&expected));
        assert_eq!(stats.days.len(), 1);
    }

    #[test]
    fn record_ignores_a_day_that_is_not_four_two_two_digits() {
        let mut stats = Stats::default();
        let long = "2".repeat(100_000);
        for day in ["", "2026-1-05", "abcd-ef-gh", "2026-12-250", "2026/12/25", " 2026-12-25", "２０２６-12-25", "{}%", "שלום-12-25", long.as_str()] {
            stats.record(day, Event::TypoFixed);
        }
        assert!(stats.days.is_empty());
    }

    #[test]
    fn record_keeps_only_the_latest_days() {
        let mut stats = Stats::default();
        for month in 1..=4 {
            for day in 1..=25 {
                stats.record(&format!("2026-{month:02}-{day:02}"), Event::ActionRun);
            }
        }
        assert_eq!(stats.days.len(), KEEP_DAYS);
        assert_eq!(stats.days.keys().next().map(String::as_str), Some("2026-01-11"));
        stats.record("2020-01-01", Event::ActionRun);
        assert!(!stats.days.contains_key("2020-01-01"));
        assert_eq!(stats.days.len(), KEEP_DAYS);
    }

    #[test]
    fn additions_saturate() {
        let mut stats = Stats::default();
        stats.record(DAY, Event::Shown { wait_ms: u64::MAX });
        stats.record(DAY, Event::Shown { wait_ms: 5 });
        stats.record(DAY, Event::Accepted { words: u64::MAX });
        stats.record(DAY, Event::Accepted { words: u64::MAX });
        stats.record("2026-12-26", Event::Accepted { words: u64::MAX });
        assert_eq!(stats.days[DAY].wait_ms_total, u64::MAX);
        assert_eq!(stats.days[DAY].words_accepted, u64::MAX);
        assert_eq!(stats.total().words_accepted, u64::MAX);
        assert_eq!(stats.total().accepted, 3);
    }

    #[test]
    fn total_sums_all_days() {
        let mut stats = Stats::default();
        assert_eq!(stats.total(), Day::default());
        stats.record("2026-12-24", Event::Shown { wait_ms: 100 });
        stats.record(DAY, Event::Shown { wait_ms: 200 });
        stats.record(DAY, Event::EmojiInserted);
        let total = stats.total();
        assert_eq!((total.shown, total.waits, total.wait_ms_total, total.emoji_inserted), (2, 2, 300, 1));
    }

    #[test]
    fn average_wait_needs_at_least_one_wait() {
        let mut stats = Stats::default();
        assert_eq!(stats.average_wait_ms(), None);
        stats.record(DAY, Event::TypoFixed);
        assert_eq!(stats.average_wait_ms(), None);
        stats.record("2026-12-24", Event::Shown { wait_ms: 100 });
        stats.record(DAY, Event::Shown { wait_ms: 201 });
        assert_eq!(stats.average_wait_ms(), Some(150));
    }

    #[test]
    fn clear_removes_every_day() {
        let mut stats = Stats::default();
        stats.record(DAY, Event::TypoFixed);
        stats.clear();
        assert_eq!(stats, Stats::default());
    }

    #[test]
    fn stored_days_with_missing_fields_still_load() {
        let stats: Stats = serde_json::from_str(r#"{"days":{"2026-12-25":{"shown":2}}}"#).expect("parses");
        assert_eq!(stats.days[DAY], Day { shown: 2, ..Day::default() });
        assert_eq!(serde_json::from_str::<Stats>("{}").expect("parses"), Stats::default());
        let json = serde_json::to_string(&stats).expect("serialises");
        assert_eq!(serde_json::from_str::<Stats>(&json).expect("parses"), stats);
    }
}
