//! Text output and input for times, written to give the same results as
//! chrono 0.4.44 for every pattern Misa uses.
//!
//! Supported strftime specifiers: `%Y %C %y %m %b %h %B %d %e %a %A %w %u %j
//! %H %I %k %l %M %S %f %.f %.3f %.6f %.9f %3f %6f %9f %p %P %z %:z %::z
//! %:::z %Z %F %T %R %D %s %+ %% %n %t`, with the pad flags `-`, `_` and `0`.
//! Any other specifier is a format error, as in chrono for unknown ones.

pub(crate) mod scan;

use core::fmt::{self, Write};

use crate::naive::write_hundreds;
use crate::offset::{FixedOffset, MappedLocalTime, TimeZone};
use crate::{DateTime, Datelike, NaiveDate, NaiveDateTime, NaiveTime, Timelike, Weekday};

/// Why a text could not be read as a time.
#[derive(Debug, Clone, PartialEq, Eq, Copy, Hash)]
pub struct ParseError(ParseErrorKind);

impl ParseError {
    /// The kind of failure.
    pub const fn kind(&self) -> ParseErrorKind {
        self.0
    }
}

/// The kinds of [`ParseError`].
#[derive(Debug, Clone, PartialEq, Eq, Copy, Hash)]
#[non_exhaustive]
pub enum ParseErrorKind {
    OutOfRange,
    Impossible,
    NotEnough,
    Invalid,
    TooShort,
    TooLong,
    BadFormat,
}

/// Result of reading a time from text.
pub type ParseResult<T> = Result<T, ParseError>;

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self.0 {
            ParseErrorKind::OutOfRange => write!(f, "input is out of range"),
            ParseErrorKind::Impossible => write!(f, "no possible date and time matching input"),
            ParseErrorKind::NotEnough => write!(f, "input is not enough for unique date and time"),
            ParseErrorKind::Invalid => write!(f, "input contains invalid characters"),
            ParseErrorKind::TooShort => write!(f, "premature end of input"),
            ParseErrorKind::TooLong => write!(f, "trailing input"),
            ParseErrorKind::BadFormat => write!(f, "bad or unsupported format string"),
        }
    }
}

impl std::error::Error for ParseError {
    #[allow(deprecated)]
    fn description(&self) -> &str {
        "parser error, see to_string() for details"
    }
}

pub(crate) const OUT_OF_RANGE: ParseError = ParseError(ParseErrorKind::OutOfRange);
pub(crate) const IMPOSSIBLE: ParseError = ParseError(ParseErrorKind::Impossible);
pub(crate) const NOT_ENOUGH: ParseError = ParseError(ParseErrorKind::NotEnough);
pub(crate) const INVALID: ParseError = ParseError(ParseErrorKind::Invalid);
pub(crate) const TOO_SHORT: ParseError = ParseError(ParseErrorKind::TooShort);
pub(crate) const TOO_LONG: ParseError = ParseError(ParseErrorKind::TooLong);
pub(crate) const BAD_FORMAT: ParseError = ParseError(ParseErrorKind::BadFormat);

/// How many fraction digits RFC 3339 output carries.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum SecondsFormat {
    Secs,
    Millis,
    Micros,
    Nanos,
    /// As many as needed: none, 3, 6 or 9.
    AutoSi,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pad {
    None,
    Zero,
    Space,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Numeric {
    Year,
    YearDiv100,
    YearMod100,
    Month,
    Day,
    Ordinal,
    Hour,
    Hour12,
    Minute,
    Second,
    Nanosecond,
    Timestamp,
    NumDaysFromSun,
    WeekdayFromMon,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fixed {
    ShortMonthName,
    LongMonthName,
    ShortWeekdayName,
    LongWeekdayName,
    LowerAmPm,
    UpperAmPm,
    Nanosecond,
    Nanosecond3,
    Nanosecond6,
    Nanosecond9,
    Nanosecond3NoDot,
    Nanosecond6NoDot,
    Nanosecond9NoDot,
    TimezoneName,
    TimezoneOffset,
    TimezoneOffsetColon,
    TimezoneOffsetDoubleColon,
    TimezoneOffsetTripleColon,
    Rfc3339,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Item<'a> {
    Literal(&'a str),
    Space(&'a str),
    Numeric(Numeric, Pad),
    Fixed(Fixed),
    Error,
}

/// Splits a strftime pattern into items, the way chrono's `StrftimeItems` does.
fn items(fmt: &str) -> Vec<Item<'_>> {
    use Item::{Fixed as F, Literal, Space};
    use Numeric::*;
    let num0 = |n| Item::Numeric(n, Pad::Zero);
    let nums = |n| Item::Numeric(n, Pad::Space);
    let num = |n| Item::Numeric(n, Pad::None);

    let mut out = Vec::new();
    let mut rest = fmt;
    while let Some(first) = rest.chars().next() {
        if first != '%' {
            let is_space = first.is_whitespace();
            let end = rest
                .find(|c: char| if is_space { !c.is_whitespace() } else { c.is_whitespace() || c == '%' })
                .unwrap_or(rest.len());
            out.push(if is_space { Space(&rest[..end]) } else { Literal(&rest[..end]) });
            rest = &rest[end..];
            continue;
        }
        rest = &rest[1..];
        let mut chars = rest.chars();
        let Some(mut spec) = chars.next() else {
            out.push(Item::Error);
            break;
        };
        rest = chars.as_str();
        let pad_override = match spec {
            '-' => Some(Pad::None),
            '0' => Some(Pad::Zero),
            '_' => Some(Pad::Space),
            _ => None,
        };
        if pad_override.is_some() {
            let mut chars = rest.chars();
            match chars.next() {
                Some(c) => {
                    spec = c;
                    rest = chars.as_str();
                }
                None => {
                    out.push(Item::Error);
                    break;
                }
            }
        }
        let expanded: Vec<Item> = match spec {
            'A' => vec![F(Fixed::LongWeekdayName)],
            'B' => vec![F(Fixed::LongMonthName)],
            'C' => vec![num0(YearDiv100)],
            'D' => vec![num0(Month), Literal("/"), num0(Day), Literal("/"), num0(YearMod100)],
            'F' => vec![num0(Year), Literal("-"), num0(Month), Literal("-"), num0(Day)],
            'H' => vec![num0(Hour)],
            'I' => vec![num0(Hour12)],
            'M' => vec![num0(Minute)],
            'P' => vec![F(Fixed::LowerAmPm)],
            'R' => vec![num0(Hour), Literal(":"), num0(Minute)],
            'S' => vec![num0(Second)],
            'T' => vec![num0(Hour), Literal(":"), num0(Minute), Literal(":"), num0(Second)],
            'Y' => vec![num0(Year)],
            'Z' => vec![F(Fixed::TimezoneName)],
            'a' => vec![F(Fixed::ShortWeekdayName)],
            'b' | 'h' => vec![F(Fixed::ShortMonthName)],
            'd' => vec![num0(Day)],
            'e' => vec![nums(Day)],
            'f' => vec![num0(Nanosecond)],
            'j' => vec![num0(Ordinal)],
            'k' => vec![nums(Hour)],
            'l' => vec![nums(Hour12)],
            'm' => vec![num0(Month)],
            'n' => vec![Space("\n")],
            'p' => vec![F(Fixed::UpperAmPm)],
            's' => vec![num(Timestamp)],
            't' => vec![Space("\t")],
            'u' => vec![num(WeekdayFromMon)],
            'w' => vec![num(NumDaysFromSun)],
            'y' => vec![num0(YearMod100)],
            'z' => vec![F(Fixed::TimezoneOffset)],
            '+' => vec![F(Fixed::Rfc3339)],
            ':' => {
                if let Some(r) = rest.strip_prefix("::z") {
                    rest = r;
                    vec![F(Fixed::TimezoneOffsetTripleColon)]
                } else if let Some(r) = rest.strip_prefix(":z") {
                    rest = r;
                    vec![F(Fixed::TimezoneOffsetDoubleColon)]
                } else if let Some(r) = rest.strip_prefix('z') {
                    rest = r;
                    vec![F(Fixed::TimezoneOffsetColon)]
                } else {
                    vec![Item::Error]
                }
            }
            '.' | '3' | '6' | '9' => {
                let (digits, rest_after) = if spec == '.' {
                    let mut c = rest.chars();
                    match c.next() {
                        Some(d) => (Some(d), c.as_str()),
                        None => (None, rest),
                    }
                } else {
                    (Some(spec), rest)
                };
                let Some(digits) = digits else {
                    out.push(Item::Error);
                    break;
                };
                if spec == '.' && digits == 'f' {
                    rest = rest_after;
                    vec![F(Fixed::Nanosecond)]
                } else {
                    let mut c = rest_after.chars();
                    match (c.next(), digits) {
                        (Some('f'), '3' | '6' | '9') => {
                            rest = c.as_str();
                            let fixed = match (spec == '.', digits) {
                                (true, '3') => Fixed::Nanosecond3,
                                (true, '6') => Fixed::Nanosecond6,
                                (true, _) => Fixed::Nanosecond9,
                                (false, '3') => Fixed::Nanosecond3NoDot,
                                (false, '6') => Fixed::Nanosecond6NoDot,
                                (false, _) => Fixed::Nanosecond9NoDot,
                            };
                            vec![F(fixed)]
                        }
                        (None, _) => {
                            out.push(Item::Error);
                            break;
                        }
                        (Some(_), _) => {
                            rest = c.as_str();
                            vec![Item::Error]
                        }
                    }
                }
            }
            '%' => vec![Literal("%")],
            _ => vec![Item::Error],
        };
        match (pad_override, expanded.as_slice()) {
            (None, _) => out.extend(expanded),
            (Some(pad), [Item::Numeric(n, _)]) => out.push(Item::Numeric(*n, pad)),
            (Some(_), _) => out.push(Item::Error),
        }
    }
    out
}

const SHORT_MONTHS: [&str; 12] =
    ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const LONG_MONTHS: [&str; 12] = [
    "January", "February", "March", "April", "May", "June", "July", "August", "September",
    "October", "November", "December",
];
const SHORT_WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const LONG_WEEKDAYS: [&str; 7] =
    ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

/// A time waiting to be written with a strftime pattern.
#[derive(Debug, Clone)]
pub struct DelayedFormat<'a> {
    date: Option<NaiveDate>,
    time: Option<NaiveTime>,
    off: Option<(String, FixedOffset)>,
    fmt: &'a str,
}

impl<'a> DelayedFormat<'a> {
    pub(crate) fn new(
        date: Option<NaiveDate>,
        time: Option<NaiveTime>,
        off: Option<(String, FixedOffset)>,
        fmt: &'a str,
    ) -> DelayedFormat<'a> {
        DelayedFormat { date, time, off, fmt }
    }

    /// Writes the formatted time to `w`.
    pub fn write_to(&self, w: &mut impl Write) -> fmt::Result {
        for item in items(self.fmt) {
            match item {
                Item::Literal(s) | Item::Space(s) => w.write_str(s)?,
                Item::Numeric(spec, pad) => self.format_numeric(w, spec, pad)?,
                Item::Fixed(spec) => self.format_fixed(w, spec)?,
                Item::Error => return Err(fmt::Error),
            }
        }
        Ok(())
    }

    fn format_numeric(&self, w: &mut impl Write, spec: Numeric, pad: Pad) -> fmt::Result {
        use Numeric::*;
        match (spec, self.date, self.time) {
            (Year, Some(d), _) => write_year(w, d.year(), pad),
            (YearDiv100, Some(d), _) => write_two(w, d.year().div_euclid(100) as u8, pad),
            (YearMod100, Some(d), _) => write_two(w, d.year().rem_euclid(100) as u8, pad),
            (Month, Some(d), _) => write_two(w, d.month() as u8, pad),
            (Day, Some(d), _) => write_two(w, d.day() as u8, pad),
            (NumDaysFromSun, Some(d), _) => write_one(w, d.weekday().num_days_from_sunday() as u8),
            (WeekdayFromMon, Some(d), _) => write_one(w, d.weekday().number_from_monday() as u8),
            (Ordinal, Some(d), _) => write_n(w, 3, d.ordinal() as i64, pad, false),
            (Hour, _, Some(t)) => write_two(w, t.hour() as u8, pad),
            (Hour12, _, Some(t)) => write_two(w, hour12(t).1 as u8, pad),
            (Minute, _, Some(t)) => write_two(w, t.minute() as u8, pad),
            (Second, _, Some(t)) => {
                write_two(w, (t.second() + t.nanosecond() / 1_000_000_000) as u8, pad)
            }
            (Nanosecond, _, Some(t)) => {
                write_n(w, 9, (t.nanosecond() % 1_000_000_000) as i64, pad, false)
            }
            (Timestamp, Some(d), Some(t)) => {
                let offset = self.off.as_ref().map(|(_, o)| i64::from(o.local_minus_utc()));
                let timestamp = d.and_time(t).and_utc().timestamp() - offset.unwrap_or(0);
                write_n(w, 9, timestamp, pad, false)
            }
            _ => Err(fmt::Error),
        }
    }

    fn format_fixed(&self, w: &mut impl Write, spec: Fixed) -> fmt::Result {
        use Fixed::*;
        match (spec, self.date, self.time, self.off.as_ref()) {
            (ShortMonthName, Some(d), _, _) => w.write_str(SHORT_MONTHS[d.month() as usize - 1]),
            (LongMonthName, Some(d), _, _) => w.write_str(LONG_MONTHS[d.month() as usize - 1]),
            (ShortWeekdayName, Some(d), _, _) => {
                w.write_str(SHORT_WEEKDAYS[d.weekday().num_days_from_sunday() as usize])
            }
            (LongWeekdayName, Some(d), _, _) => {
                w.write_str(LONG_WEEKDAYS[d.weekday().num_days_from_sunday() as usize])
            }
            (LowerAmPm, _, Some(t), _) => w.write_str(if hour12(t).0 { "pm" } else { "am" }),
            (UpperAmPm, _, Some(t), _) => w.write_str(if hour12(t).0 { "PM" } else { "AM" }),
            (Nanosecond, _, Some(t), _) => {
                let nano = t.nanosecond() % 1_000_000_000;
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
            (Nanosecond3, _, Some(t), _) => write!(w, ".{:03}", t.nanosecond() / 1_000_000 % 1000),
            (Nanosecond6, _, Some(t), _) => write!(w, ".{:06}", t.nanosecond() / 1_000 % 1_000_000),
            (Nanosecond9, _, Some(t), _) => write!(w, ".{:09}", t.nanosecond() % 1_000_000_000),
            (Nanosecond3NoDot, _, Some(t), _) => {
                write!(w, "{:03}", t.nanosecond() / 1_000_000 % 1_000)
            }
            (Nanosecond6NoDot, _, Some(t), _) => {
                write!(w, "{:06}", t.nanosecond() / 1_000 % 1_000_000)
            }
            (Nanosecond9NoDot, _, Some(t), _) => {
                write!(w, "{:09}", t.nanosecond() % 1_000_000_000)
            }
            (TimezoneName, _, _, Some((name, _))) => write!(w, "{name}"),
            (TimezoneOffset, _, _, Some((_, off))) => {
                write_offset(w, *off, OffsetPrecision::Minutes, false, false)
            }
            (TimezoneOffsetColon, _, _, Some((_, off))) => {
                write_offset(w, *off, OffsetPrecision::Minutes, true, false)
            }
            (TimezoneOffsetDoubleColon, _, _, Some((_, off))) => {
                write_offset(w, *off, OffsetPrecision::Seconds, true, false)
            }
            (TimezoneOffsetTripleColon, _, _, Some((_, off))) => {
                write_offset(w, *off, OffsetPrecision::Hours, false, false)
            }
            (Rfc3339, Some(d), Some(t), Some((_, off))) => {
                write_rfc3339(w, NaiveDateTime::new(d, t), *off, SecondsFormat::AutoSi, false)
            }
            _ => Err(fmt::Error),
        }
    }
}

impl fmt::Display for DelayedFormat<'_> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let mut result = String::new();
        self.write_to(&mut result)?;
        f.pad(&result)
    }
}

/// `(is_pm, hour on a 12-hour clock)`.
fn hour12(t: NaiveTime) -> (bool, u32) {
    let hour = t.hour();
    let mut hour12 = hour % 12;
    if hour12 == 0 {
        hour12 = 12;
    }
    (hour >= 12, hour12)
}

fn write_one(w: &mut impl Write, v: u8) -> fmt::Result {
    w.write_char((b'0' + v) as char)
}

fn write_two(w: &mut impl Write, v: u8, pad: Pad) -> fmt::Result {
    let ones = b'0' + v % 10;
    match (v / 10, pad) {
        (0, Pad::None) => {}
        (0, Pad::Space) => w.write_char(' ')?,
        (tens, _) => w.write_char((b'0' + tens) as char)?,
    }
    w.write_char(ones as char)
}

fn write_year(w: &mut impl Write, year: i32, pad: Pad) -> fmt::Result {
    if (1000..=9999).contains(&year) {
        write_hundreds(w, (year / 100) as u8)?;
        write_hundreds(w, (year % 100) as u8)
    } else {
        write_n(w, 4, year as i64, pad, !(0..10_000).contains(&year))
    }
}

fn write_n(w: &mut impl Write, n: usize, v: i64, pad: Pad, always_sign: bool) -> fmt::Result {
    if always_sign {
        match pad {
            Pad::None => write!(w, "{v:+}"),
            Pad::Zero => write!(w, "{:+01$}", v, n + 1),
            Pad::Space => write!(w, "{:+1$}", v, n + 1),
        }
    } else {
        match pad {
            Pad::None => write!(w, "{v}"),
            Pad::Zero => write!(w, "{v:0n$}"),
            Pad::Space => write!(w, "{v:n$}"),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OffsetPrecision {
    Hours,
    Minutes,
    Seconds,
}

/// Writes a UTC offset with zero padding, as chrono's `OffsetFormat` does.
fn write_offset(
    w: &mut impl Write,
    off: FixedOffset,
    precision: OffsetPrecision,
    colons: bool,
    allow_zulu: bool,
) -> fmt::Result {
    let off = off.local_minus_utc();
    if allow_zulu && off == 0 {
        return w.write_char('Z');
    }
    let (sign, off) = if off < 0 { ('-', -off) } else { ('+', off) };
    let (hours, mins, secs) = match precision {
        OffsetPrecision::Hours => ((off / 3600) as u8, 0, 0),
        OffsetPrecision::Minutes => {
            let minutes = (off + 30) / 60;
            ((minutes / 60) as u8, (minutes % 60) as u8, 0)
        }
        OffsetPrecision::Seconds => {
            let minutes = off / 60;
            ((minutes / 60) as u8, (minutes % 60) as u8, (off % 60) as u8)
        }
    };
    w.write_char(sign)?;
    if hours < 10 {
        w.write_char('0')?;
        w.write_char((b'0' + hours) as char)?;
    } else {
        write_hundreds(w, hours)?;
    }
    if precision != OffsetPrecision::Hours {
        if colons {
            w.write_char(':')?;
        }
        write_hundreds(w, mins)?;
    }
    if precision == OffsetPrecision::Seconds {
        if colons {
            w.write_char(':')?;
        }
        write_hundreds(w, secs)?;
    }
    Ok(())
}

/// Writes `dt` with offset `off` as RFC 3339, as chrono's `write_rfc3339` does.
pub(crate) fn write_rfc3339(
    w: &mut impl Write,
    dt: NaiveDateTime,
    off: FixedOffset,
    secform: SecondsFormat,
    use_z: bool,
) -> fmt::Result {
    let year = dt.date().year();
    if (0..=9999).contains(&year) {
        write_hundreds(w, (year / 100) as u8)?;
        write_hundreds(w, (year % 100) as u8)?;
    } else {
        write!(w, "{year:+05}")?;
    }
    w.write_char('-')?;
    write_hundreds(w, dt.date().month() as u8)?;
    w.write_char('-')?;
    write_hundreds(w, dt.date().day() as u8)?;
    w.write_char('T')?;

    let (hour, min, mut sec) = dt.time().hms();
    let mut nano = dt.time().nanosecond();
    if nano >= 1_000_000_000 {
        sec += 1;
        nano -= 1_000_000_000;
    }
    write_hundreds(w, hour as u8)?;
    w.write_char(':')?;
    write_hundreds(w, min as u8)?;
    w.write_char(':')?;
    write_hundreds(w, sec as u8)?;

    match secform {
        SecondsFormat::Secs => {}
        SecondsFormat::Millis => write!(w, ".{:03}", nano / 1_000_000)?,
        SecondsFormat::Micros => write!(w, ".{:06}", nano / 1000)?,
        SecondsFormat::Nanos => write!(w, ".{nano:09}")?,
        SecondsFormat::AutoSi => {
            if nano == 0 {
            } else if nano % 1_000_000 == 0 {
                write!(w, ".{:03}", nano / 1_000_000)?
            } else if nano % 1_000 == 0 {
                write!(w, ".{:06}", nano / 1_000)?
            } else {
                write!(w, ".{nano:09}")?
            }
        }
    };
    write_offset(w, off, OffsetPrecision::Minutes, true, use_z)
}

/// Fields read from text, resolved into a time the way chrono's `Parsed` is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Parsed {
    year: Option<i32>,
    month: Option<u32>,
    day: Option<u32>,
    weekday: Option<Weekday>,
    hour_div_12: Option<u32>,
    hour_mod_12: Option<u32>,
    minute: Option<u32>,
    second: Option<u32>,
    nanosecond: Option<u32>,
    offset: Option<i32>,
}

fn set_if_consistent<T: PartialEq>(old: &mut Option<T>, new: T) -> ParseResult<()> {
    match old {
        Some(old) if *old != new => Err(IMPOSSIBLE),
        Some(_) => Ok(()),
        None => {
            *old = Some(new);
            Ok(())
        }
    }
}

impl Parsed {
    fn set_year(&mut self, value: i64) -> ParseResult<()> {
        set_if_consistent(&mut self.year, i32::try_from(value).map_err(|_| OUT_OF_RANGE)?)
    }

    fn set_month(&mut self, value: i64) -> ParseResult<()> {
        if !(1..=12).contains(&value) {
            return Err(OUT_OF_RANGE);
        }
        set_if_consistent(&mut self.month, value as u32)
    }

    fn set_day(&mut self, value: i64) -> ParseResult<()> {
        if !(1..=31).contains(&value) {
            return Err(OUT_OF_RANGE);
        }
        set_if_consistent(&mut self.day, value as u32)
    }

    fn set_weekday(&mut self, value: Weekday) -> ParseResult<()> {
        set_if_consistent(&mut self.weekday, value)
    }

    fn set_ampm(&mut self, value: bool) -> ParseResult<()> {
        set_if_consistent(&mut self.hour_div_12, value as u32)
    }

    fn set_hour12(&mut self, mut value: i64) -> ParseResult<()> {
        if !(1..=12).contains(&value) {
            return Err(OUT_OF_RANGE);
        }
        if value == 12 {
            value = 0
        }
        set_if_consistent(&mut self.hour_mod_12, value as u32)
    }

    fn set_hour(&mut self, value: i64) -> ParseResult<()> {
        let (hour_div_12, hour_mod_12) = match value {
            hour @ 0..=11 => (0, hour as u32),
            hour @ 12..=23 => (1, hour as u32 - 12),
            _ => return Err(OUT_OF_RANGE),
        };
        set_if_consistent(&mut self.hour_div_12, hour_div_12)?;
        set_if_consistent(&mut self.hour_mod_12, hour_mod_12)
    }

    fn set_minute(&mut self, value: i64) -> ParseResult<()> {
        if !(0..=59).contains(&value) {
            return Err(OUT_OF_RANGE);
        }
        set_if_consistent(&mut self.minute, value as u32)
    }

    fn set_second(&mut self, value: i64) -> ParseResult<()> {
        if !(0..=60).contains(&value) {
            return Err(OUT_OF_RANGE);
        }
        set_if_consistent(&mut self.second, value as u32)
    }

    fn set_nanosecond(&mut self, value: i64) -> ParseResult<()> {
        if !(0..=999_999_999).contains(&value) {
            return Err(OUT_OF_RANGE);
        }
        set_if_consistent(&mut self.nanosecond, value as u32)
    }

    fn set_offset(&mut self, value: i64) -> ParseResult<()> {
        set_if_consistent(&mut self.offset, i32::try_from(value).map_err(|_| OUT_OF_RANGE)?)
    }

    pub(crate) fn to_naive_date(&self) -> ParseResult<NaiveDate> {
        let (Some(year), Some(month), Some(day)) = (self.year, self.month, self.day) else {
            return Err(NOT_ENOUGH);
        };
        let date = NaiveDate::from_ymd_opt(year, month, day).ok_or(OUT_OF_RANGE)?;
        if let Some(weekday) = self.weekday {
            if weekday != date.weekday() {
                return Err(IMPOSSIBLE);
            }
        }
        Ok(date)
    }

    pub(crate) fn to_naive_time(&self) -> ParseResult<NaiveTime> {
        let hour_div_12 = match self.hour_div_12 {
            Some(v @ 0..=1) => v,
            Some(_) => return Err(OUT_OF_RANGE),
            None => return Err(NOT_ENOUGH),
        };
        let hour_mod_12 = match self.hour_mod_12 {
            Some(v @ 0..=11) => v,
            Some(_) => return Err(OUT_OF_RANGE),
            None => return Err(NOT_ENOUGH),
        };
        let hour = hour_div_12 * 12 + hour_mod_12;
        let minute = match self.minute {
            Some(v @ 0..=59) => v,
            Some(_) => return Err(OUT_OF_RANGE),
            None => return Err(NOT_ENOUGH),
        };
        let (second, mut nano) = match self.second.unwrap_or(0) {
            v @ 0..=59 => (v, 0),
            60 => (59, 1_000_000_000),
            _ => return Err(OUT_OF_RANGE),
        };
        nano += match (self.nanosecond, self.second) {
            (Some(v @ 0..=999_999_999), Some(_)) => v,
            (Some(0..=999_999_999), None) => return Err(NOT_ENOUGH),
            (Some(_), _) => return Err(OUT_OF_RANGE),
            (None, _) => 0,
        };
        NaiveTime::from_hms_nano_opt(hour, minute, second, nano).ok_or(OUT_OF_RANGE)
    }

    pub(crate) fn to_naive_datetime(&self) -> ParseResult<NaiveDateTime> {
        let date = self.to_naive_date();
        let time = self.to_naive_time();
        match (date, time) {
            (Ok(date), Ok(time)) => Ok(date.and_time(time)),
            (Err(e), _) | (_, Err(e)) => Err(e),
        }
    }

    pub(crate) fn to_datetime(&self) -> ParseResult<DateTime<FixedOffset>> {
        let Some(offset) = self.offset else {
            return Err(NOT_ENOUGH);
        };
        let datetime = self.to_naive_datetime()?;
        let offset = FixedOffset::east_opt(offset).ok_or(OUT_OF_RANGE)?;
        match offset.from_local_datetime(&datetime) {
            MappedLocalTime::None => Err(IMPOSSIBLE),
            MappedLocalTime::Single(t) => Ok(t),
            MappedLocalTime::Ambiguous(..) => Err(NOT_ENOUGH),
        }
    }
}

/// Reads `s` with a strftime pattern; leftover text is `TOO_LONG`.
pub(crate) fn parse_with_pattern(s: &str, fmt: &str) -> ParseResult<Parsed> {
    let mut parsed = Parsed::default();
    match parse_items(&mut parsed, s, &items(fmt))? {
        "" => Ok(parsed),
        _ => Err(TOO_LONG),
    }
}

/// chrono's `parse_internal`: reads items in order and returns the rest.
/// Numeric items Misa never parses (`%C %y %j %s %u %w`) and `%+` are
/// `BAD_FORMAT` here.
fn parse_items<'b>(parsed: &mut Parsed, mut s: &'b str, items: &[Item<'_>]) -> ParseResult<&'b str> {
    macro_rules! try_consume {
        ($e:expr) => {{
            let (s_, v) = $e?;
            s = s_;
            v
        }};
    }
    for item in items {
        match *item {
            Item::Literal(prefix) => {
                if s.len() < prefix.len() {
                    return Err(TOO_SHORT);
                }
                if !s.starts_with(prefix) {
                    return Err(INVALID);
                }
                s = &s[prefix.len()..];
            }
            Item::Space(_) => s = s.trim_start(),
            Item::Numeric(spec, _) => {
                type Setter = fn(&mut Parsed, i64) -> ParseResult<()>;
                let (width, signed, set): (usize, bool, Setter) = match spec {
                    Numeric::Year => (4, true, Parsed::set_year),
                    Numeric::Month => (2, false, Parsed::set_month),
                    Numeric::Day => (2, false, Parsed::set_day),
                    Numeric::Hour => (2, false, Parsed::set_hour),
                    Numeric::Hour12 => (2, false, Parsed::set_hour12),
                    Numeric::Minute => (2, false, Parsed::set_minute),
                    Numeric::Second => (2, false, Parsed::set_second),
                    Numeric::Nanosecond => (9, false, Parsed::set_nanosecond),
                    _ => return Err(BAD_FORMAT),
                };
                s = s.trim_start();
                let v = if signed {
                    if let Some(rest) = s.strip_prefix('-') {
                        let v = try_consume!(scan::number(rest, 1, usize::MAX));
                        0i64.checked_sub(v).ok_or(OUT_OF_RANGE)?
                    } else if let Some(rest) = s.strip_prefix('+') {
                        try_consume!(scan::number(rest, 1, usize::MAX))
                    } else {
                        try_consume!(scan::number(s, 1, width))
                    }
                } else {
                    try_consume!(scan::number(s, 1, width))
                };
                set(parsed, v)?;
            }
            Item::Fixed(spec) => match spec {
                Fixed::ShortMonthName => {
                    let month0 = try_consume!(scan::short_month0(s));
                    parsed.set_month(i64::from(month0) + 1)?;
                }
                Fixed::LongMonthName => {
                    let month0 = try_consume!(scan::short_or_long_month0(s));
                    parsed.set_month(i64::from(month0) + 1)?;
                }
                Fixed::ShortWeekdayName => {
                    let weekday = try_consume!(scan::short_weekday(s));
                    parsed.set_weekday(weekday)?;
                }
                Fixed::LongWeekdayName => {
                    let weekday = try_consume!(scan::short_or_long_weekday(s));
                    parsed.set_weekday(weekday)?;
                }
                Fixed::LowerAmPm | Fixed::UpperAmPm => {
                    if s.len() < 2 {
                        return Err(TOO_SHORT);
                    }
                    let ampm = match (s.as_bytes()[0] | 32, s.as_bytes()[1] | 32) {
                        (b'a', b'm') => false,
                        (b'p', b'm') => true,
                        _ => return Err(INVALID),
                    };
                    parsed.set_ampm(ampm)?;
                    s = &s[2..];
                }
                Fixed::Nanosecond => {
                    if let Some(rest) = s.strip_prefix('.') {
                        let nano = try_consume!(scan::nanosecond(rest));
                        parsed.set_nanosecond(i64::from(nano))?;
                    }
                }
                Fixed::Nanosecond3 | Fixed::Nanosecond6 | Fixed::Nanosecond9 => {
                    if let Some(rest) = s.strip_prefix('.') {
                        let digits = fraction_digits(spec);
                        let nano = try_consume!(scan::nanosecond_fixed(rest, digits));
                        parsed.set_nanosecond(nano)?;
                    }
                }
                Fixed::Nanosecond3NoDot | Fixed::Nanosecond6NoDot | Fixed::Nanosecond9NoDot => {
                    let digits = fraction_digits(spec);
                    if s.len() < digits {
                        return Err(TOO_SHORT);
                    }
                    let nano = try_consume!(scan::nanosecond_fixed(s, digits));
                    parsed.set_nanosecond(nano)?;
                }
                Fixed::TimezoneName => {
                    s = s.trim_start_matches(|c: char| !c.is_whitespace());
                }
                Fixed::TimezoneOffset
                | Fixed::TimezoneOffsetColon
                | Fixed::TimezoneOffsetDoubleColon
                | Fixed::TimezoneOffsetTripleColon => {
                    let offset = try_consume!(scan::timezone_offset(
                        s.trim_start(),
                        scan::colon_or_space,
                        false,
                        false,
                        true,
                    ));
                    parsed.set_offset(i64::from(offset))?;
                }
                Fixed::Rfc3339 => return Err(BAD_FORMAT),
            },
            Item::Error => return Err(BAD_FORMAT),
        }
    }
    Ok(s)
}

fn fraction_digits(spec: Fixed) -> usize {
    match spec {
        Fixed::Nanosecond3 | Fixed::Nanosecond3NoDot => 3,
        Fixed::Nanosecond6 | Fixed::Nanosecond6NoDot => 6,
        _ => 9,
    }
}

/// chrono's strict `DateTime::parse_from_rfc3339`.
pub(crate) fn parse_rfc3339(mut s: &str) -> ParseResult<DateTime<FixedOffset>> {
    macro_rules! try_consume {
        ($e:expr) => {{
            let (s_, v) = $e?;
            s = s_;
            v
        }};
    }
    fn digit(bytes: &[u8], index: usize) -> ParseResult<u8> {
        match bytes[index].is_ascii_digit() {
            true => Ok(bytes[index] - b'0'),
            false => Err(INVALID),
        }
    }

    let bytes = s.as_bytes();
    if bytes.len() < 19 {
        return Err(TOO_SHORT);
    }
    let fixed = &bytes[..19];
    let year = digit(fixed, 0)? as u16 * 1000
        + digit(fixed, 1)? as u16 * 100
        + digit(fixed, 2)? as u16 * 10
        + digit(fixed, 3)? as u16;
    if bytes.get(4) != Some(&b'-') {
        return Err(INVALID);
    }
    let month = digit(fixed, 5)? * 10 + digit(fixed, 6)?;
    if bytes.get(7) != Some(&b'-') {
        return Err(INVALID);
    }
    let day = digit(fixed, 8)? * 10 + digit(fixed, 9)?;
    let date =
        NaiveDate::from_ymd_opt(year as i32, month as u32, day as u32).ok_or(OUT_OF_RANGE)?;
    if !matches!(bytes.get(10), Some(&b't' | &b'T' | &b' ')) {
        return Err(INVALID);
    }
    let hour = digit(fixed, 11)? * 10 + digit(fixed, 12)?;
    if bytes.get(13) != Some(&b':') {
        return Err(INVALID);
    }
    let min = digit(fixed, 14)? * 10 + digit(fixed, 15)?;
    if bytes.get(16) != Some(&b':') {
        return Err(INVALID);
    }
    let sec = digit(fixed, 17)? * 10 + digit(fixed, 18)?;
    let (sec, extra_nanos) = match sec {
        60 => (59, 1_000_000_000),
        _ => (sec, 0),
    };
    let nano = if bytes.get(19) == Some(&b'.') {
        let nanosecond = try_consume!(scan::nanosecond(&s[20..]));
        extra_nanos + nanosecond
    } else {
        s = &s[19..];
        extra_nanos
    };
    let time = NaiveTime::from_hms_nano_opt(hour as u32, min as u32, sec as u32, nano)
        .ok_or(OUT_OF_RANGE)?;
    let offset = try_consume!(scan::timezone_offset(s, |s| scan::char(s, b':'), true, false, true));
    if !s.is_empty() {
        return Err(TOO_LONG);
    }
    let tz = FixedOffset::east_opt(offset).ok_or(OUT_OF_RANGE)?;
    match date.and_time(time).and_local_timezone(tz) {
        MappedLocalTime::Single(dt) => Ok(dt),
        MappedLocalTime::Ambiguous(_, _) | MappedLocalTime::None => unreachable!(),
    }
}

/// chrono's `FromStr for DateTime<FixedOffset>`: RFC 3339 that also accepts
/// a space or `T`, spaces around separators, `UTC`, and offsets without a colon.
pub(crate) fn parse_rfc3339_relaxed(s: &str) -> ParseResult<DateTime<FixedOffset>> {
    const DATE_ITEMS: &[Item<'static>] = &[
        Item::Numeric(Numeric::Year, Pad::Zero),
        Item::Space(""),
        Item::Literal("-"),
        Item::Numeric(Numeric::Month, Pad::Zero),
        Item::Space(""),
        Item::Literal("-"),
        Item::Numeric(Numeric::Day, Pad::Zero),
    ];
    const TIME_ITEMS: &[Item<'static>] = &[
        Item::Numeric(Numeric::Hour, Pad::Zero),
        Item::Space(""),
        Item::Literal(":"),
        Item::Numeric(Numeric::Minute, Pad::Zero),
        Item::Space(""),
        Item::Literal(":"),
        Item::Numeric(Numeric::Second, Pad::Zero),
        Item::Fixed(Fixed::Nanosecond),
        Item::Space(""),
    ];

    let mut parsed = Parsed::default();
    let mut s = parse_items(&mut parsed, s, DATE_ITEMS)?;
    s = match s.as_bytes().first() {
        Some(&b't' | &b'T' | &b' ') => &s[1..],
        Some(_) => return Err(INVALID),
        None => return Err(TOO_SHORT),
    };
    s = parse_items(&mut parsed, s, TIME_ITEMS)?;
    s = s.trim_start();
    let (s, offset) = if s.len() >= 3 && "UTC".as_bytes().eq_ignore_ascii_case(&s.as_bytes()[..3]) {
        (&s[3..], 0)
    } else {
        scan::timezone_offset(s, scan::colon_or_space, true, false, true)?
    };
    parsed.set_offset(i64::from(offset))?;
    if !s.trim_start().is_empty() {
        return Err(TOO_LONG);
    }
    parsed.to_datetime()
}
