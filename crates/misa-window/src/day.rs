//! One recorded day: which moments show, which one is open, and what plays next.

use misa_time::{DateTime, Days, Duration, Local, NaiveDate, NaiveTime, TimeZone, Utc};
use misa_db::{DayMoment, DayMomentKind, Moment};
use std::collections::HashMap;

/// A picture stands for the screen until the next one, but not for longer than this.
const PICTURE_HOLDS: Duration = Duration::minutes(5);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Filter {
    Everything,
    Calls,
    App(String),
}

impl Filter {
    fn allows(&self, moment: &DayMoment) -> bool {
        match (self, &moment.kind) {
            (Filter::Everything, _) => true,
            (Filter::Calls, kind) => matches!(kind, DayMomentKind::Call { .. }),
            (Filter::App(wanted), DayMomentKind::Screen { app, .. }) => app == wanted,
            (Filter::App(_), DayMomentKind::Call { .. }) => false,
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Filter::Everything => "Everything",
            Filter::Calls => "Calls",
            Filter::App(app) => app,
        }
    }
}

pub struct Day {
    pub date: NaiveDate,
    moments: Vec<DayMoment>,
    filter: Filter,
    /// Positions in `moments` the filter allows.
    shown: Vec<usize>,
    /// Position in `shown`.
    open: usize,
}

/// The start of `date` and of the day after it, on this Mac's clock.
pub fn bounds_of(date: NaiveDate) -> (DateTime<Utc>, DateTime<Utc>) {
    let start = |date: NaiveDate| {
        // Where a clock change skips midnight, the day starts an hour later.
        let midnight = date.and_time(NaiveTime::MIN);
        (0..=3)
            .find_map(|hour| Local.from_local_datetime(&(midnight + Duration::hours(hour))).earliest())
            .map_or(midnight.and_utc(), |time| time.to_utc())
    };
    (start(date), start(date + Days::new(1)))
}

pub fn date_of(time: DateTime<Utc>) -> NaiveDate {
    time.with_timezone(&Local).date_naive()
}

impl Day {
    /// Opens on the last moment.
    pub fn new(date: NaiveDate, moments: Vec<DayMoment>) -> Self {
        let mut day = Self { date, moments, filter: Filter::Everything, shown: Vec::new(), open: 0 };
        day.apply_filter();
        day.open = day.shown.len().saturating_sub(1);
        day
    }

    /// Takes in what was recorded since, and keeps the filter and the open moment.
    pub fn refresh(&mut self, moments: Vec<DayMoment>) {
        let was_at_end = self.open + 1 >= self.shown.len();
        let open_at = self.open_moment().map(|moment| moment.at);
        self.moments = moments;
        self.apply_filter();
        self.open = match open_at {
            Some(time) if !was_at_end => self.nearest(time),
            _ => self.shown.len().saturating_sub(1),
        };
    }

    fn apply_filter(&mut self) {
        self.shown = (0..self.moments.len()).filter(|&ix| self.filter.allows(&self.moments[ix])).collect();
    }

    pub fn filter(&self) -> &Filter {
        &self.filter
    }

    /// Shows only what `filter` allows, and opens the moment nearest to the one
    /// that was open.
    pub fn set_filter(&mut self, filter: Filter) {
        let time = self.open_moment().map(|moment| moment.at);
        self.filter = filter;
        self.apply_filter();
        self.open = time.map_or(0, |time| self.nearest(time));
    }

    /// Every filter that finds something, with its number of moments: all, calls,
    /// then the apps from most to least used.
    pub fn filters(&self) -> Vec<(Filter, usize)> {
        let mut apps: HashMap<&str, usize> = HashMap::new();
        let mut calls = 0;
        for moment in &self.moments {
            match &moment.kind {
                DayMomentKind::Screen { app, .. } if !app.is_empty() => *apps.entry(app).or_default() += 1,
                DayMomentKind::Screen { .. } => {}
                DayMomentKind::Call { .. } => calls += 1,
            }
        }
        let mut apps: Vec<_> = apps.into_iter().map(|(app, n)| (Filter::App(app.to_string()), n)).collect();
        apps.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.name().cmp(b.0.name())));
        let mut filters = vec![(Filter::Everything, self.moments.len())];
        filters.extend((calls > 0).then_some((Filter::Calls, calls)));
        filters.extend(apps);
        filters
    }

    pub fn len(&self) -> usize {
        self.shown.len()
    }

    pub fn is_empty(&self) -> bool {
        self.shown.is_empty()
    }

    pub fn moment(&self, position: usize) -> Option<&DayMoment> {
        self.shown.get(position).map(|&ix| &self.moments[ix])
    }

    pub fn shown(&self) -> impl Iterator<Item = &DayMoment> {
        self.shown.iter().map(|&ix| &self.moments[ix])
    }

    pub fn open_position(&self) -> usize {
        self.open
    }

    pub fn open_moment(&self) -> Option<&DayMoment> {
        self.moment(self.open)
    }

    pub fn open(&mut self, position: usize) {
        self.open = position.min(self.shown.len().saturating_sub(1));
    }

    /// Moves to a neighbour. False at the end of the day.
    pub fn step(&mut self, forward: bool) -> bool {
        let next = if forward { self.open + 1 } else { self.open.wrapping_sub(1) };
        let moves = next < self.shown.len();
        if moves {
            self.open = next;
        }
        moves
    }

    /// Opens `wanted`, showing everything again when the filter hides it.
    pub fn open_the(&mut self, wanted: Moment) -> bool {
        let Some(ix) = self.moments.iter().position(|moment| moment.holds(wanted)) else {
            return false;
        };
        if !self.filter.allows(&self.moments[ix]) {
            self.filter = Filter::Everything;
            self.apply_filter();
        }
        self.open = self.shown.partition_point(|&shown| shown < ix);
        true
    }

    /// Moves on after a call part that ended at `end`. The screens recorded
    /// while it played were shown with it.
    pub fn step_past_call(&mut self, end: DateTime<Utc>) -> bool {
        let next = self.shown.iter().enumerate().skip(self.open + 1).find(|(_, ix)| {
            let moment = &self.moments[**ix];
            moment.at >= end || matches!(moment.kind, DayMomentKind::Call { .. })
        });
        next.map(|(position, _)| self.open = position).is_some()
    }

    /// The position of the shown moment nearest to `time`.
    pub fn nearest(&self, time: DateTime<Utc>) -> usize {
        let after = self.shown.partition_point(|&ix| self.moments[ix].at < time);
        let away = |position: usize| self.moment(position).map(|moment| (moment.at - time).abs());
        match (after.checked_sub(1), away(after)) {
            (Some(before), Some(gap)) if away(before).is_some_and(|other| other > gap) => after,
            (Some(before), _) => before,
            (None, _) => 0,
        }
    }

    /// The first and last time of the day, whatever the filter.
    pub fn span(&self) -> Option<(DateTime<Utc>, DateTime<Utc>)> {
        Some((self.moments.first()?.at, self.moments.last()?.at))
    }

    /// The picture that shows the screen `into_call` after the open moment began.
    pub fn picture(&self, into_call: Duration) -> Option<i64> {
        let open = self.open_moment()?;
        if let DayMomentKind::Screen { id, .. } = open.kind {
            return Some(id);
        }
        let time = open.at + into_call;
        let until = self.moments.partition_point(|moment| moment.at <= time);
        self.moments[..until].iter().rev().find_map(|moment| match moment.kind {
            DayMomentKind::Screen { id, .. } if time - moment.at <= PICTURE_HOLDS => Some(id),
            _ => None,
        })
    }

    /// The pictures of the shown moments next to the open one, nearest first.
    pub fn pictures_ahead(&self, forward: bool, count: usize) -> Vec<i64> {
        let step = |distance: usize| match forward {
            true => self.open.checked_add(distance),
            false => self.open.checked_sub(distance),
        };
        (1..=count)
            .map_while(step)
            .filter_map(|position| match self.moment(position)?.kind {
                DayMomentKind::Screen { id, .. } => Some(id),
                DayMomentKind::Call { .. } => None,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(second: i64) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 1, 5, 9, 0, 0).unwrap() + Duration::seconds(second)
    }

    fn screen(id: i64, app: &str, second: i64) -> DayMoment {
        DayMoment { at: at(second), kind: DayMomentKind::Screen { id, app: app.into(), title: String::new() } }
    }

    fn call(id: i64, second: i64) -> DayMoment {
        DayMoment { at: at(second), kind: DayMomentKind::Call { clips: vec![id] } }
    }

    fn day() -> Day {
        Day::new(
            date_of(at(0)),
            vec![
                screen(1, "Mail", 0),
                screen(2, "Notes", 10),
                call(9, 20),
                screen(3, "Notes", 30),
                screen(4, "Notes", 45),
                call(10, 50),
                screen(5, "Mail", 90),
            ],
        )
    }

    #[test]
    fn opens_on_the_last_moment_and_stops_at_both_ends() {
        let mut day = day();
        assert_eq!(day.open_position(), 6);
        assert!(!day.step(true));
        day.open(0);
        assert!(!day.step(false));
        assert!(day.step(true));
        assert_eq!(day.open_position(), 1);
        let mut empty = Day::new(day.date, vec![]);
        assert!(!empty.step(true) && !empty.step(false) && empty.open_moment().is_none());
        assert_eq!((empty.picture(Duration::zero()), empty.span(), empty.nearest(at(0))), (None, None, 0));
    }

    #[test]
    fn a_filter_keeps_the_nearest_moment_open() {
        let mut day = day();
        day.open(5);
        day.set_filter(Filter::App("Notes".into()));
        assert_eq!(day.len(), 3);
        assert_eq!(day.open_moment(), Some(&screen(4, "Notes", 45)));
        day.set_filter(Filter::Calls);
        assert_eq!(day.shown().cloned().collect::<Vec<_>>(), [call(9, 20), call(10, 50)]);
        day.set_filter(Filter::App("Gone".into()));
        assert!(day.is_empty() && day.open_moment().is_none());

        let app = |name: &str| Filter::App(name.into());
        assert_eq!(
            day.filters(),
            [(Filter::Everything, 7), (Filter::Calls, 2), (app("Notes"), 3), (app("Mail"), 2)]
        );
    }

    #[test]
    fn a_found_moment_opens_even_when_the_filter_hides_it() {
        let mut day = day();
        day.set_filter(Filter::App("Mail".into()));
        assert!(day.open_the(Moment::Screen(5)));
        assert_eq!((day.filter().name(), day.open_position()), ("Mail", 1));
        assert!(day.open_the(Moment::Clip(10)));
        assert_eq!((day.filter().name(), day.open_position()), ("Everything", 5));
        assert!(!day.open_the(Moment::Screen(99)));
        assert_eq!(day.open_position(), 5);
    }

    #[test]
    fn a_call_shows_the_screen_of_the_same_time() {
        let mut day = day();
        day.open(2);
        assert_eq!(day.picture(Duration::zero()), Some(2));
        assert_eq!(day.picture(Duration::seconds(10)), Some(3));
        assert_eq!(day.picture(Duration::seconds(29)), Some(4));
        assert_eq!(Day::new(day.date, vec![call(1, 0)]).picture(Duration::zero()), None);
        let long_ago = vec![screen(1, "Mail", 0), call(1, 301)];
        assert_eq!(Day::new(day.date, long_ago).picture(Duration::zero()), None);
    }

    #[test]
    fn playing_goes_from_one_call_part_to_the_next_without_repeating_screens() {
        let mut day = day();
        day.open(2);
        assert!(day.step_past_call(at(52)));
        assert_eq!(day.open_moment(), Some(&call(10, 50)));
        assert!(day.step_past_call(at(80)));
        assert_eq!(day.open_moment(), Some(&screen(5, "Mail", 90)));
        assert!(!day.step_past_call(at(120)));
    }

    #[test]
    fn the_nearest_moment_to_a_time() {
        let day = day();
        for (time, position) in [(-50, 0), (4, 0), (6, 1), (37, 3), (38, 4), (500, 6)] {
            assert_eq!(day.nearest(at(time)), position, "{time}");
        }
    }

    #[test]
    fn pictures_ahead_follow_the_direction() {
        let mut day = day();
        day.open(3);
        assert_eq!(day.pictures_ahead(true, 3), [4, 5]);
        assert_eq!(day.pictures_ahead(false, 9), [2, 1]);
    }

    #[test]
    fn new_moments_keep_the_open_one_unless_it_was_the_last() {
        let mut later = day().moments;
        later.push(screen(6, "Mail", 100));
        let mut day = day();
        day.open(1);
        day.refresh(later.clone());
        assert_eq!((day.len(), day.open_position()), (8, 1));
        day.open(7);
        later.push(screen(7, "Mail", 110));
        day.refresh(later);
        assert_eq!(day.open_position(), 8);
    }

    #[test]
    fn a_day_ends_where_the_next_begins() {
        let date = NaiveDate::from_ymd_opt(2026, 3, 29).unwrap();
        let (start, end) = bounds_of(date);
        assert_eq!(end, bounds_of(date + Days::new(1)).0);
        assert_eq!((date_of(start), date_of(end)), (date, date + Days::new(1)));
    }
}
