//! Dates and times with no time zone: `NaiveDate`, `NaiveTime` and `NaiveDateTime`.
//!
//! The ranges, constructors, leap-second handling, arithmetic and text forms
//! follow chrono 0.4.44 (`src/naive/`), so every value Misa stored or showed
//! with chrono reads and prints the same.

use core::fmt;
use core::ops::{Add, AddAssign, Sub, SubAssign};

use crate::format::{self, DelayedFormat, ParseResult};
use crate::offset::{FixedOffset, MappedLocalTime, TimeZone, Utc};
use crate::{expect, DateTime, Datelike, Days, TimeDelta, Timelike, Weekday};

/// The first year chrono accepts. chrono keeps one spare year below it for
/// offsets applied to `NaiveDate::MIN`; here that is the day before, `BEFORE_MIN`.
pub(crate) const MIN_YEAR: i32 = (i32::MIN >> 13) + 1;
/// The last year chrono accepts, one below the most its date type could hold.
pub(crate) const MAX_YEAR: i32 = (i32::MAX >> 13) - 1;

/// Days from 1970-01-01 to the given proleptic Gregorian date.
pub(crate) const fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year as i64 - 1 } else { year as i64 };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = month as i64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The proleptic Gregorian date that is `days` after 1970-01-01.
pub(crate) const fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = if m <= 2 { y + 1 } else { y };
    (y as i32, m, d)
}

const fn is_leap_year(year: i32) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

const fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        _ => 28,
    }
}

const MIN_DAYS: i64 = days_from_civil(MIN_YEAR, 1, 1);
const MAX_DAYS: i64 = days_from_civil(MAX_YEAR, 12, 31);

/// A calendar date with no time zone.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NaiveDate {
    /// Days since 1970-01-01.
    days: i32,
}

impl NaiveDate {
    /// The earliest date chrono can represent.
    pub const MIN: NaiveDate = NaiveDate { days: MIN_DAYS as i32 };
    /// The latest date chrono can represent.
    pub const MAX: NaiveDate = NaiveDate { days: MAX_DAYS as i32 };
    /// The day before `MIN`, only produced when showing an out-of-range local time.
    pub(crate) const BEFORE_MIN: NaiveDate = NaiveDate { days: MIN_DAYS as i32 - 1 };
    /// The day after `MAX`, only produced when showing an out-of-range local time.
    pub(crate) const AFTER_MAX: NaiveDate = NaiveDate { days: MAX_DAYS as i32 + 1 };

    pub(crate) const fn from_days_since_epoch(days: i64) -> Option<NaiveDate> {
        if days < MIN_DAYS || days > MAX_DAYS {
            None
        } else {
            Some(NaiveDate { days: days as i32 })
        }
    }

    const fn ymd(&self) -> (i32, u32, u32) {
        civil_from_days(self.days as i64)
    }

    /// The date for a year, month and day, or `None` when it does not exist.
    pub const fn from_ymd_opt(year: i32, month: u32, day: u32) -> Option<NaiveDate> {
        if year < MIN_YEAR || year > MAX_YEAR || month < 1 || month > 12 {
            return None;
        }
        if day < 1 || day > days_in_month(year, month) {
            return None;
        }
        NaiveDate::from_days_since_epoch(days_from_civil(year, month, day))
    }

    /// The date for a year and day of the year (1 to 366), or `None`.
    pub const fn from_yo_opt(year: i32, ordinal: u32) -> Option<NaiveDate> {
        if year < MIN_YEAR || year > MAX_YEAR || ordinal < 1 {
            return None;
        }
        let len = if is_leap_year(year) { 366 } else { 365 };
        if ordinal > len {
            return None;
        }
        NaiveDate::from_days_since_epoch(days_from_civil(year, 1, 1) + ordinal as i64 - 1)
    }

    /// The date for a number of days since 0001-01-01 counted from 1, or `None`.
    pub const fn from_num_days_from_ce_opt(days: i32) -> Option<NaiveDate> {
        NaiveDate::from_days_since_epoch(days as i64 - 719_163)
    }

    /// Parses `s` with a strftime pattern, as chrono does.
    pub fn parse_from_str(s: &str, fmt: &str) -> ParseResult<NaiveDate> {
        let parsed = format::parse_with_pattern(s, fmt)?;
        parsed.to_naive_date()
    }

    /// The next day, or `None` after the last date.
    pub const fn succ_opt(&self) -> Option<NaiveDate> {
        NaiveDate::from_days_since_epoch(self.days as i64 + 1)
    }

    /// The previous day, or `None` before the first date.
    pub const fn pred_opt(&self) -> Option<NaiveDate> {
        NaiveDate::from_days_since_epoch(self.days as i64 - 1)
    }

    /// Adds whole days, or `None` when the result is out of range.
    pub const fn checked_add_days(self, days: Days) -> Option<NaiveDate> {
        if days.0 > i32::MAX as u64 {
            return None;
        }
        NaiveDate::from_days_since_epoch(self.days as i64 + days.0 as i64)
    }

    /// Subtracts whole days, or `None` when the result is out of range.
    pub const fn checked_sub_days(self, days: Days) -> Option<NaiveDate> {
        if days.0 > i32::MAX as u64 {
            return None;
        }
        NaiveDate::from_days_since_epoch(self.days as i64 - days.0 as i64)
    }

    /// Adds the whole days of `rhs` (its part below one day is ignored).
    pub const fn checked_add_signed(self, rhs: TimeDelta) -> Option<NaiveDate> {
        let days = rhs.num_days();
        if days < i32::MIN as i64 || days > i32::MAX as i64 {
            return None;
        }
        NaiveDate::from_days_since_epoch(self.days as i64 + days)
    }

    /// Subtracts the whole days of `rhs` (its part below one day is ignored).
    pub const fn checked_sub_signed(self, rhs: TimeDelta) -> Option<NaiveDate> {
        let days = -rhs.num_days();
        if days < i32::MIN as i64 || days > i32::MAX as i64 {
            return None;
        }
        NaiveDate::from_days_since_epoch(self.days as i64 + days)
    }

    /// The time between two dates, in whole days.
    pub const fn signed_duration_since(self, rhs: NaiveDate) -> TimeDelta {
        expect(
            TimeDelta::try_days(self.days as i64 - rhs.days as i64),
            "always in range",
        )
    }

    /// This date at a time of day, or `None` when the time does not exist.
    pub const fn and_hms_opt(&self, hour: u32, min: u32, sec: u32) -> Option<NaiveDateTime> {
        match NaiveTime::from_hms_opt(hour, min, sec) {
            Some(time) => Some(NaiveDateTime { date: *self, time }),
            None => None,
        }
    }

    /// This date at a time of day with milliseconds, or `None`.
    pub const fn and_hms_milli_opt(
        &self,
        hour: u32,
        min: u32,
        sec: u32,
        milli: u32,
    ) -> Option<NaiveDateTime> {
        match NaiveTime::from_hms_milli_opt(hour, min, sec, milli) {
            Some(time) => Some(NaiveDateTime { date: *self, time }),
            None => None,
        }
    }

    /// This date at a time of day with nanoseconds, or `None`.
    pub const fn and_hms_nano_opt(
        &self,
        hour: u32,
        min: u32,
        sec: u32,
        nano: u32,
    ) -> Option<NaiveDateTime> {
        match NaiveTime::from_hms_nano_opt(hour, min, sec, nano) {
            Some(time) => Some(NaiveDateTime { date: *self, time }),
            None => None,
        }
    }

    /// This date at `time`.
    pub const fn and_time(&self, time: NaiveTime) -> NaiveDateTime {
        NaiveDateTime { date: *self, time }
    }

    /// Formats the date with a strftime pattern.
    pub fn format<'a>(&self, fmt: &'a str) -> DelayedFormat<'a> {
        DelayedFormat::new(Some(*self), None, None, fmt)
    }

    /// The number of days since 0001-01-01, counted from 1.
    pub const fn num_days_from_ce(&self) -> i32 {
        (self.days as i64 + 719_163) as i32
    }
}

impl Datelike for NaiveDate {
    fn year(&self) -> i32 {
        self.ymd().0
    }
    fn month(&self) -> u32 {
        self.ymd().1
    }
    fn day(&self) -> u32 {
        self.ymd().2
    }
    fn ordinal(&self) -> u32 {
        let year = self.year();
        (self.days as i64 - days_from_civil(year, 1, 1) + 1) as u32
    }
    fn weekday(&self) -> Weekday {
        Weekday::from_num_days_from_monday(((self.days as i64) + 3).rem_euclid(7) as u32)
    }
    fn with_day(&self, day: u32) -> Option<NaiveDate> {
        let (y, m, _) = self.ymd();
        NaiveDate::from_ymd_opt(y, m, day)
    }
    fn with_month(&self, month: u32) -> Option<NaiveDate> {
        let (y, _, d) = self.ymd();
        NaiveDate::from_ymd_opt(y, month, d)
    }
    fn with_year(&self, year: i32) -> Option<NaiveDate> {
        let (_, m, d) = self.ymd();
        NaiveDate::from_ymd_opt(year, m, d)
    }
}

impl Default for NaiveDate {
    /// 1970-01-01, as chrono.
    fn default() -> Self {
        NaiveDate { days: 0 }
    }
}

impl Add<Days> for NaiveDate {
    type Output = NaiveDate;
    fn add(self, days: Days) -> Self::Output {
        self.checked_add_days(days).expect("`NaiveDate + Days` out of range")
    }
}

impl Sub<Days> for NaiveDate {
    type Output = NaiveDate;
    fn sub(self, days: Days) -> Self::Output {
        self.checked_sub_days(days).expect("`NaiveDate - Days` out of range")
    }
}

impl Add<TimeDelta> for NaiveDate {
    type Output = NaiveDate;
    fn add(self, rhs: TimeDelta) -> NaiveDate {
        self.checked_add_signed(rhs).expect("`NaiveDate + TimeDelta` overflowed")
    }
}

impl AddAssign<TimeDelta> for NaiveDate {
    fn add_assign(&mut self, rhs: TimeDelta) {
        *self = self.add(rhs);
    }
}

impl Sub<TimeDelta> for NaiveDate {
    type Output = NaiveDate;
    fn sub(self, rhs: TimeDelta) -> NaiveDate {
        self.checked_sub_signed(rhs).expect("`NaiveDate - TimeDelta` overflowed")
    }
}

impl SubAssign<TimeDelta> for NaiveDate {
    fn sub_assign(&mut self, rhs: TimeDelta) {
        *self = self.sub(rhs);
    }
}

impl Sub<NaiveDate> for NaiveDate {
    type Output = TimeDelta;
    fn sub(self, rhs: NaiveDate) -> TimeDelta {
        self.signed_duration_since(rhs)
    }
}

pub(crate) fn write_hundreds(w: &mut (impl fmt::Write + ?Sized), n: u8) -> fmt::Result {
    if n >= 100 {
        return Err(fmt::Error);
    }
    let tens = b'0' + n / 10;
    let ones = b'0' + n % 10;
    w.write_char(tens as char)?;
    w.write_char(ones as char)
}

pub(crate) fn write_date(w: &mut (impl fmt::Write + ?Sized), date: NaiveDate) -> fmt::Result {
    let (year, month, day) = date.ymd();
    if (0..=9999).contains(&year) {
        write_hundreds(w, (year / 100) as u8)?;
        write_hundreds(w, (year % 100) as u8)?;
    } else {
        write!(w, "{year:+05}")?;
    }
    w.write_char('-')?;
    write_hundreds(w, month as u8)?;
    w.write_char('-')?;
    write_hundreds(w, day as u8)
}

impl fmt::Debug for NaiveDate {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write_date(f, *self)
    }
}

impl fmt::Display for NaiveDate {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

/// A time of day with no time zone. `frac` may be 1,000,000,000 or more for a leap second.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NaiveTime {
    secs: u32,
    frac: u32,
}

impl NaiveTime {
    /// 00:00:00.
    pub const MIN: NaiveTime = NaiveTime { secs: 0, frac: 0 };

    /// The time for an hour, minute and second, or `None` when out of range.
    pub const fn from_hms_opt(hour: u32, min: u32, sec: u32) -> Option<NaiveTime> {
        NaiveTime::from_hms_nano_opt(hour, min, sec, 0)
    }

    /// The time with milliseconds (1,000 or more only for a leap second), or `None`.
    pub const fn from_hms_milli_opt(hour: u32, min: u32, sec: u32, milli: u32) -> Option<NaiveTime> {
        let nano = match milli.checked_mul(1_000_000) {
            Some(n) => n,
            None => return None,
        };
        NaiveTime::from_hms_nano_opt(hour, min, sec, nano)
    }

    /// The time with microseconds (1,000,000 or more only for a leap second), or `None`.
    pub const fn from_hms_micro_opt(hour: u32, min: u32, sec: u32, micro: u32) -> Option<NaiveTime> {
        let nano = match micro.checked_mul(1_000) {
            Some(n) => n,
            None => return None,
        };
        NaiveTime::from_hms_nano_opt(hour, min, sec, nano)
    }

    /// The time with nanoseconds (1,000,000,000 or more only for a leap second), or `None`.
    pub const fn from_hms_nano_opt(hour: u32, min: u32, sec: u32, nano: u32) -> Option<NaiveTime> {
        if (hour >= 24 || min >= 60 || sec >= 60)
            || (nano >= 1_000_000_000 && sec != 59)
            || nano >= 2_000_000_000
        {
            return None;
        }
        let secs = hour * 3600 + min * 60 + sec;
        Some(NaiveTime { secs, frac: nano })
    }

    /// The time from seconds since midnight and nanoseconds, or `None`.
    pub const fn from_num_seconds_from_midnight_opt(secs: u32, nano: u32) -> Option<NaiveTime> {
        if secs >= 86_400 || nano >= 2_000_000_000 || (nano >= 1_000_000_000 && secs % 60 != 59) {
            return None;
        }
        Some(NaiveTime { secs, frac: nano })
    }

    /// Parses `s` with a strftime pattern, as chrono does.
    pub fn parse_from_str(s: &str, fmt: &str) -> ParseResult<NaiveTime> {
        let parsed = format::parse_with_pattern(s, fmt)?;
        parsed.to_naive_time()
    }

    pub(crate) const fn hms(&self) -> (u32, u32, u32) {
        let sec = self.secs % 60;
        let mins = self.secs / 60;
        let min = mins % 60;
        let hour = mins / 60;
        (hour, min, sec)
    }

    /// Seconds since midnight.
    pub const fn num_seconds_from_midnight(&self) -> u32 {
        self.secs
    }

    /// The fraction of the second in nanoseconds (over 999,999,999 in a leap second).
    pub(crate) const fn nanosecond_const(&self) -> u32 {
        self.frac
    }

    /// Adds `rhs`, returning the new time and the whole seconds that wrapped past a day.
    pub const fn overflowing_add_signed(&self, rhs: TimeDelta) -> (NaiveTime, i64) {
        let mut secs = self.secs as i64;
        let mut frac = self.frac as i32;
        let secs_to_add = rhs.num_seconds();
        let frac_to_add = rhs.subsec_nanos();

        if frac >= 1_000_000_000 {
            if secs_to_add > 0 || (frac_to_add > 0 && frac >= 2_000_000_000 - frac_to_add) {
                frac -= 1_000_000_000;
            } else if secs_to_add < 0 {
                frac -= 1_000_000_000;
                secs += 1;
            } else {
                return (NaiveTime { secs: self.secs, frac: (frac + frac_to_add) as u32 }, 0);
            }
        }

        let mut secs = secs + secs_to_add;
        frac += frac_to_add;

        if frac < 0 {
            frac += 1_000_000_000;
            secs -= 1;
        } else if frac >= 1_000_000_000 {
            frac -= 1_000_000_000;
            secs += 1;
        }

        let secs_in_day = secs.rem_euclid(86_400);
        let remaining = secs - secs_in_day;
        (NaiveTime { secs: secs_in_day as u32, frac: frac as u32 }, remaining)
    }

    /// Subtracts `rhs`, returning the new time and the whole seconds that wrapped past a day.
    pub const fn overflowing_sub_signed(&self, rhs: TimeDelta) -> (NaiveTime, i64) {
        let (time, rhs) = self.overflowing_add_signed(rhs.neg());
        (time, -rhs)
    }

    /// The time between two times of day.
    pub const fn signed_duration_since(self, rhs: NaiveTime) -> TimeDelta {
        let mut secs = self.secs as i64 - rhs.secs as i64;
        let frac = self.frac as i64 - rhs.frac as i64;

        if self.secs > rhs.secs && rhs.frac >= 1_000_000_000 {
            secs += 1;
        } else if self.secs < rhs.secs && self.frac >= 1_000_000_000 {
            secs -= 1;
        }

        let secs_from_frac = frac.div_euclid(1_000_000_000);
        let frac = frac.rem_euclid(1_000_000_000) as u32;

        expect(TimeDelta::new(secs + secs_from_frac, frac), "must be in range")
    }

    /// Formats the time with a strftime pattern.
    pub fn format<'a>(&self, fmt: &'a str) -> DelayedFormat<'a> {
        DelayedFormat::new(None, Some(*self), None, fmt)
    }
}

impl Timelike for NaiveTime {
    fn hour(&self) -> u32 {
        self.hms().0
    }
    fn minute(&self) -> u32 {
        self.hms().1
    }
    fn second(&self) -> u32 {
        self.hms().2
    }
    fn nanosecond(&self) -> u32 {
        self.frac
    }
    fn with_hour(&self, hour: u32) -> Option<NaiveTime> {
        if hour >= 24 {
            return None;
        }
        let secs = hour * 3600 + self.secs % 3600;
        Some(NaiveTime { secs, ..*self })
    }
    fn with_minute(&self, min: u32) -> Option<NaiveTime> {
        if min >= 60 {
            return None;
        }
        let secs = self.secs / 3600 * 3600 + min * 60 + self.secs % 60;
        Some(NaiveTime { secs, ..*self })
    }
    fn with_second(&self, sec: u32) -> Option<NaiveTime> {
        if sec >= 60 {
            return None;
        }
        let secs = self.secs / 60 * 60 + sec;
        Some(NaiveTime { secs, ..*self })
    }
    fn with_nanosecond(&self, nano: u32) -> Option<NaiveTime> {
        if nano >= 2_000_000_000 {
            return None;
        }
        if nano >= 1_000_000_000 && self.secs % 60 != 59 {
            return None;
        }
        Some(NaiveTime { frac: nano, ..*self })
    }
}

impl Default for NaiveTime {
    fn default() -> Self {
        NaiveTime::MIN
    }
}

impl Add<TimeDelta> for NaiveTime {
    type Output = NaiveTime;
    fn add(self, rhs: TimeDelta) -> NaiveTime {
        self.overflowing_add_signed(rhs).0
    }
}

impl Sub<TimeDelta> for NaiveTime {
    type Output = NaiveTime;
    fn sub(self, rhs: TimeDelta) -> NaiveTime {
        self.overflowing_sub_signed(rhs).0
    }
}

impl Sub<NaiveTime> for NaiveTime {
    type Output = TimeDelta;
    fn sub(self, rhs: NaiveTime) -> TimeDelta {
        self.signed_duration_since(rhs)
    }
}

pub(crate) fn write_time(w: &mut (impl fmt::Write + ?Sized), time: NaiveTime) -> fmt::Result {
    let (hour, min, sec) = time.hms();
    let (sec, nano) = if time.frac >= 1_000_000_000 {
        (sec + 1, time.frac - 1_000_000_000)
    } else {
        (sec, time.frac)
    };

    write_hundreds(w, hour as u8)?;
    w.write_char(':')?;
    write_hundreds(w, min as u8)?;
    w.write_char(':')?;
    write_hundreds(w, sec as u8)?;

    if nano == 0 {
        Ok(())
    } else if nano % 1_000_000 == 0 {
        write!(w, ".{:03}", nano / 1_000_000)
    } else if nano % 1_000 == 0 {
        write!(w, ".{:06}", nano / 1_000)
    } else {
        write!(w, ".{nano:09}")
    }
}

impl fmt::Debug for NaiveTime {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write_time(f, *self)
    }
}

impl fmt::Display for NaiveTime {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

/// A date and time with no time zone.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct NaiveDateTime {
    date: NaiveDate,
    time: NaiveTime,
}

impl NaiveDateTime {
    /// The earliest date and time chrono can represent.
    pub const MIN: NaiveDateTime = NaiveDateTime { date: NaiveDate::MIN, time: NaiveTime::MIN };
    /// The latest date and time chrono can represent.
    pub const MAX: NaiveDateTime = NaiveDateTime {
        date: NaiveDate::MAX,
        time: NaiveTime { secs: 86_399, frac: 1_999_999_999 },
    };
    /// 1970-01-01 00:00:00.
    pub const UNIX_EPOCH: NaiveDateTime =
        NaiveDateTime { date: NaiveDate { days: 0 }, time: NaiveTime::MIN };

    /// A date and time from its parts.
    pub const fn new(date: NaiveDate, time: NaiveTime) -> NaiveDateTime {
        NaiveDateTime { date, time }
    }

    /// Parses `s` with a strftime pattern, as chrono does.
    pub fn parse_from_str(s: &str, fmt: &str) -> ParseResult<NaiveDateTime> {
        let parsed = format::parse_with_pattern(s, fmt)?;
        parsed.to_naive_datetime()
    }

    /// The date part.
    pub const fn date(&self) -> NaiveDate {
        self.date
    }

    /// The time part.
    pub const fn time(&self) -> NaiveTime {
        self.time
    }

    pub(crate) const fn timestamp(&self) -> i64 {
        self.date.days as i64 * 86_400 + self.time.secs as i64
    }

    /// Treats this as a UTC time.
    pub const fn and_utc(&self) -> DateTime<Utc> {
        DateTime::from_naive_utc_and_offset(*self, Utc)
    }

    /// Treats this as a local time in `tz`.
    pub fn and_local_timezone<Tz: TimeZone>(&self, tz: Tz) -> MappedLocalTime<DateTime<Tz>> {
        tz.from_local_datetime(self)
    }

    /// Adds `rhs`, or `None` when the result is out of range.
    pub const fn checked_add_signed(self, rhs: TimeDelta) -> Option<NaiveDateTime> {
        let (time, remainder) = self.time.overflowing_add_signed(rhs);
        let remainder = match TimeDelta::try_seconds(remainder) {
            Some(r) => r,
            None => return None,
        };
        let date = match self.date.checked_add_signed(remainder) {
            Some(d) => d,
            None => return None,
        };
        Some(NaiveDateTime { date, time })
    }

    /// Subtracts `rhs`, or `None` when the result is out of range.
    pub const fn checked_sub_signed(self, rhs: TimeDelta) -> Option<NaiveDateTime> {
        let (time, remainder) = self.time.overflowing_sub_signed(rhs);
        let remainder = match TimeDelta::try_seconds(remainder) {
            Some(r) => r,
            None => return None,
        };
        let date = match self.date.checked_sub_signed(remainder) {
            Some(d) => d,
            None => return None,
        };
        Some(NaiveDateTime { date, time })
    }

    /// Adds whole days, or `None` when the result is out of range.
    pub const fn checked_add_days(self, days: Days) -> Option<Self> {
        match self.date.checked_add_days(days) {
            Some(date) => Some(NaiveDateTime { date, ..self }),
            None => None,
        }
    }

    /// Subtracts whole days, or `None` when the result is out of range.
    pub const fn checked_sub_days(self, days: Days) -> Option<Self> {
        match self.date.checked_sub_days(days) {
            Some(date) => Some(NaiveDateTime { date, ..self }),
            None => None,
        }
    }

    /// Adds an offset to a UTC time, giving local time. `None` when out of range.
    pub(crate) const fn checked_add_offset(self, rhs: FixedOffset) -> Option<NaiveDateTime> {
        let (time, days) = self.time.overflowing_add_offset(rhs);
        let date = match days {
            -1 => self.date.pred_opt(),
            1 => self.date.succ_opt(),
            _ => Some(self.date),
        };
        match date {
            Some(date) => Some(NaiveDateTime { date, time }),
            None => None,
        }
    }

    /// Subtracts an offset from a local time, giving UTC. `None` when out of range.
    pub(crate) const fn checked_sub_offset(self, rhs: FixedOffset) -> Option<NaiveDateTime> {
        let (time, days) = self.time.overflowing_sub_offset(rhs);
        let date = match days {
            -1 => self.date.pred_opt(),
            1 => self.date.succ_opt(),
            _ => Some(self.date),
        };
        match date {
            Some(date) => Some(NaiveDateTime { date, time }),
            None => None,
        }
    }

    /// Adds an offset without a range check; used for display, as chrono's
    /// `overflowing_naive_local`. A result past the limits becomes the day just
    /// outside them, as in chrono.
    pub(crate) const fn overflowing_add_offset(self, rhs: FixedOffset) -> NaiveDateTime {
        let (time, days) = self.time.overflowing_add_offset(rhs);
        let date = match days {
            -1 => match self.date.pred_opt() {
                Some(d) => d,
                None => NaiveDate::BEFORE_MIN,
            },
            1 => match self.date.succ_opt() {
                Some(d) => d,
                None => NaiveDate::AFTER_MAX,
            },
            _ => self.date,
        };
        NaiveDateTime { date, time }
    }

    /// The time between two date-times.
    pub const fn signed_duration_since(self, rhs: NaiveDateTime) -> TimeDelta {
        expect(
            self.date
                .signed_duration_since(rhs.date)
                .checked_add(&self.time.signed_duration_since(rhs.time)),
            "always in range",
        )
    }

    /// Formats with a strftime pattern.
    pub fn format<'a>(&self, fmt: &'a str) -> DelayedFormat<'a> {
        DelayedFormat::new(Some(self.date), Some(self.time), None, fmt)
    }
}

impl NaiveTime {
    pub(crate) const fn overflowing_add_offset(&self, offset: FixedOffset) -> (NaiveTime, i32) {
        let secs = self.secs as i32 + offset.local_minus_utc();
        let days = secs.div_euclid(86_400);
        let secs = secs.rem_euclid(86_400);
        (NaiveTime { secs: secs as u32, frac: self.frac }, days)
    }

    pub(crate) const fn overflowing_sub_offset(&self, offset: FixedOffset) -> (NaiveTime, i32) {
        let secs = self.secs as i32 - offset.local_minus_utc();
        let days = secs.div_euclid(86_400);
        let secs = secs.rem_euclid(86_400);
        (NaiveTime { secs: secs as u32, frac: self.frac }, days)
    }
}

impl Datelike for NaiveDateTime {
    fn year(&self) -> i32 {
        self.date.year()
    }
    fn month(&self) -> u32 {
        self.date.month()
    }
    fn day(&self) -> u32 {
        self.date.day()
    }
    fn ordinal(&self) -> u32 {
        self.date.ordinal()
    }
    fn weekday(&self) -> Weekday {
        self.date.weekday()
    }
    fn with_day(&self, day: u32) -> Option<NaiveDateTime> {
        self.date.with_day(day).map(|date| NaiveDateTime { date, ..*self })
    }
    fn with_month(&self, month: u32) -> Option<NaiveDateTime> {
        self.date.with_month(month).map(|date| NaiveDateTime { date, ..*self })
    }
    fn with_year(&self, year: i32) -> Option<NaiveDateTime> {
        self.date.with_year(year).map(|date| NaiveDateTime { date, ..*self })
    }
}

impl Timelike for NaiveDateTime {
    fn hour(&self) -> u32 {
        self.time.hour()
    }
    fn minute(&self) -> u32 {
        self.time.minute()
    }
    fn second(&self) -> u32 {
        self.time.second()
    }
    fn nanosecond(&self) -> u32 {
        self.time.nanosecond()
    }
    fn with_hour(&self, hour: u32) -> Option<NaiveDateTime> {
        self.time.with_hour(hour).map(|time| NaiveDateTime { time, ..*self })
    }
    fn with_minute(&self, min: u32) -> Option<NaiveDateTime> {
        self.time.with_minute(min).map(|time| NaiveDateTime { time, ..*self })
    }
    fn with_second(&self, sec: u32) -> Option<NaiveDateTime> {
        self.time.with_second(sec).map(|time| NaiveDateTime { time, ..*self })
    }
    fn with_nanosecond(&self, nano: u32) -> Option<NaiveDateTime> {
        self.time.with_nanosecond(nano).map(|time| NaiveDateTime { time, ..*self })
    }
}

impl Add<TimeDelta> for NaiveDateTime {
    type Output = NaiveDateTime;
    fn add(self, rhs: TimeDelta) -> NaiveDateTime {
        self.checked_add_signed(rhs).expect("`NaiveDateTime + TimeDelta` overflowed")
    }
}

impl AddAssign<TimeDelta> for NaiveDateTime {
    fn add_assign(&mut self, rhs: TimeDelta) {
        *self = self.add(rhs);
    }
}

impl Sub<TimeDelta> for NaiveDateTime {
    type Output = NaiveDateTime;
    fn sub(self, rhs: TimeDelta) -> NaiveDateTime {
        self.checked_sub_signed(rhs).expect("`NaiveDateTime - TimeDelta` overflowed")
    }
}

impl SubAssign<TimeDelta> for NaiveDateTime {
    fn sub_assign(&mut self, rhs: TimeDelta) {
        *self = self.sub(rhs);
    }
}

impl Sub<NaiveDateTime> for NaiveDateTime {
    type Output = TimeDelta;
    fn sub(self, rhs: NaiveDateTime) -> TimeDelta {
        self.signed_duration_since(rhs)
    }
}

impl Add<Days> for NaiveDateTime {
    type Output = NaiveDateTime;
    fn add(self, days: Days) -> Self::Output {
        self.checked_add_days(days).expect("`NaiveDateTime + Days` out of range")
    }
}

impl Sub<Days> for NaiveDateTime {
    type Output = NaiveDateTime;
    fn sub(self, days: Days) -> Self::Output {
        self.checked_sub_days(days).expect("`NaiveDateTime - Days` out of range")
    }
}

impl fmt::Debug for NaiveDateTime {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write_date(f, self.date)?;
        fmt::Write::write_char(f, 'T')?;
        write_time(f, self.time)
    }
}

impl fmt::Display for NaiveDateTime {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write_date(f, self.date)?;
        fmt::Write::write_char(f, ' ')?;
        write_time(f, self.time)
    }
}

#[cfg(test)]
mod tests {
    use crate::{DateTime, NaiveDate, Utc};

    /// chrono 0.4.44 keeps one spare year at each end of its range, so its
    /// limits are -262143-01-01 and +262142-12-31. Misa must refuse the same
    /// dates and instants chrono refused.
    #[test]
    fn the_supported_range_ends_where_chronos_does() {
        assert_eq!(NaiveDate::MIN.to_string(), "-262143-01-01");
        assert_eq!(NaiveDate::MAX.to_string(), "+262142-12-31");
        assert!(NaiveDate::from_ymd_opt(-262143, 1, 1).is_some());
        assert!(NaiveDate::from_ymd_opt(-262144, 12, 31).is_none());
        assert!(NaiveDate::from_ymd_opt(262142, 12, 31).is_some());
        assert!(NaiveDate::from_ymd_opt(262143, 1, 1).is_none());

        assert!(DateTime::from_timestamp(-8_334_601_228_800, 0).is_some());
        assert!(DateTime::from_timestamp(-8_334_601_228_801, 0).is_none());
        assert!(DateTime::from_timestamp(8_210_266_876_799, 0).is_some());
        assert!(DateTime::from_timestamp(8_210_266_876_800, 0).is_none());
        assert_eq!(DateTime::from_timestamp(-8_334_601_228_800, 0), Some(DateTime::<Utc>::MIN_UTC));
    }
}
