//! Misa's date and time types.
//!
//! The API, ranges, arithmetic and every text, JSON and SQLite form match
//! chrono 0.4.44, so stored data and output stay exactly the same, and so does
//! the local time zone, read with chrono's own Unix code. Parts are adapted
//! from chrono 0.4.44 (MIT or Apache-2.0, Copyright (c) 2014--2026, Kang
//! Seonghoon and contributors).

macro_rules! try_opt {
    ($e:expr) => {
        match $e {
            Some(v) => v,
            None => return None,
        }
    };
}

mod datetime;
pub mod format;
mod local_rules;
mod naive;
mod offset;
pub mod serde;
mod sqlite;
mod time_delta;
mod zone_file;

use core::fmt;

pub use datetime::DateTime;
pub use format::{ParseError, ParseErrorKind, ParseResult, SecondsFormat};
pub use naive::{NaiveDate, NaiveDateTime, NaiveTime};
pub use offset::{FixedOffset, Local, LocalResult, MappedLocalTime, Offset, TimeZone, Utc};
pub use time_delta::{OutOfRangeError, TimeDelta};

/// Same type as [`TimeDelta`], under chrono's older name.
pub type Duration = TimeDelta;

pub(crate) const fn expect<T: Copy>(opt: Option<T>, msg: &str) -> T {
    match opt {
        Some(val) => val,
        None => panic!("{}", msg),
    }
}

/// A number of whole calendar days.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Days(pub(crate) u64);

impl Days {
    /// `num` days.
    pub const fn new(num: u64) -> Self {
        Self(num)
    }
}

/// A day of the week.
#[derive(PartialEq, Eq, Copy, Clone, Debug, Hash)]
pub enum Weekday {
    Mon = 0,
    Tue = 1,
    Wed = 2,
    Thu = 3,
    Fri = 4,
    Sat = 5,
    Sun = 6,
}

impl Weekday {
    pub(crate) const fn from_num_days_from_monday(n: u32) -> Weekday {
        match n % 7 {
            0 => Weekday::Mon,
            1 => Weekday::Tue,
            2 => Weekday::Wed,
            3 => Weekday::Thu,
            4 => Weekday::Fri,
            5 => Weekday::Sat,
            _ => Weekday::Sun,
        }
    }

    /// Monday is 0.
    pub const fn num_days_from_monday(&self) -> u32 {
        *self as u32
    }

    /// Sunday is 0.
    pub const fn num_days_from_sunday(&self) -> u32 {
        (*self as u32 + 1) % 7
    }

    /// Monday is 1.
    pub const fn number_from_monday(&self) -> u32 {
        *self as u32 + 1
    }

    /// The next day.
    pub const fn succ(&self) -> Weekday {
        Weekday::from_num_days_from_monday(*self as u32 + 1)
    }

    /// The day before.
    pub const fn pred(&self) -> Weekday {
        Weekday::from_num_days_from_monday(*self as u32 + 6)
    }
}

impl fmt::Display for Weekday {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.pad(match *self {
            Weekday::Mon => "Mon",
            Weekday::Tue => "Tue",
            Weekday::Wed => "Wed",
            Weekday::Thu => "Thu",
            Weekday::Fri => "Fri",
            Weekday::Sat => "Sat",
            Weekday::Sun => "Sun",
        })
    }
}

/// Calendar fields of a date.
pub trait Datelike: Sized {
    fn year(&self) -> i32;
    /// 1 to 12.
    fn month(&self) -> u32;
    /// 1 to 31.
    fn day(&self) -> u32;
    /// Day of the year, 1 to 366.
    fn ordinal(&self) -> u32;
    fn weekday(&self) -> Weekday;
    fn with_year(&self, year: i32) -> Option<Self>;
    fn with_month(&self, month: u32) -> Option<Self>;
    fn with_day(&self, day: u32) -> Option<Self>;
}

/// Clock fields of a time.
pub trait Timelike: Sized {
    fn hour(&self) -> u32;
    fn minute(&self) -> u32;
    fn second(&self) -> u32;
    /// 1,000,000,000 or more during a leap second.
    fn nanosecond(&self) -> u32;
    fn with_hour(&self, hour: u32) -> Option<Self>;
    fn with_minute(&self, min: u32) -> Option<Self>;
    fn with_second(&self, sec: u32) -> Option<Self>;
    fn with_nanosecond(&self, nano: u32) -> Option<Self>;
}
