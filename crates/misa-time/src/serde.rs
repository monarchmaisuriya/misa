//! JSON and other serde forms, matching chrono 0.4.44's `serde` feature.

use core::fmt;

use serde::{de, ser};

use crate::format::{write_rfc3339, SecondsFormat};
use crate::offset::{FixedOffset, Local, Offset, TimeZone, Utc};
use crate::DateTime;

/// RFC 3339 text with `Z` for UTC, as many fraction digits as needed.
impl<Tz: TimeZone> ser::Serialize for DateTime<Tz> {
    fn serialize<S: ser::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        struct Rfc3339Text<'a, Tz: TimeZone>(&'a DateTime<Tz>);
        impl<Tz: TimeZone> fmt::Display for Rfc3339Text<'_, Tz> {
            fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
                write_rfc3339(f, self.0.naive_local(), self.0.offset().fix(), SecondsFormat::AutoSi, true)
            }
        }
        serializer.collect_str(&Rfc3339Text(self))
    }
}

struct DateTimeVisitor;

impl de::Visitor<'_> for DateTimeVisitor {
    type Value = DateTime<FixedOffset>;

    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("an RFC 3339 formatted date and time string")
    }

    fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
        value.parse().map_err(E::custom)
    }
}

impl<'de> de::Deserialize<'de> for DateTime<FixedOffset> {
    fn deserialize<D: de::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_str(DateTimeVisitor)
    }
}

impl<'de> de::Deserialize<'de> for DateTime<Utc> {
    fn deserialize<D: de::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_str(DateTimeVisitor).map(|dt| dt.with_timezone(&Utc))
    }
}

impl<'de> de::Deserialize<'de> for DateTime<Local> {
    fn deserialize<D: de::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_str(DateTimeVisitor).map(|dt| dt.with_timezone(&Local))
    }
}

fn invalid_ts<E: de::Error, T: fmt::Display>(value: T) -> E {
    E::custom(format_args!("value is not a legal timestamp: {value}"))
}

/// `#[serde(with = "misa_time::serde::ts_microseconds")]`: a UTC time stored
/// as whole microseconds since 1970-01-01.
pub mod ts_microseconds {
    use core::fmt;

    use serde::{de, ser};

    use super::invalid_ts;
    use crate::{DateTime, Utc};

    pub fn serialize<S: ser::Serializer>(dt: &DateTime<Utc>, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(dt.timestamp_micros())
    }

    pub fn deserialize<'de, D: de::Deserializer<'de>>(d: D) -> Result<DateTime<Utc>, D::Error> {
        d.deserialize_i64(MicrosecondsVisitor)
    }

    struct MicrosecondsVisitor;

    impl de::Visitor<'_> for MicrosecondsVisitor {
        type Value = DateTime<Utc>;

        fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
            formatter.write_str("a unix timestamp in microseconds")
        }

        fn visit_i64<E: de::Error>(self, value: i64) -> Result<Self::Value, E> {
            DateTime::from_timestamp_micros(value).ok_or_else(|| invalid_ts(value))
        }

        fn visit_u64<E: de::Error>(self, value: u64) -> Result<Self::Value, E> {
            DateTime::from_timestamp((value / 1_000_000) as i64, ((value % 1_000_000) * 1_000) as u32)
                .ok_or_else(|| invalid_ts(value))
        }
    }
}
