//! How chrono 0.4.44's Unix `Local` reads a zone and turns times into offsets,
//! ported step for step so every answer stays the same, quirks included.
//!
//! - A zone comes from a zone file (TZif, RFC 8536), checked exactly as chrono
//!   checks it, or from a TZ rule string.
//! - An instant gets its offset from the listed clock changes (after leap
//!   seconds are applied), and after the last change from the rule.
//! - A wall-clock time gets its offsets from the listed changes, and after the
//!   last one from chrono's own branch table, which picks the branch by
//!   comparing only the months of the two yearly changes.
//!
//! Adapted from chrono 0.4.44 `src/offset/local/tz_info/{timezone,rule,parser}.rs`
//! (MIT or Apache-2.0, Copyright (c) 2014--2026, Kang Seonghoon and contributors).

use crate::offset::MappedLocalTime;
use core::cmp::Ordering;

/// A zone as chrono's local lookup sees it. Offsets are seconds east of UTC.
pub(crate) struct ZoneRules {
    /// Listed clock changes: the instant (counting leap seconds), and the index
    /// of the time type after it.
    changes: Vec<(i64, usize)>,
    /// The zone's time types; the first one applies before the first change.
    types: Vec<TimeType>,
    /// Leap seconds: the instant (counting leap seconds) and the total correction.
    leap_seconds: Vec<(i64, i32)>,
    /// The rule for times after the last listed change.
    rule: Option<Rule>,
}

/// chrono's `LocalTimeType`: an offset, whether it is summer time, and a name.
#[derive(Clone, Debug, PartialEq)]
struct TimeType {
    offset: i32,
    is_dst: bool,
    name: Option<Vec<u8>>,
}

impl TimeType {
    /// chrono's `LocalTimeType::new`: names have 3 to 7 of `[0-9A-Za-z+-]`.
    fn new(offset: i32, is_dst: bool, name: Option<&[u8]>) -> Option<TimeType> {
        let allowed = |b: &u8| b.is_ascii_alphanumeric() || *b == b'+' || *b == b'-';
        let valid = |name: &[u8]| (3..=7).contains(&name.len()) && name.iter().all(allowed);
        if offset == i32::MIN || name.is_some_and(|name| !valid(name)) {
            return None;
        }
        Some(TimeType { offset, is_dst, name: name.map(<[u8]>::to_vec) })
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Rule {
    Fixed(TimeType),
    Alternate { std: TimeType, dst: TimeType, start: RuleDay, start_time: i32, end: RuleDay, end_time: i32 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum RuleDay {
    /// `Jn`: day 1 to 365, never counting February 29.
    Julian1WithoutLeap(u16),
    /// `n`: day 0 to 365, counting February 29.
    Julian0WithLeap(u16),
    /// `Mm.w.d`: weekday `d` (0 is Sunday) of week `w` (5 is the last) of month `m`.
    MonthWeekday { month: u8, week: u8, week_day: u8 },
}

const SECONDS_PER_28_DAYS: i64 = 28 * SECONDS_PER_DAY;

impl ZoneRules {
    /// chrono's `TimeZone::new`: keeps the zone only when `validate` accepts it.
    fn new(
        changes: Vec<(i64, usize)>,
        types: Vec<TimeType>,
        leap_seconds: Vec<(i64, i32)>,
        rule: Option<Rule>,
    ) -> Option<ZoneRules> {
        let zone = ZoneRules { changes, types, leap_seconds, rule };
        zone.validate()?;
        Some(zone)
    }

    /// UTC, with no clock changes.
    pub(crate) fn utc() -> ZoneRules {
        ZoneRules {
            changes: Vec::new(),
            types: vec![TimeType { offset: 0, is_dst: false, name: None }],
            leap_seconds: Vec::new(),
            rule: None,
        }
    }

    /// A `TZ` rule string, read the way chrono reads one (no RFC 8536 extensions).
    pub(crate) fn from_rule_string(rule: &str) -> Option<ZoneRules> {
        let rule = parse_rule(rule.as_bytes(), false)?;
        let types = match &rule {
            Rule::Fixed(fixed) => vec![fixed.clone()],
            Rule::Alternate { std, dst, .. } => vec![std.clone(), dst.clone()],
        };
        ZoneRules::new(Vec::new(), types, Vec::new(), Some(rule))
    }

    /// chrono's `parser::parse`: TZif data, with the 64-bit block for version 2
    /// and 3 files, and the footer rule, with extensions only for version 3.
    pub(crate) fn from_zone_file(bytes: &[u8]) -> Option<ZoneRules> {
        let mut c = Cursor(bytes);
        let first = Block::read(&mut c, 4)?;
        let (block, footer) = match first.version {
            0 => match c.0.is_empty() {
                true => (first, None),
                false => return None,
            },
            _ => (Block::read(&mut c, 8)?, Some(c.0)),
        };

        let mut changes = Vec::with_capacity(block.transition_types.len());
        for (time, &index) in block.transition_times.chunks_exact(block.time_size).zip(block.transition_types) {
            changes.push((block.time(time)?, usize::from(index)));
        }

        let mut types = Vec::new();
        for record in block.time_types.chunks_exact(6) {
            let offset = i32::from_be_bytes(record[..4].try_into().ok()?);
            let is_dst = match record[4] {
                0 => false,
                1 => true,
                _ => return None,
            };
            let at = usize::from(record[5]);
            if at >= block.names.len() {
                return None;
            }
            let length = block.names[at..].iter().position(|&b| b == 0)?;
            let name = &block.names[at..at + length];
            types.push(TimeType::new(offset, is_dst, (!name.is_empty()).then_some(name))?);
        }

        let mut leap_seconds = Vec::new();
        for record in block.leap_seconds.chunks_exact(block.time_size + 4) {
            let correction = i32::from_be_bytes(record[block.time_size..].try_into().ok()?);
            leap_seconds.push((block.time(&record[..block.time_size])?, correction));
        }

        let std_walls = block.std_walls.iter().copied().chain(core::iter::repeat(0));
        let ut_locals = block.ut_locals.iter().copied().chain(core::iter::repeat(0));
        if std_walls.zip(ut_locals).take(block.type_count).any(|pair| pair == (0, 1)) {
            return None;
        }

        let rule = match footer {
            None => None,
            Some(footer) => {
                let footer = core::str::from_utf8(footer).ok()?;
                if !(footer.starts_with('\n') && footer.ends_with('\n')) {
                    return None;
                }
                let rule = footer.trim_matches(|c: char| c.is_ascii_whitespace());
                if rule.starts_with(':') || rule.contains('\0') {
                    return None;
                }
                match rule.is_empty() {
                    true => None,
                    false => Some(parse_rule(rule.as_bytes(), block.version == b'3')?),
                }
            }
        };
        ZoneRules::new(changes, types, leap_seconds, rule)
    }

    /// chrono's `TimeZoneRef::validate`.
    fn validate(&self) -> Option<()> {
        if self.types.is_empty() {
            return None;
        }
        for (i, &(at, index)) in self.changes.iter().enumerate() {
            if index >= self.types.len() {
                return None;
            }
            if matches!(self.changes.get(i + 1), Some(&(next, _)) if at >= next) {
                return None;
            }
        }
        if let Some(&(at, correction)) = self.leap_seconds.first() {
            if !(at >= 0 && correction.saturating_abs() == 1) {
                return None;
            }
        }
        for pair in self.leap_seconds.windows(2) {
            let ((at0, correction0), (at1, correction1)) = (pair[0], pair[1]);
            let step = correction1.saturating_sub(correction0).saturating_abs();
            if !(at1.saturating_sub(at0) >= SECONDS_PER_28_DAYS - 1 && step == 1) {
                return None;
            }
        }
        // The rule must agree with the last listed change.
        let (Some(rule), Some(&(last_at, last_index))) = (&self.rule, self.changes.last()) else {
            return Some(());
        };
        let last = &self.types[last_index];
        let from_rule = rule.time_type_at(self.unix_leap_time_to_unix_time(last_at)?)?;
        (last.offset == from_rule.offset && last.is_dst == from_rule.is_dst && last.name == from_rule.name)
            .then_some(())
    }

    /// The offset at the instant `unix_time` (seconds since 1970 UTC), as
    /// chrono's `TimeZoneRef::find_local_time_type` gives it. `None` where
    /// chrono returns an error: arithmetic overflow, or a rule year out of range.
    pub(crate) fn offset_at_utc(&self, unix_time: i64) -> Option<i32> {
        Some(self.time_type_at_utc(unix_time)?.offset)
    }

    fn time_type_at_utc(&self, unix_time: i64) -> Option<&TimeType> {
        let Some(&(last_at, last_index)) = self.changes.last() else {
            return match &self.rule {
                Some(rule) => rule.time_type_at(unix_time),
                None => Some(&self.types[0]),
            };
        };
        let leap_time = self.unix_time_to_unix_leap_time(unix_time)?;
        if leap_time >= last_at {
            // Without a rule chrono keeps the last listed offset, as older
            // macOS zone files have no footer.
            return match &self.rule {
                Some(rule) => rule.time_type_at(unix_time),
                None => Some(&self.types[last_index]),
            };
        }
        let index = match self.changes.binary_search_by_key(&leap_time, |&(at, _)| at) {
            Ok(x) => x + 1,
            Err(x) => x,
        };
        Some(&self.types[if index > 0 { self.changes[index - 1].1 } else { 0 }])
    }

    fn unix_time_to_unix_leap_time(&self, unix_time: i64) -> Option<i64> {
        let mut leap_time = unix_time;
        for &(at, correction) in &self.leap_seconds {
            if leap_time < at {
                break;
            }
            leap_time = unix_time.checked_add(i64::from(correction))?;
        }
        Some(leap_time)
    }

    fn unix_leap_time_to_unix_time(&self, leap_time: i64) -> Option<i64> {
        if leap_time == i64::MIN {
            return None;
        }
        let index = match self.leap_seconds.binary_search_by_key(&(leap_time - 1), |&(at, _)| at) {
            Ok(x) => x + 1,
            Err(x) => x,
        };
        let correction = if index > 0 { self.leap_seconds[index - 1].1 } else { 0 };
        leap_time.checked_sub(i64::from(correction))
    }

    /// The offsets the wall-clock time `wall` (read as if it were UTC, in whole
    /// seconds, in calendar year `year`) can have.
    pub(crate) fn offsets_at(&self, wall: i64, year: i32) -> MappedLocalTime<i32> {
        let ordered = |a: i32, b: i32| {
            if a < b { MappedLocalTime::Ambiguous(a, b) } else { MappedLocalTime::Ambiguous(b, a) }
        };
        let mut before = self.types[0].offset;
        for &(at, index) in &self.changes {
            let after = self.types[index].offset;
            // Where the wall clock is just before the change, and just after it.
            let start = at + i64::from(before);
            let end = at + i64::from(after);
            match start.cmp(&end) {
                Ordering::Greater => {
                    if wall < end {
                        return MappedLocalTime::Single(before);
                    } else if wall <= start {
                        return ordered(before, after);
                    }
                }
                Ordering::Equal => {
                    if wall < start {
                        return MappedLocalTime::Single(before);
                    } else if wall == end {
                        return ordered(before, after);
                    }
                }
                Ordering::Less => {
                    if wall <= start {
                        return MappedLocalTime::Single(before);
                    } else if wall < end {
                        return MappedLocalTime::None;
                    } else if wall == end {
                        return MappedLocalTime::Single(after);
                    }
                }
            }
            before = after;
        }
        match &self.rule {
            None => MappedLocalTime::Single(before),
            Some(Rule::Fixed(fixed)) => MappedLocalTime::Single(fixed.offset),
            Some(Rule::Alternate { std, dst, start, start_time, end, end_time }) => alternate_offsets_at(
                wall,
                year,
                std.offset,
                dst.offset,
                (*start, *start_time),
                (*end, *end_time),
            ),
        }
    }
}

/// One TZif header and its data blocks, as chrono's parser `State` holds them.
struct Block<'a> {
    version: u8,
    time_size: usize,
    type_count: usize,
    transition_times: &'a [u8],
    transition_types: &'a [u8],
    time_types: &'a [u8],
    names: &'a [u8],
    leap_seconds: &'a [u8],
    std_walls: &'a [u8],
    ut_locals: &'a [u8],
}

impl<'a> Block<'a> {
    fn read(c: &mut Cursor<'a>, time_size: usize) -> Option<Block<'a>> {
        if c.take(4)? != b"TZif" {
            return None;
        }
        let version = match c.take(1)?[0] {
            version @ (0 | b'2' | b'3') => version,
            _ => return None,
        };
        c.take(15)?;
        let mut counts = [0usize; 6];
        for count in &mut counts {
            *count = u32::from_be_bytes(c.take(4)?.try_into().ok()?) as usize;
        }
        let [ut_local_count, std_wall_count, leap_count, transition_count, type_count, char_count] = counts;
        if !(type_count != 0
            && char_count != 0
            && (ut_local_count == 0 || ut_local_count == type_count)
            && (std_wall_count == 0 || std_wall_count == type_count))
        {
            return None;
        }
        Some(Block {
            version,
            time_size,
            type_count,
            transition_times: c.take(transition_count * time_size)?,
            transition_types: c.take(transition_count)?,
            time_types: c.take(type_count * 6)?,
            names: c.take(char_count)?,
            leap_seconds: c.take(leap_count * (time_size + 4))?,
            std_walls: c.take(std_wall_count)?,
            ut_locals: c.take(ut_local_count)?,
        })
    }

    /// chrono's `State::parse_time`: 32-bit for version 1 headers, else 64-bit.
    fn time(&self, bytes: &[u8]) -> Option<i64> {
        match self.version {
            0 => Some(i64::from(i32::from_be_bytes(bytes.get(..4)?.try_into().ok()?))),
            _ => Some(i64::from_be_bytes(bytes.try_into().ok()?)),
        }
    }
}

impl Rule {
    /// chrono's `TransitionRule::find_local_time_type`.
    fn time_type_at(&self, unix_time: i64) -> Option<&TimeType> {
        let (std, dst, start, start_time, end, end_time) = match self {
            Rule::Fixed(fixed) => return Some(fixed),
            Rule::Alternate { std, dst, start, start_time, end, end_time } => {
                (std, dst, start, start_time, end, end_time)
            }
        };
        let start_in_utc = i64::from(*start_time) - i64::from(std.offset);
        let end_in_utc = i64::from(*end_time) - i64::from(dst.offset);
        let year = utc_year(unix_time)?;
        if !(i32::MIN + 2..=i32::MAX - 2).contains(&year) {
            return None;
        }
        let start_at = |year: i32| start.unix_time(year) + start_in_utc;
        let end_at = |year: i32| end.unix_time(year) + end_in_utc;
        let (this_start, this_end) = (start_at(year), end_at(year));
        let is_dst = if this_start <= this_end {
            if unix_time < this_start {
                unix_time < end_at(year - 1) && start_at(year - 1) <= unix_time
            } else if unix_time < this_end {
                true
            } else {
                start_at(year + 1) <= unix_time && unix_time < end_at(year + 1)
            }
        } else if unix_time < this_end {
            unix_time >= start_at(year - 1) || unix_time < end_at(year - 1)
        } else if unix_time < this_start {
            false
        } else {
            unix_time < end_at(year + 1) || start_at(year + 1) <= unix_time
        };
        Some(if is_dst { dst } else { std })
    }
}

/// chrono's `AlternateTime::find_local_time_type_from_local`, unchanged: the
/// branch comes from comparing only the months of the two changes, so two
/// changes in the same month take the southern-hemisphere branch.
fn alternate_offsets_at(
    wall: i64,
    year: i32,
    std: i32,
    dst: i32,
    (dst_start, dst_start_time): (RuleDay, i32),
    (dst_end, dst_end_time): (RuleDay, i32),
) -> MappedLocalTime<i32> {
    use MappedLocalTime::{Ambiguous, None, Single};
    // chrono only handles these years; others never reach here from a NaiveDateTime.
    if !(i32::MIN + 2..=i32::MAX - 2).contains(&year) {
        return Single(std);
    }
    let (std64, dst64) = (i64::from(std), i64::from(dst));
    let start_start = dst_start.unix_time(year) + i64::from(dst_start_time);
    let start_end = start_start + dst64 - std64;
    let end_start = dst_end.unix_time(year) + i64::from(dst_end_time);
    let end_end = end_start + std64 - dst64;
    let start_first = dst_start.transition_date(year).0 < dst_end.transition_date(year).0;
    match std.cmp(&dst) {
        Ordering::Equal => Single(std),
        Ordering::Less if start_first => {
            if wall <= start_start {
                Single(std)
            } else if wall < start_end {
                None
            } else if wall < end_end {
                Single(dst)
            } else if wall <= end_start {
                Ambiguous(std, dst)
            } else {
                Single(std)
            }
        }
        Ordering::Less => {
            if wall < end_end {
                Single(dst)
            } else if wall <= end_start {
                Ambiguous(std, dst)
            } else if wall > end_end && wall < start_start {
                Single(std)
            } else if wall >= start_start && wall < start_end {
                None
            } else {
                Single(dst)
            }
        }
        Ordering::Greater if start_first => {
            if wall < start_end {
                Single(std)
            } else if wall <= start_start {
                Ambiguous(dst, std)
            } else if wall < end_start {
                Single(dst)
            } else if wall < end_end {
                None
            } else {
                Single(std)
            }
        }
        Ordering::Greater => {
            if wall <= end_start {
                Single(dst)
            } else if wall < end_end {
                None
            } else if wall < start_end {
                Single(std)
            } else if wall <= start_start {
                Ambiguous(dst, std)
            } else {
                Single(dst)
            }
        }
    }
}

const DAYS_PER_WEEK: i64 = 7;
const SECONDS_PER_DAY: i64 = 86_400;
const DAY_IN_MONTHS_NORMAL_YEAR: [i64; 12] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
const CUMUL_DAY_IN_MONTHS_NORMAL_YEAR: [i64; 12] =
    [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];

impl RuleDay {
    /// The month (1 to 12) and day of the month of the change in `year`.
    fn transition_date(&self, year: i32) -> (usize, i64) {
        match *self {
            RuleDay::Julian1WithoutLeap(year_day) => {
                let year_day = i64::from(year_day);
                let month = match CUMUL_DAY_IN_MONTHS_NORMAL_YEAR.binary_search(&(year_day - 1)) {
                    Ok(x) => x + 1,
                    Err(x) => x,
                };
                (month, year_day - CUMUL_DAY_IN_MONTHS_NORMAL_YEAR[month - 1])
            }
            RuleDay::Julian0WithLeap(year_day) => {
                let leap = i64::from(is_leap_year(year));
                let cumul = [
                    0,
                    31,
                    59 + leap,
                    90 + leap,
                    120 + leap,
                    151 + leap,
                    181 + leap,
                    212 + leap,
                    243 + leap,
                    273 + leap,
                    304 + leap,
                    334 + leap,
                ];
                let year_day = i64::from(year_day);
                let month = match cumul.binary_search(&year_day) {
                    Ok(x) => x + 1,
                    Err(x) => x,
                };
                (month, 1 + year_day - cumul[month - 1])
            }
            RuleDay::MonthWeekday { month, week, week_day } => {
                let month = usize::from(month);
                let mut day_in_month = DAY_IN_MONTHS_NORMAL_YEAR[month - 1];
                if month == 2 {
                    day_in_month += i64::from(is_leap_year(year));
                }
                let week_day_of_first =
                    (4 + days_since_unix_epoch(year, month, 1)).rem_euclid(DAYS_PER_WEEK);
                let first = 1 + (i64::from(week_day) - week_day_of_first).rem_euclid(DAYS_PER_WEEK);
                let mut month_day = first + (i64::from(week) - 1) * DAYS_PER_WEEK;
                if month_day > day_in_month {
                    month_day -= DAYS_PER_WEEK;
                }
                (month, month_day)
            }
        }
    }

    /// Midnight of the change day in `year`, as seconds since 1970 read as UTC.
    fn unix_time(&self, year: i32) -> i64 {
        let (month, month_day) = self.transition_date(year);
        days_since_unix_epoch(year, month, month_day) * SECONDS_PER_DAY
    }
}

fn days_since_unix_epoch(year: i32, month: usize, month_day: i64) -> i64 {
    let leap = is_leap_year(year);
    let year = i64::from(year);
    let mut result = (year - 1970) * 365;
    if year >= 1970 {
        result += (year - 1968) / 4;
        result -= (year - 1900) / 100;
        result += (year - 1600) / 400;
        if leap && month < 3 {
            result -= 1;
        }
    } else {
        result += (year - 1972) / 4;
        result -= (year - 2000) / 100;
        result += (year - 2000) / 400;
        if leap && month >= 3 {
            result += 1;
        }
    }
    result + CUMUL_DAY_IN_MONTHS_NORMAL_YEAR[month - 1] + month_day - 1
}

fn is_leap_year(year: i32) -> bool {
    year % 400 == 0 || (year % 4 == 0 && year % 100 != 0)
}

const DAYS_PER_4_YEARS: i64 = 365 * 4 + 1;
const DAYS_PER_100_YEARS: i64 = 365 * 100 + 24;
const DAYS_PER_400_YEARS: i64 = 365 * 400 + 97;
/// 2000-03-01, the start of chrono's 400-year cycle.
const UNIX_OFFSET_SECS: i64 = 951_868_800;
const DAY_IN_MONTHS_LEAP_YEAR_FROM_MARCH: [i64; 12] = [31, 30, 31, 30, 31, 31, 30, 31, 30, 31, 31, 29];

/// The UTC year of `unix_time`, as chrono's `UtcDateTime::from_timespec` finds
/// it; `None` where chrono returns an error.
fn utc_year(unix_time: i64) -> Option<i32> {
    let seconds = unix_time.checked_sub(UNIX_OFFSET_SECS)?;
    let mut days = seconds / SECONDS_PER_DAY;
    if seconds % SECONDS_PER_DAY < 0 {
        days -= 1;
    }
    let mut cycles_400_years = days / DAYS_PER_400_YEARS;
    days %= DAYS_PER_400_YEARS;
    if days < 0 {
        days += DAYS_PER_400_YEARS;
        cycles_400_years -= 1;
    }
    let cycles_100_years = (days / DAYS_PER_100_YEARS).min(3);
    days -= cycles_100_years * DAYS_PER_100_YEARS;
    let cycles_4_years = (days / DAYS_PER_4_YEARS).min(24);
    days -= cycles_4_years * DAYS_PER_4_YEARS;
    let years = (days / 365).min(3);
    days -= years * 365;
    let mut year = 2000 + years + cycles_4_years * 4 + cycles_100_years * 100 + cycles_400_years * 400;
    let mut month = 0;
    while month < DAY_IN_MONTHS_LEAP_YEAR_FROM_MARCH.len() {
        if days < DAY_IN_MONTHS_LEAP_YEAR_FROM_MARCH[month] {
            break;
        }
        days -= DAY_IN_MONTHS_LEAP_YEAR_FROM_MARCH[month];
        month += 1;
    }
    // Months counted from March: January and February belong to the next year.
    if month + 2 >= 12 {
        year += 1;
    }
    i32::try_from(year).ok()
}

/// chrono's `TransitionRule::from_tz_string`. `extended` turns on the RFC 8536
/// rule-time extension (signed hours up to 167), which chrono allows only in
/// version 3 zone file footers.
fn parse_rule(rule: &[u8], extended: bool) -> Option<Rule> {
    let mut c = Cursor(rule);
    let std_name = name(&mut c)?;
    let std_offset = offset(&mut c)?;
    if c.0.is_empty() {
        return Some(Rule::Fixed(TimeType::new(-std_offset, false, Some(std_name))?));
    }
    let dst_name = name(&mut c)?;
    let dst_offset = match c.peek() {
        Some(b',') => std_offset - 3600,
        Some(_) => offset(&mut c)?,
        None => return None,
    };
    if c.0.is_empty() {
        return None;
    }
    c.tag(b',')?;
    let (start, start_time) = rule_day(&mut c, extended)?;
    c.tag(b',')?;
    let (end, end_time) = rule_day(&mut c, extended)?;
    if !c.0.is_empty() {
        return None;
    }
    let std = TimeType::new(-std_offset, false, Some(std_name))?;
    let dst = TimeType::new(-dst_offset, true, Some(dst_name))?;
    // chrono's AlternateTime::new limit; unreachable without extensions.
    const SECONDS_PER_WEEK: i64 = 7 * SECONDS_PER_DAY;
    if i64::from(start_time).abs() >= SECONDS_PER_WEEK || i64::from(end_time).abs() >= SECONDS_PER_WEEK {
        return None;
    }
    Some(Rule::Alternate { std, dst, start, start_time, end, end_time })
}

struct Cursor<'a>(&'a [u8]);

impl<'a> Cursor<'a> {
    fn peek(&self) -> Option<u8> {
        self.0.first().copied()
    }
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        if self.0.len() < n {
            return None;
        }
        let (taken, rest) = self.0.split_at(n);
        self.0 = rest;
        Some(taken)
    }
    fn take_while(&mut self, keep: impl Fn(u8) -> bool) -> &'a [u8] {
        let n = self.0.iter().position(|&b| !keep(b)).unwrap_or(self.0.len());
        self.take(n).unwrap_or_default()
    }
    fn tag(&mut self, tag: u8) -> Option<()> {
        (self.take(1)? == [tag]).then_some(())
    }
    fn optional_tag(&mut self, tag: u8) -> bool {
        self.peek() == Some(tag) && self.take(1).is_some()
    }
    fn int<T: std::str::FromStr>(&mut self) -> Option<T> {
        std::str::from_utf8(self.take_while(|b| b.is_ascii_digit())).ok()?.parse().ok()
    }
}

/// A zone name: letters, or `<...>`; 3 to 7 of `[0-9A-Za-z+-]`, as chrono's
/// `LocalTimeType::new` requires.
/// A zone name: letters, or `<...>`. `TimeType::new` checks it.
fn name<'a>(c: &mut Cursor<'a>) -> Option<&'a [u8]> {
    if c.peek() != Some(b'<') {
        return Some(c.take_while(|b| b.is_ascii_alphabetic()));
    }
    c.take(1)?;
    let name = c.take_while(|b| b != b'>');
    c.take(1)?;
    Some(name)
}

fn hhmmss(c: &mut Cursor) -> Option<(i32, i32, i32)> {
    let hour = c.int()?;
    let (mut minute, mut second) = (0, 0);
    if c.optional_tag(b':') {
        minute = c.int()?;
        if c.optional_tag(b':') {
            second = c.int()?;
        }
    }
    Some((hour, minute, second))
}

fn sign(c: &mut Cursor) -> Option<i32> {
    Some(match c.peek() {
        Some(b'-') => {
            c.take(1)?;
            -1
        }
        Some(b'+') => {
            c.take(1)?;
            1
        }
        _ => 1,
    })
}

fn seconds((hour, minute, second): (i32, i32, i32), hours: core::ops::RangeInclusive<i32>) -> Option<i32> {
    (hours.contains(&hour) && (0..=59).contains(&minute) && (0..=59).contains(&second))
        .then_some(hour * 3600 + minute * 60 + second)
}

/// A POSIX offset: seconds west of UTC.
fn offset(c: &mut Cursor) -> Option<i32> {
    let sign = sign(c)?;
    Some(sign * seconds(hhmmss(c)?, 0..=24)?)
}

fn rule_day(c: &mut Cursor, extended: bool) -> Option<(RuleDay, i32)> {
    let day = match c.peek() {
        Some(b'M') => {
            c.take(1)?;
            let month: u8 = c.int()?;
            c.tag(b'.')?;
            let week: u8 = c.int()?;
            c.tag(b'.')?;
            let week_day: u8 = c.int()?;
            ((1..=12).contains(&month) && (1..=5).contains(&week) && week_day <= 6)
                .then_some(RuleDay::MonthWeekday { month, week, week_day })?
        }
        Some(b'J') => {
            c.take(1)?;
            let day: u16 = c.int()?;
            (1..=365).contains(&day).then_some(RuleDay::Julian1WithoutLeap(day))?
        }
        _ => {
            let day: u16 = c.int()?;
            (day <= 365).then_some(RuleDay::Julian0WithLeap(day))?
        }
    };
    let time = match (c.optional_tag(b'/'), extended) {
        (false, _) => 2 * 3600,
        (true, true) => {
            let sign = sign(c)?;
            sign * seconds(hhmmss(c)?, -167..=167)?
        }
        (true, false) => seconds(hhmmss(c)?, 0..=24)?,
    };
    Some((day, time))
}

#[cfg(test)]
mod tests {
    use super::*;
    use MappedLocalTime::{Ambiguous, None, Single};

    fn rule(rule: &str) -> ZoneRules {
        ZoneRules::from_rule_string(rule).expect("a rule chrono accepts")
    }

    fn plain(offset: i32) -> TimeType {
        TimeType { offset, is_dst: false, name: Option::None }
    }

    /// The wall clock `h:m:s` on day `day` (seconds since 1970 at midnight, read as UTC).
    fn wall(day: i64, h: i64, m: i64, s: i64) -> i64 {
        day + h * 3600 + m * 60 + s
    }

    /// Seconds since 1970 of `year-month-day h:00:00` UTC.
    fn utc(year: i32, month: usize, day: i64, h: i64) -> i64 {
        days_since_unix_epoch(year, month, day) * SECONDS_PER_DAY + h * 3600
    }

    fn new_york() -> ZoneRules {
        let bytes = std::fs::read("/usr/share/zoneinfo/America/New_York").expect("zone file");
        ZoneRules::from_zone_file(&bytes).expect("valid zone file")
    }

    /// A TZif file. Version 2 and 3 files hold the same data in both blocks,
    /// then `footer`.
    struct Tzif<'a> {
        version: u8,
        changes: &'a [(i64, u8)],
        /// Offset, summer-time flag, and where the name starts in `names`.
        types: &'a [(i32, u8, u8)],
        names: &'a [u8],
        leap_seconds: &'a [(i64, i32)],
        std_walls: &'a [u8],
        ut_locals: &'a [u8],
        footer: &'a str,
    }

    const BASE: Tzif<'static> = Tzif {
        version: 0,
        changes: &[],
        types: &[(3600, 0, 0)],
        names: b"AAA\0",
        leap_seconds: &[],
        std_walls: &[],
        ut_locals: &[],
        footer: "",
    };

    impl Tzif<'_> {
        fn bytes(&self) -> Vec<u8> {
            let mut out = Vec::new();
            self.block(&mut out, 4);
            if self.version != 0 {
                self.block(&mut out, 8);
                out.extend_from_slice(self.footer.as_bytes());
            }
            out
        }

        fn block(&self, out: &mut Vec<u8>, time_size: usize) {
            fn time(out: &mut Vec<u8>, at: i64, time_size: usize) {
                match time_size {
                    4 => out.extend_from_slice(&(at as i32).to_be_bytes()),
                    _ => out.extend_from_slice(&at.to_be_bytes()),
                }
            }
            out.extend_from_slice(b"TZif");
            out.push(self.version);
            out.extend_from_slice(&[0; 15]);
            let counts = [
                self.ut_locals.len(),
                self.std_walls.len(),
                self.leap_seconds.len(),
                self.changes.len(),
                self.types.len(),
                self.names.len(),
            ];
            for count in counts {
                out.extend_from_slice(&(count as u32).to_be_bytes());
            }
            for &(at, _) in self.changes {
                time(out, at, time_size);
            }
            out.extend(self.changes.iter().map(|&(_, index)| index));
            for &(offset, is_dst, name_at) in self.types {
                out.extend_from_slice(&offset.to_be_bytes());
                out.extend_from_slice(&[is_dst, name_at]);
            }
            out.extend_from_slice(self.names);
            for &(at, correction) in self.leap_seconds {
                time(out, at, time_size);
                out.extend_from_slice(&correction.to_be_bytes());
            }
            out.extend_from_slice(self.std_walls);
            out.extend_from_slice(self.ut_locals);
        }
    }

    fn accepts(file: Tzif) -> bool {
        ZoneRules::from_zone_file(&file.bytes()).is_some()
    }

    #[test]
    fn accepts_the_tz_rule_strings_chrono_accepts() {
        for rule in [
            "EST5",
            "EST+5",
            "<+0530>-5:30",
            "EST5EDT,M3.2.0,M11.1.0",
            "EST5EDT4,M3.2.0/2:00:00,M11.1.0/24",
            "AEST-10AEDT,M10.1.0,M4.1.0/3",
            "XXX3YYY,J60,300",
        ] {
            assert!(ZoneRules::from_rule_string(rule).is_some(), "{rule}");
        }
        for rule in [
            "",
            "EST",
            "EST5EDT",
            "EST5EDT,",
            "EST5EDT,M3.2.0",
            "EST5EDT,M3.2.0/-1,M11.1.0",
            "EST5EDT,M3.2.0/25,M11.1.0",
            "EST5EDT,M3.2.0,M11.1.0 ",
            "ABCDEFGH5",
            "EST25",
            "EST5:60",
            "<+05.30>5",
            "<+05",
            "XXX3YYY,J0,300",
            "XXX3YYY,J60,366",
            "XXX3YYY,M13.1.0,M1.1.0",
            "XXX3YYY,M3.6.0,M1.1.0",
            "XXX3YYY,M3.1.7,M1.1.0",
        ] {
            assert!(ZoneRules::from_rule_string(rule).is_none(), "{rule}");
        }
        // Signed and long rule times only with the extension.
        assert!(parse_rule(b"EST5EDT,M3.2.0/-1,M11.1.0/100", true).is_some());
    }

    #[test]
    fn clock_changes_follow_chrono_local() {
        let us = rule("EST5EDT,M3.2.0,M11.1.0");
        let (est, edt) = (-5 * 3600, -4 * 3600);
        // 2024-11-03: clocks go from 02:00 back to 01:00.
        let fall = 1_730_592_000;
        assert_eq!(us.offsets_at(wall(fall, 0, 59, 59), 2024), Single(edt));
        assert_eq!(us.offsets_at(wall(fall, 1, 0, 0), 2024), Ambiguous(est, edt));
        assert_eq!(us.offsets_at(wall(fall, 2, 0, 0), 2024), Ambiguous(est, edt));
        assert_eq!(us.offsets_at(wall(fall, 2, 0, 1), 2024), Single(est));
        // 2024-03-10: clocks go from 02:00 forward to 03:00.
        let spring = 1_710_028_800;
        assert_eq!(us.offsets_at(wall(spring, 2, 0, 0), 2024), Single(est));
        assert_eq!(us.offsets_at(wall(spring, 2, 0, 1), 2024), None);
        assert_eq!(us.offsets_at(wall(spring, 3, 0, 0), 2024), Single(edt));
        // The same changes seen from UTC: 06:00 and 07:00 UTC on those days.
        assert_eq!(us.offset_at_utc(wall(fall, 5, 59, 59)), Some(edt));
        assert_eq!(us.offset_at_utc(wall(fall, 6, 0, 0)), Some(est));
        assert_eq!(us.offset_at_utc(wall(spring, 6, 59, 59)), Some(est));
        assert_eq!(us.offset_at_utc(wall(spring, 7, 0, 0)), Some(edt));
    }

    #[test]
    fn a_southern_spring_forward_has_no_answer_at_its_first_second() {
        let zone = rule("<+1030>-10:30<+11>-11,M10.1.0,M4.1.0");
        // 2038-10-03: clocks go from 02:00 forward to 02:30.
        let spring = 2_169_676_800;
        assert_eq!(zone.offsets_at(wall(spring, 1, 59, 59), 2038), Single(37_800));
        assert_eq!(zone.offsets_at(wall(spring, 2, 0, 0), 2038), None);
        assert_eq!(zone.offsets_at(wall(spring, 2, 30, 0), 2038), Single(39_600));
    }

    #[test]
    fn two_changes_in_one_month_take_chronos_southern_branch() {
        // Summer time from the first to the fourth Sunday of March. chrono
        // compares only the months, so it reports summer time all year except
        // the hour repeated at the end; that answer is kept as it is.
        let zone = rule("XXX3YYY2,M3.1.0,M3.4.0");
        let (std, dst) = (-3 * 3600, -2 * 3600);
        let jan_15_1901 = -2_176_243_200;
        assert_eq!(zone.offsets_at(wall(jan_15_1901, 12, 0, 0), 1901), Single(dst));
        // 1901-03-24: clocks go from 02:00 back to 01:00.
        let end = -2_170_368_000;
        assert_eq!(zone.offsets_at(wall(end, 1, 30, 0), 1901), Ambiguous(std, dst));
        assert_eq!(zone.offsets_at(wall(end, 2, 0, 1), 1901), Single(dst));
        // From UTC the rule compares the change instants, so January is standard time.
        assert_eq!(zone.offset_at_utc(wall(jan_15_1901, 12, 0, 0)), Some(std));
    }

    #[test]
    fn listed_changes_come_before_the_rule() {
        // One listed change at 2000-01-01 00:00 UTC from +01:00 to +02:00, then
        // a fixed rule of +03:00 for everything after it.
        let zone = ZoneRules {
            changes: vec![(946_684_800, 1)],
            types: vec![plain(3600), plain(7200)],
            leap_seconds: Vec::new(),
            rule: Some(Rule::Fixed(plain(10_800))),
        };
        assert_eq!(zone.offsets_at(946_684_800 + 3600, 2000), Single(3600));
        assert_eq!(zone.offsets_at(946_684_800 + 3601, 2000), None);
        assert_eq!(zone.offsets_at(946_684_800 + 7200, 2000), Single(7200));
        assert_eq!(zone.offsets_at(946_684_800 + 7201, 2000), Single(10_800));
        assert_eq!(zone.offset_at_utc(946_684_799), Some(3600));
        assert_eq!(zone.offset_at_utc(946_684_800), Some(10_800));
    }

    #[test]
    fn reads_listed_changes_offsets_and_footer_from_a_zone_file() {
        let zone = new_york();
        assert!(zone.changes.len() > 200);
        assert_eq!(zone.types[0].offset, -17_762);
        assert!(matches!(
            &zone.rule,
            Some(Rule::Alternate { std, dst, .. }) if std.offset == -18_000 && dst.offset == -14_400
        ));
        assert!(ZoneRules::from_zone_file(b"not a zone file").is_none());
    }

    #[test]
    fn instant_lookup_follows_listed_changes_then_the_rule() {
        let zone = new_york();
        // Before the first listed change: local mean time.
        assert_eq!(zone.offset_at_utc(utc(1800, 1, 1, 0)), Some(-17_762));
        // 2024-03-10 07:00 UTC: a listed change to summer time.
        assert_eq!(zone.offset_at_utc(utc(2024, 3, 10, 7) - 1), Some(-18_000));
        assert_eq!(zone.offset_at_utc(utc(2024, 3, 10, 7)), Some(-14_400));
        // Long after the last listed change: the footer rule.
        assert_eq!(zone.offset_at_utc(utc(2100, 1, 1, 0)), Some(-18_000));
        assert_eq!(zone.offset_at_utc(utc(2100, 7, 1, 12)), Some(-14_400));
    }

    #[test]
    fn instants_after_year_9999_use_the_rule_for_their_own_year() {
        // chrono gives +01:00 for 12026-12-22 10:59:59 UTC under this rule.
        let at = utc(12026, 12, 22, 10) + 59 * 60 + 59;
        assert_eq!(rule("XXX-1YYY-2,M12.5.0/23,M1.1.0/1").offset_at_utc(at), Some(3600));
        assert_eq!(rule("EST5EDT,M3.2.0,M11.1.0").offset_at_utc(utc(12026, 6, 15, 12)), Some(-4 * 3600));
        assert_eq!(rule("EST5EDT,M3.2.0,M11.1.0").offset_at_utc(utc(-12026, 6, 15, 12)), Some(-4 * 3600));
    }

    #[test]
    fn finds_the_utc_year_as_chrono_does() {
        assert_eq!(utc_year(0), Some(1970));
        assert_eq!(utc_year(-1), Some(1969));
        assert_eq!(utc_year(946_684_799), Some(1999));
        assert_eq!(utc_year(946_684_800), Some(2000));
        // 2000-02-29 23:59:59 and 2000-03-01 00:00:00, either side of the cycle start.
        assert_eq!(utc_year(UNIX_OFFSET_SECS - 1), Some(2000));
        assert_eq!(utc_year(UNIX_OFFSET_SECS), Some(2000));
        assert_eq!(utc_year(utc(12026, 12, 31, 23)), Some(12026));
        assert_eq!(utc_year(utc(-400, 1, 1, 0)), Some(-400));
        assert_eq!(utc_year(i64::MIN), Option::None);
        assert_eq!(utc_year(i64::MAX), Option::None);
    }

    #[test]
    fn checks_zone_files_as_chrono_does() {
        assert!(accepts(BASE));
        assert!(accepts(Tzif { version: b'2', footer: "\nAAA-1\n", ..BASE }));
        assert!(accepts(Tzif { std_walls: &[1], ut_locals: &[1], ..BASE }));
        // A summer-time flag other than 0 or 1.
        assert!(!accepts(Tzif { types: &[(3600, 2, 0)], ..BASE }));
        // A change given in UTC but in local wall-clock time.
        assert!(!accepts(Tzif { std_walls: &[0], ut_locals: &[1], ..BASE }));
        // A name with no NUL after it, or shorter than 3 characters.
        assert!(!accepts(Tzif { names: b"AAA", ..BASE }));
        assert!(!accepts(Tzif { names: b"AA\0", ..BASE }));
        // Changes out of order, or to a type that does not exist.
        assert!(!accepts(Tzif { changes: &[(100, 0), (100, 0)], ..BASE }));
        assert!(!accepts(Tzif { changes: &[(100, 1)], ..BASE }));
        // A footer rule that disagrees with the last listed change.
        assert!(!accepts(Tzif { version: b'2', changes: &[(0, 0)], footer: "\nBBB-2\n", ..BASE }));
        assert!(accepts(Tzif { version: b'2', changes: &[(0, 0)], footer: "\nAAA-1\n", ..BASE }));
        // Leap seconds: steps of one second, at least 28 days apart.
        assert!(!accepts(Tzif { leap_seconds: &[(1000, 2)], ..BASE }));
        assert!(!accepts(Tzif { leap_seconds: &[(1000, 1), (2000, 2)], ..BASE }));
        assert!(accepts(Tzif { leap_seconds: &[(1000, 1), (1000 + SECONDS_PER_28_DAYS - 1, 2)], ..BASE }));
        // Data after a version 1 file.
        let mut extra = BASE.bytes();
        extra.push(b'\n');
        assert!(ZoneRules::from_zone_file(&extra).is_none());
    }

    #[test]
    fn leap_seconds_shift_the_instant_lookup_as_in_chrono() {
        let file = Tzif {
            changes: &[(500, 0), (2000, 1)],
            types: &[(0, 0, 0), (3600, 0, 4)],
            names: b"AAA\0BBB\0",
            leap_seconds: &[(1000, 1)],
            ..BASE
        };
        let zone = ZoneRules::from_zone_file(&file.bytes()).expect("valid zone file");
        // After the leap second, the instant 1999 counts as 2000 when compared
        // with the listed changes.
        assert_eq!(zone.offset_at_utc(1998), Some(0));
        assert_eq!(zone.offset_at_utc(1999), Some(3600));
        // Wall-clock times compare with the listed instants as they are.
        assert_eq!(zone.offsets_at(1999, 1970), Single(0));
    }
}
