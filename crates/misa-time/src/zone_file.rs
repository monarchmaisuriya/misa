//! The zone chrono's Unix `Local` uses, found and kept the way chrono 0.4.44 does
//! it: from `TZ` (a zone file name, `:name`, a path, a rule string, or empty for
//! UTC), else `/etc/localtime`; when that fails, the system zone's name under
//! `/usr/share/zoneinfo`; else UTC. Each thread keeps its own copy and checks
//! `TZ` and the time `/etc/localtime` last changed at most once a second.
//!
//! The zone is read and used with chrono's own code, ported in `local_rules`.

use std::cell::RefCell;
use std::io::Read;
use std::time::SystemTime;

use crate::local_rules::ZoneRules;

const ZONE_INFO_DIRECTORIES: [&str; 4] =
    ["/usr/share/zoneinfo", "/share/zoneinfo", "/etc/zoneinfo", "/usr/share/lib/zoneinfo"];

/// What the zone was read from: the `TZ` value, or the time `/etc/localtime`
/// last changed when `TZ` is unset (now, when that cannot be read).
#[derive(PartialEq)]
enum Source {
    Environment(String),
    LocalTime(SystemTime),
}

impl Source {
    fn new(tz: Option<&str>) -> Source {
        match tz {
            Some(tz) => Source::Environment(tz.to_owned()),
            None => Source::LocalTime(
                std::fs::symlink_metadata("/etc/localtime")
                    .map(|m| m.modified().unwrap_or_else(|_| SystemTime::now()))
                    .unwrap_or_else(|_| SystemTime::now()),
            ),
        }
    }
}

struct Cache {
    zone: ZoneRules,
    source: Source,
    last_checked: SystemTime,
}

impl Cache {
    fn new(tz: Option<&str>, now: SystemTime) -> Cache {
        Cache { last_checked: now, source: Source::new(tz), zone: load(tz) }
    }

    /// Reloads the zone when at least a second has passed since the last check
    /// and `TZ` or `/etc/localtime` changed since then.
    fn refresh(&mut self, tz: Option<&str>, now: SystemTime) {
        if matches!(now.duration_since(self.last_checked), Ok(d) if d.as_secs() < 1) {
            return;
        }
        let source = Source::new(tz);
        if source != self.source {
            self.zone = load(tz);
        }
        self.last_checked = now;
        self.source = source;
    }
}

/// Runs `f` with this thread's copy of the local zone, checked as chrono does.
pub(crate) fn with_local_zone<R>(f: impl FnOnce(&ZoneRules) -> R) -> R {
    thread_local! {
        static CACHE: RefCell<Option<Cache>> = const { RefCell::new(None) };
    }
    CACHE.with(|cache| {
        let tz = std::env::var("TZ").ok();
        let now = SystemTime::now();
        let mut cache = cache.borrow_mut();
        match cache.as_mut() {
            Some(cache) => cache.refresh(tz.as_deref(), now),
            None => *cache = Some(Cache::new(tz.as_deref(), now)),
        }
        f(&cache.as_ref().expect("filled above").zone)
    })
}

fn load(tz: Option<&str>) -> ZoneRules {
    from_setting(tz.unwrap_or("localtime"))
        .or_else(from_system_zone_name)
        .unwrap_or_else(ZoneRules::utc)
}

fn from_setting(tz: &str) -> Option<ZoneRules> {
    if tz.is_empty() {
        return Some(ZoneRules::utc());
    }
    if tz == "localtime" {
        return from_zone_file(&std::fs::read("/etc/localtime").ok()?);
    }
    if let Some(name) = tz.strip_prefix(':') {
        return from_zone_file(&read_all(open_zone_file(name)?)?);
    }
    // A file that opens but does not read or parse is a failure, not a cue to
    // try `tz` as a rule string.
    if let Some(file) = open_zone_file(tz) {
        return from_zone_file(&read_all(file)?);
    }
    ZoneRules::from_rule_string(tz.trim_matches(|c: char| c.is_ascii_whitespace()))
}

/// chrono's fallback: the zone the system names, read from `/usr/share/zoneinfo`.
fn from_system_zone_name() -> Option<ZoneRules> {
    let name = iana_time_zone::get_timezone().ok()?;
    from_zone_file(&std::fs::read(format!("/usr/share/zoneinfo/{name}")).ok()?)
}

fn from_zone_file(bytes: &[u8]) -> Option<ZoneRules> {
    ZoneRules::from_zone_file(bytes)
}

fn open_zone_file(name: &str) -> Option<std::fs::File> {
    let path = std::path::Path::new(name);
    if path.is_absolute() {
        return std::fs::File::open(path).ok();
    }
    ZONE_INFO_DIRECTORIES
        .iter()
        .find_map(|dir| std::fs::File::open(std::path::Path::new(dir).join(path)).ok())
}

fn read_all(mut file: std::fs::File) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_changed_tz_takes_effect_once_a_second_has_passed() {
        use std::time::Duration;
        let start = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let offset = |cache: &Cache| cache.zone.offset_at_utc(1_700_000_000);
        // Rule strings, so no zone file of the same name can be picked instead.
        let mut cache = Cache::new(Some("AAA0"), start);
        assert_eq!(offset(&cache), Some(0));
        cache.refresh(Some("BBB5"), start + Duration::from_millis(999));
        assert_eq!(offset(&cache), Some(0), "not checked again within a second");
        cache.refresh(Some("BBB5"), start + Duration::from_secs(1));
        assert_eq!(offset(&cache), Some(-5 * 3600));
    }

    #[test]
    fn an_unusable_tz_falls_back_to_the_zone_the_system_names() {
        let name = iana_time_zone::get_timezone().expect("the system names a zone");
        let bytes = std::fs::read(format!("/usr/share/zoneinfo/{name}")).expect("zone file");
        let expected = ZoneRules::from_zone_file(&bytes).expect("valid zone file");
        let zone = load(Some("Foo/Bar"));
        for second in (-2_000_000_000i64..4_000_000_000).step_by(3_000_000) {
            assert_eq!(zone.offset_at_utc(second), expected.offset_at_utc(second), "at {second}");
        }
    }
}
