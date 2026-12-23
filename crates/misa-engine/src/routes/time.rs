use misa_time::{DateTime, Duration, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc};
use serde::{Deserialize, Deserializer};

/// Parse a relative time string like "16h ago", "2d ago", "30m ago", "1w ago"
/// into a `DateTime<Utc>` by subtracting from now.
fn parse_relative_time(s: &str) -> Option<DateTime<Utc>> {
    let s = s.trim();

    if s.eq_ignore_ascii_case("now") {
        return Some(Utc::now());
    }

    let trimmed = s.strip_suffix("ago").or(Some(s))?.trim();

    // Find where the numeric part ends and the unit starts
    let num_end = trimmed
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(trimmed.len());

    if num_end == 0 || num_end == trimmed.len() {
        return None;
    }

    let value: f64 = trimmed[..num_end].parse().ok()?;
    let unit = trimmed[num_end..].trim();

    let duration = match unit {
        "s" | "sec" | "second" | "seconds" => Duration::seconds(value as i64),
        "m" | "min" | "minute" | "minutes" => Duration::minutes(value as i64),
        "h" | "hr" | "hour" | "hours" => Duration::hours(value as i64),
        "d" | "day" | "days" => Duration::days(value as i64),
        "w" | "week" | "weeks" => Duration::weeks(value as i64),
        _ => return None,
    };

    Some(Utc::now() - duration)
}

/// Parse a time on this machine's local clock: `today` and `yesterday`
/// (midnight), a date `2024-01-15` (midnight), or a time of day today
/// (`9am`, `9:30pm`, `14:05`).
fn parse_local_clock_time(s: &str) -> Option<DateTime<Utc>> {
    let s = s.trim().to_ascii_lowercase();
    // A date and time with no zone, as models often write: read on the local clock.
    for format in ["%Y-%m-%dt%H:%M:%S", "%Y-%m-%dt%H:%M", "%Y-%m-%d %H:%M:%S", "%Y-%m-%d %H:%M"] {
        if let Ok(naive) = NaiveDateTime::parse_from_str(&s, format) {
            return Local.from_local_datetime(&naive).earliest().map(|t| t.with_timezone(&Utc));
        }
    }
    let today = Local::now().date_naive();
    let (date, time) = match s.as_str() {
        "today" => (today, NaiveTime::MIN),
        "yesterday" => (today.pred_opt()?, NaiveTime::MIN),
        _ => match NaiveDate::parse_from_str(&s, "%Y-%m-%d") {
            Ok(date) => (date, NaiveTime::MIN),
            Err(_) => (today, parse_time_of_day(&s)?),
        },
    };
    Local
        .from_local_datetime(&date.and_time(time))
        .earliest()
        .map(|t| t.with_timezone(&Utc))
}

/// `9am`, `12pm`, `9:30pm` (12-hour) or `14:05` (24-hour).
fn parse_time_of_day(s: &str) -> Option<NaiveTime> {
    let (clock, pm) = match (s.strip_suffix("am"), s.strip_suffix("pm")) {
        (Some(c), _) => (c.trim(), Some(false)),
        (_, Some(c)) => (c.trim(), Some(true)),
        _ => (s, None),
    };
    let (hour, minute) = match clock.split_once(':') {
        Some((h, m)) => (h.parse::<u32>().ok()?, m.parse::<u32>().ok()?),
        None if pm.is_some() => (clock.parse::<u32>().ok()?, 0),
        None => return None,
    };
    let hour = match pm {
        None => hour,
        Some(_) if !(1..=12).contains(&hour) => return None,
        Some(false) => hour % 12,
        Some(true) => hour % 12 + 12,
    };
    NaiveTime::from_hms_opt(hour, minute, 0)
}

/// Try to parse a string as ISO 8601, relative time, or a local clock time.
pub fn parse_flexible_datetime(s: &str) -> Result<DateTime<Utc>, String> {
    // Try ISO 8601 / RFC 3339 first
    if let Ok(dt) = s.parse::<DateTime<Utc>>() {
        return Ok(dt);
    }

    // Try relative time
    if let Some(dt) = parse_relative_time(s) {
        return Ok(dt);
    }

    if let Some(dt) = parse_local_clock_time(s) {
        return Ok(dt);
    }

    Err(format!(
        "invalid time '{}': expected ISO 8601 (e.g. 2024-01-15T10:00:00Z), relative (e.g. 16h ago, 2d ago, now), or local (e.g. today, yesterday, 2024-01-15, 9am, 14:30)",
        s
    ))
}

/// Deserialize a required `DateTime<Utc>` from ISO 8601 or relative time strings.
pub fn deserialize_flexible_datetime<'de, D>(deserializer: D) -> Result<DateTime<Utc>, D::Error>
where
    D: Deserializer<'de>,
{
    let s = String::deserialize(deserializer)?;
    parse_flexible_datetime(&s).map_err(serde::de::Error::custom)
}

/// Deserialize an optional `DateTime<Utc>` from ISO 8601 or relative time strings.
pub fn deserialize_flexible_datetime_option<'de, D>(
    deserializer: D,
) -> Result<Option<DateTime<Utc>>, D::Error>
where
    D: Deserializer<'de>,
{
    let s: Option<String> = Option::deserialize(deserializer)?;
    match s {
        Some(s) if !s.is_empty() => parse_flexible_datetime(&s)
            .map(Some)
            .map_err(serde::de::Error::custom),
        _ => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_iso8601() {
        let dt = parse_flexible_datetime("2024-01-15T10:30:00Z").unwrap();
        assert_eq!(dt.to_rfc3339(), "2024-01-15T10:30:00+00:00");
    }

    #[test]
    fn test_parse_now() {
        let before = Utc::now();
        let dt = parse_flexible_datetime("now").unwrap();
        let after = Utc::now();
        assert!(dt >= before && dt <= after);
    }

    #[test]
    fn test_parse_relative_hours() {
        let before = Utc::now() - Duration::hours(16) - Duration::seconds(1);
        let dt = parse_flexible_datetime("16h ago").unwrap();
        let after = Utc::now() - Duration::hours(16) + Duration::seconds(1);
        assert!(dt >= before && dt <= after);
    }

    #[test]
    fn test_parse_relative_days() {
        let before = Utc::now() - Duration::days(2) - Duration::seconds(1);
        let dt = parse_flexible_datetime("2d ago").unwrap();
        let after = Utc::now() - Duration::days(2) + Duration::seconds(1);
        assert!(dt >= before && dt <= after);
    }

    #[test]
    fn test_parse_relative_minutes() {
        let before = Utc::now() - Duration::minutes(30) - Duration::seconds(1);
        let dt = parse_flexible_datetime("30m ago").unwrap();
        let after = Utc::now() - Duration::minutes(30) + Duration::seconds(1);
        assert!(dt >= before && dt <= after);
    }

    #[test]
    fn test_parse_relative_weeks() {
        let before = Utc::now() - Duration::weeks(1) - Duration::seconds(1);
        let dt = parse_flexible_datetime("1w ago").unwrap();
        let after = Utc::now() - Duration::weeks(1) + Duration::seconds(1);
        assert!(dt >= before && dt <= after);
    }

    #[test]
    fn test_parse_relative_no_ago_suffix() {
        // "16h" without "ago" should also work
        let before = Utc::now() - Duration::hours(16) - Duration::seconds(1);
        let dt = parse_flexible_datetime("16h").unwrap();
        let after = Utc::now() - Duration::hours(16) + Duration::seconds(1);
        assert!(dt >= before && dt <= after);
    }

    fn local_today_at(hour: u32, minute: u32) -> DateTime<Utc> {
        let today = Local::now().date_naive();
        Local
            .from_local_datetime(&today.and_hms_opt(hour, minute, 0).unwrap())
            .earliest()
            .unwrap()
            .with_timezone(&Utc)
    }

    #[test]
    fn local_day_words_mean_local_midnight() {
        assert_eq!(parse_flexible_datetime("today").unwrap(), local_today_at(0, 0));
        assert_eq!(
            parse_flexible_datetime("Yesterday").unwrap(),
            local_today_at(0, 0) - Duration::days(1)
        );
        let expected = Local
            .from_local_datetime(
                &NaiveDate::from_ymd_opt(2026, 12, 20)
                    .unwrap()
                    .and_time(NaiveTime::MIN),
            )
            .earliest()
            .unwrap()
            .with_timezone(&Utc);
        assert_eq!(parse_flexible_datetime("2026-12-20").unwrap(), expected);
    }

    #[test]
    fn iso_time_without_a_zone_means_the_local_clock() {
        let local = |h, m, s| {
            Local
                .from_local_datetime(
                    &NaiveDate::from_ymd_opt(2026, 12, 20)
                        .unwrap()
                        .and_hms_opt(h, m, s)
                        .unwrap(),
                )
                .earliest()
                .unwrap()
                .with_timezone(&Utc)
        };
        assert_eq!(parse_flexible_datetime("2026-12-20T09:30:15").unwrap(), local(9, 30, 15));
        assert_eq!(parse_flexible_datetime("2026-12-20T09:30").unwrap(), local(9, 30, 0));
        assert_eq!(parse_flexible_datetime("2026-12-20 14:05").unwrap(), local(14, 5, 0));
    }

    #[test]
    fn time_of_day_means_today_on_the_local_clock() {
        assert_eq!(parse_flexible_datetime("9am").unwrap(), local_today_at(9, 0));
        assert_eq!(parse_flexible_datetime("9:30pm").unwrap(), local_today_at(21, 30));
        assert_eq!(parse_flexible_datetime("12am").unwrap(), local_today_at(0, 0));
        assert_eq!(parse_flexible_datetime("12pm").unwrap(), local_today_at(12, 0));
        assert_eq!(parse_flexible_datetime("14:05").unwrap(), local_today_at(14, 5));
        assert!(parse_flexible_datetime("13pm").is_err());
        assert!(parse_flexible_datetime("25:00").is_err());
        assert!(parse_flexible_datetime("9").is_err());
    }

    #[test]
    fn test_parse_invalid() {
        assert!(parse_flexible_datetime("banana").is_err());
        assert!(parse_flexible_datetime("").is_err());
    }
}
