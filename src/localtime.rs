//! The time where the user is.
//!
//! That is the time of this computer, except for servers: many of them run on
//! UTC, wherever they stand.

use jiff::tz::TimeZone;
use jiff::{Timestamp, ZonedDateTime};
use parking_lot::RwLock;

static CHOSEN: RwLock<Option<TimeZone>> = RwLock::new(None);

pub fn zone() -> TimeZone {
    CHOSEN.read().clone().unwrap_or_else(TimeZone::system)
}

pub fn now() -> ZonedDateTime {
    Timestamp::now().to_zoned_datetime(zone())
}

/// A zone by its name, for example `Asia/Shanghai`.
pub fn known(name: &str) -> Option<TimeZone> {
    (name.len() <= 64).then(|| TimeZone::get(name).ok()).flatten()
}

/// Use this zone from now on, or that of the computer if the name is empty.
pub fn choose(name: &str) {
    *CHOSEN.write() = known(name);
}

/// The zone of the computer itself, empty if it has no name.
pub fn system() -> String {
    TimeZone::system().iana_name().unwrap_or_default().to_string()
}

/// Whether nobody has told this computer where it stands.
pub fn is_unset() -> bool {
    let names = ["", "UTC", "Etc/UTC", "Etc/UCT", "Etc/GMT", "GMT", "Etc/Unknown"];
    names.contains(&system().as_str()) && TimeZone::system().to_offset(Timestamp::now()).is_zero()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zones_are_known_by_name() {
        let noon = "2026-12-25T04:00:00Z".parse::<Timestamp>().unwrap();
        let there = noon.to_zoned_datetime(known("Asia/Shanghai").unwrap());
        assert_eq!((there.hour(), there.day()), (12, 25));
        assert!(known("Asia/Nowhere").is_none() && known("").is_none() && known(&"x".repeat(80)).is_none());
    }
}
