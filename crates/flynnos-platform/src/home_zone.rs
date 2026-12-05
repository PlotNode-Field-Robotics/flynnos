//! The home time zone (decision F-013).
//!
//! Everything a person reads (briefs, logs shown to people, `status`) is shown
//! in one configurable IANA zone. The default for this install is
//! `America/Phoenix` (UTC-7 all year, no daylight saving). Stored instants stay
//! UTC milliseconds; a [`HomeZone`] only turns an instant into text, so
//! changing the setting never rewrites history.
//!
//! A `HomeZone` is a plain value: build one from the config, pass it (or a
//! clone) to whatever needs it. There is no global state. The tz database is
//! bundled into the binary, so no file on the machine is read.

use jiff::{Timestamp, tz::TimeZone};
use std::fmt;

/// The zone used when nothing is configured (this install).
pub const DEFAULT_ZONE: &str = "America/Phoenix";

/// An unknown zone name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ZoneError {
    pub name: String,
}

impl fmt::Display for ZoneError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?} is not an IANA time zone name", self.name)
    }
}

impl std::error::Error for ZoneError {}

/// A validated IANA time zone used to show times to people.
#[derive(Clone, Debug)]
pub struct HomeZone {
    name: String,
    tz: TimeZone,
}

impl PartialEq for HomeZone {
    fn eq(&self, other: &HomeZone) -> bool {
        self.name == other.name
    }
}
impl Eq for HomeZone {}

impl Default for HomeZone {
    fn default() -> HomeZone {
        HomeZone::parse(DEFAULT_ZONE).expect("the bundled tz database has the default zone")
    }
}

impl fmt::Display for HomeZone {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.name)
    }
}

impl HomeZone {
    /// Validate an IANA name such as `America/Phoenix` or `Europe/Berlin`.
    /// `UTC` is accepted. Fixed offsets and abbreviations such as `MST` are not
    /// zone names for this purpose and are refused.
    pub fn parse(name: &str) -> Result<HomeZone, ZoneError> {
        let bad = || ZoneError { name: name.into() };
        if name.is_empty() || name.trim() != name || name.starts_with(['+', '-']) {
            return Err(bad());
        }
        let tz = TimeZone::get(name).map_err(|_| bad())?;
        Ok(HomeZone {
            name: name.into(),
            tz,
        })
    }

    /// The IANA name, as configured.
    pub fn name(&self) -> &str {
        &self.name
    }

    fn instant(ms: i64) -> Timestamp {
        // Clamp to jiff's range so a corrupt value cannot panic a log line.
        Timestamp::from_millisecond(ms).unwrap_or(if ms < 0 {
            Timestamp::MIN
        } else {
            Timestamp::MAX
        })
    }

    /// The UTC offset in seconds in force at the instant `ms` (ms since 1970 UTC).
    pub fn offset_seconds(&self, ms: i64) -> i32 {
        self.tz.to_offset(Self::instant(ms)).seconds()
    }

    /// The offset as `+HH:MM` / `-HH:MM` at the instant `ms`.
    pub fn offset_string(&self, ms: i64) -> String {
        let s = self.offset_seconds(ms);
        let sign = if s < 0 { '-' } else { '+' };
        let a = s.unsigned_abs();
        format!("{sign}{:02}:{:02}", a / 3600, a % 3600 / 60)
    }

    /// The instant as local wall-clock text with its offset:
    /// `2026-07-01T05:00:00.000-07:00`. Sorts and parses as RFC 3339.
    pub fn format(&self, ms: i64) -> String {
        let d = self.tz.to_datetime(Self::instant(ms));
        format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}{}",
            d.year(),
            d.month(),
            d.day(),
            d.hour(),
            d.minute(),
            d.second(),
            ms.rem_euclid(1000),
            self.offset_string(ms)
        )
    }

    /// The local calendar date of the instant: `2026-07-01`.
    pub fn date(&self, ms: i64) -> String {
        let d = self.tz.to_datetime(Self::instant(ms));
        format!("{:04}-{:02}-{:02}", d.year(), d.month(), d.day())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // 2026-01-15T12:00:00Z and 2026-07-15T12:00:00Z.
    const WINTER: i64 = 1_768_478_400_000;
    const SUMMER: i64 = 1_784_116_800_000;

    #[test]
    fn default_is_phoenix() {
        assert_eq!(HomeZone::default().name(), "America/Phoenix");
        assert_eq!(HomeZone::default().to_string(), "America/Phoenix");
    }

    #[test]
    fn phoenix_is_utc_minus_7_in_winter_and_summer() {
        let z = HomeZone::default();
        assert_eq!(z.format(WINTER), "2026-01-15T05:00:00.000-07:00");
        assert_eq!(z.format(SUMMER), "2026-07-15T05:00:00.000-07:00");
        assert_eq!(z.offset_seconds(WINTER), -7 * 3600);
        assert_eq!(z.offset_seconds(SUMMER), -7 * 3600);
        assert_eq!(z.offset_string(SUMMER), "-07:00");
    }

    #[test]
    fn a_zone_with_dst_is_not_hard_coded() {
        let z = HomeZone::parse("America/New_York").unwrap();
        assert_eq!(z.format(WINTER), "2026-01-15T07:00:00.000-05:00");
        assert_eq!(z.format(SUMMER), "2026-07-15T08:00:00.000-04:00");
        let b = HomeZone::parse("Europe/Berlin").unwrap();
        assert_eq!(b.offset_string(WINTER), "+01:00");
        assert_eq!(b.offset_string(SUMMER), "+02:00");
        let k = HomeZone::parse("Asia/Kolkata").unwrap();
        assert_eq!(k.offset_string(WINTER), "+05:30");
    }

    #[test]
    fn date_follows_the_zone() {
        // 2026-07-15T03:00:00Z is still the 14th in Phoenix.
        let ms = SUMMER - 9 * 3_600_000;
        assert_eq!(HomeZone::default().date(ms), "2026-07-14");
        assert_eq!(HomeZone::parse("UTC").unwrap().date(ms), "2026-07-15");
    }

    #[test]
    fn dst_boundary_in_new_york() {
        let z = HomeZone::parse("America/New_York").unwrap();
        // 2026-03-08T06:59:59Z is EST, one second later is EDT.
        let before = 1_772_953_199_000;
        assert_eq!(z.offset_string(before), "-05:00");
        assert_eq!(z.offset_string(before + 1000), "-04:00");
    }

    #[test]
    fn epoch_and_negative_instants() {
        let z = HomeZone::default();
        assert_eq!(z.format(0), "1969-12-31T17:00:00.000-07:00");
        assert_eq!(z.format(-1), "1969-12-31T16:59:59.999-07:00");
    }

    #[test]
    fn bad_names_are_refused() {
        for n in [
            "",
            "Mars/Olympus",
            "phoenix",
            " America/Phoenix",
            "-07:00",
            "+01:00",
        ] {
            assert!(HomeZone::parse(n).is_err(), "{n:?}");
        }
        assert_eq!(
            HomeZone::parse("Mars/Olympus").unwrap_err().to_string(),
            "\"Mars/Olympus\" is not an IANA time zone name"
        );
    }

    #[test]
    fn out_of_range_instants_do_not_panic() {
        let z = HomeZone::default();
        let _ = z.format(i64::MAX);
        let _ = z.format(i64::MIN);
    }
}
