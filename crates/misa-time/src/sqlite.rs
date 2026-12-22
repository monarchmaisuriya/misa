//! SQLite encode and decode for the time types.
//!
//! Every rule follows the chrono glue in sqlx-sqlite 0.9.1
//! (`src/types/chrono.rs`), so a value written or read here is the same
//! text, and reads the same rows, as before.

use std::borrow::Cow;
use std::fmt::Display;
use std::sync::OnceLock;

use sqlx::encode::IsNull;
use sqlx::error::BoxDynError;
use sqlx::sqlite::{Sqlite, SqliteArgumentsBuffer, SqliteTypeInfo, SqliteValueRef};
use sqlx::{Decode, Encode, Type, TypeInfo, Value, ValueRef};

use crate::format::SecondsFormat;
use crate::naive::{NaiveDate, NaiveDateTime, NaiveTime};
use crate::offset::{FixedOffset, Local, Offset, TimeZone, Utc};
use crate::DateTime;

/// A type info sqlx-sqlite keeps private, built from its serde name.
fn type_info(cell: &'static OnceLock<SqliteTypeInfo>, name: &str) -> SqliteTypeInfo {
    cell.get_or_init(|| {
        serde_json::from_str(&format!("\"{name}\""))
            .expect("sqlx-sqlite names this data type")
    })
    .clone()
}

fn datetime_type() -> SqliteTypeInfo {
    static CELL: OnceLock<SqliteTypeInfo> = OnceLock::new();
    type_info(&CELL, "Datetime")
}

fn date_type() -> SqliteTypeInfo {
    static CELL: OnceLock<SqliteTypeInfo> = OnceLock::new();
    type_info(&CELL, "Date")
}

fn time_type() -> SqliteTypeInfo {
    static CELL: OnceLock<SqliteTypeInfo> = OnceLock::new();
    type_info(&CELL, "Time")
}

impl<Tz: TimeZone> Type<Sqlite> for DateTime<Tz> {
    fn type_info() -> SqliteTypeInfo {
        datetime_type()
    }

    fn compatible(ty: &SqliteTypeInfo) -> bool {
        <NaiveDateTime as Type<Sqlite>>::compatible(ty)
    }
}

impl Type<Sqlite> for NaiveDateTime {
    fn type_info() -> SqliteTypeInfo {
        datetime_type()
    }

    fn compatible(ty: &SqliteTypeInfo) -> bool {
        // INTEGER covers both of sqlx's integer kinds.
        matches!(ty.name(), "DATETIME" | "TEXT" | "INTEGER" | "REAL")
    }
}

impl Type<Sqlite> for NaiveDate {
    fn type_info() -> SqliteTypeInfo {
        date_type()
    }

    fn compatible(ty: &SqliteTypeInfo) -> bool {
        matches!(ty.name(), "DATE" | "TEXT")
    }
}

impl Type<Sqlite> for NaiveTime {
    fn type_info() -> SqliteTypeInfo {
        time_type()
    }

    fn compatible(ty: &SqliteTypeInfo) -> bool {
        matches!(ty.name(), "TIME" | "TEXT")
    }
}

impl<Tz: TimeZone> Encode<'_, Sqlite> for DateTime<Tz>
where
    Tz::Offset: Display,
{
    fn encode_by_ref(&self, buf: &mut SqliteArgumentsBuffer) -> Result<IsNull, BoxDynError> {
        Encode::<Sqlite>::encode(self.to_rfc3339_opts(SecondsFormat::AutoSi, false), buf)
    }
}

impl Encode<'_, Sqlite> for NaiveDateTime {
    fn encode_by_ref(&self, buf: &mut SqliteArgumentsBuffer) -> Result<IsNull, BoxDynError> {
        Encode::<Sqlite>::encode(self.format("%F %T%.f").to_string(), buf)
    }
}

impl Encode<'_, Sqlite> for NaiveDate {
    fn encode_by_ref(&self, buf: &mut SqliteArgumentsBuffer) -> Result<IsNull, BoxDynError> {
        Encode::<Sqlite>::encode(self.format("%F").to_string(), buf)
    }
}

impl Encode<'_, Sqlite> for NaiveTime {
    fn encode_by_ref(&self, buf: &mut SqliteArgumentsBuffer) -> Result<IsNull, BoxDynError> {
        Encode::<Sqlite>::encode(self.format("%T%.f").to_string(), buf)
    }
}

impl<'r> Decode<'r, Sqlite> for DateTime<Utc> {
    fn decode(value: SqliteValueRef<'r>) -> Result<Self, BoxDynError> {
        Ok(Utc.from_utc_datetime(&decode_datetime(value)?.naive_utc()))
    }
}

impl<'r> Decode<'r, Sqlite> for DateTime<Local> {
    fn decode(value: SqliteValueRef<'r>) -> Result<Self, BoxDynError> {
        Ok(Local.from_utc_datetime(&decode_datetime(value)?.naive_utc()))
    }
}

impl<'r> Decode<'r, Sqlite> for DateTime<FixedOffset> {
    fn decode(value: SqliteValueRef<'r>) -> Result<Self, BoxDynError> {
        decode_datetime(value)
    }
}

impl<'r> Decode<'r, Sqlite> for NaiveDateTime {
    fn decode(value: SqliteValueRef<'r>) -> Result<Self, BoxDynError> {
        Ok(decode_datetime(value)?.naive_local())
    }
}

impl<'r> Decode<'r, Sqlite> for NaiveDate {
    fn decode(value: SqliteValueRef<'r>) -> Result<Self, BoxDynError> {
        Ok(NaiveDate::parse_from_str(<&str as Decode<Sqlite>>::decode(value)?, "%F")?)
    }
}

impl<'r> Decode<'r, Sqlite> for NaiveTime {
    fn decode(value: SqliteValueRef<'r>) -> Result<Self, BoxDynError> {
        let value = <&str as Decode<Sqlite>>::decode(value)?;

        let sqlite_time_formats = &["%T.f", "%T%.f", "%R", "%RZ", "%T%.fZ", "%R%:z", "%T%.f%:z"];

        for format in sqlite_time_formats {
            if let Ok(dt) = NaiveTime::parse_from_str(value, format) {
                return Ok(dt);
            }
        }

        Err(format!("invalid time: {value}").into())
    }
}

/// The storage class of the value itself; the declared column type only for NULL.
enum Stored {
    Text,
    Integer,
    Real,
    Other,
}

fn decode_datetime(value: SqliteValueRef<'_>) -> Result<DateTime<FixedOffset>, BoxDynError> {
    let stored = match value.type_info() {
        Cow::Borrowed(info) => stored_kind(info),
        Cow::Owned(info) => stored_kind(&info),
    };

    let dt = match stored {
        Stored::Text => {
            let text = <&str as Decode<Sqlite>>::decode(value)?;
            return decode_datetime_from_text(text)
                .ok_or_else(|| format!("invalid datetime: {text}").into());
        }
        // A copy is read as a number, so the original can still be read as text
        // for the error, as sqlx does with one value.
        Stored::Integer => decode_datetime_from_int(<i64 as Decode<Sqlite>>::decode(value.to_owned().as_ref())?),
        Stored::Real => decode_datetime_from_float(<f64 as Decode<Sqlite>>::decode(value.to_owned().as_ref())?),
        Stored::Other => None,
    };

    if let Some(dt) = dt {
        Ok(dt)
    } else {
        Err(format!("invalid datetime: {}", <&str as Decode<Sqlite>>::decode(value)?).into())
    }
}

fn stored_kind(info: &SqliteTypeInfo) -> Stored {
    match info.name() {
        "TEXT" => Stored::Text,
        "INTEGER" => Stored::Integer,
        "REAL" => Stored::Real,
        _ => Stored::Other,
    }
}

fn decode_datetime_from_text(value: &str) -> Option<DateTime<FixedOffset>> {
    if let Ok(dt) = DateTime::parse_from_rfc3339(value) {
        return Some(dt);
    }

    let sqlite_datetime_formats = &[
        "%F %T%.f",
        "%F %R",
        "%F %RZ",
        "%F %R%:z",
        "%F %T%.fZ",
        "%F %T%.f%:z",
        "%FT%R",
        "%FT%RZ",
        "%FT%R%:z",
        "%FT%T%.f",
        "%FT%T%.fZ",
        "%FT%T%.f%:z",
    ];

    for format in sqlite_datetime_formats {
        if let Ok(dt) = DateTime::parse_from_str(value, format) {
            return Some(dt);
        }

        if let Ok(dt) = NaiveDateTime::parse_from_str(value, format) {
            return Some(Utc.fix().from_utc_datetime(&dt));
        }
    }

    None
}

fn decode_datetime_from_int(value: i64) -> Option<DateTime<FixedOffset>> {
    Utc.fix().timestamp_opt(value, 0).single()
}

fn decode_datetime_from_float(value: f64) -> Option<DateTime<FixedOffset>> {
    let epoch_in_julian_days = 2_440_587.5;
    let seconds_in_day = 86400.0;
    let timestamp = (value - epoch_in_julian_days) * seconds_in_day;

    if !timestamp.is_finite() {
        return None;
    }

    // Round down, so the fraction is never negative before 1970.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    {
        let seconds = timestamp.floor();
        let nanos = ((timestamp - seconds) * 1E9) as u32;

        Utc.fix().timestamp_opt(seconds as i64, nanos).single()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_type_infos_have_sqlx_names() {
        assert_eq!(datetime_type().name(), "DATETIME");
        assert_eq!(date_type().name(), "DATE");
        assert_eq!(time_type().name(), "TIME");
    }
}
