//! Epoch seconds to the ISO 8601 text Home Assistant's `timestamp` device
//! class wants (always UTC, `+00:00`). No time zone database: HA shows the
//! value in the viewer's own zone.

/// `1700000000` becomes `2023-11-14T22:13:20+00:00`.
pub fn iso_utc(epoch_s: i64) -> String {
    let days = epoch_s.div_euclid(86_400);
    let secs = epoch_s.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}+00:00",
        secs / 3600,
        secs % 3600 / 60,
        secs % 60
    )
}

/// Days since 1970-01-01 as a plain date: `19_782` becomes `2024-02-29`.
/// (HA's `date` device class.)
pub fn iso_date(days: i64) -> String {
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Days since 1970-01-01 to (year, month, day), proleptic Gregorian
/// (Howard Hinnant's `civil_from_days`).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_instants() {
        assert_eq!(iso_utc(0), "1970-01-01T00:00:00+00:00");
        assert_eq!(iso_utc(1_700_000_000), "2023-11-14T22:13:20+00:00");
        // a leap day, and the day after it
        assert_eq!(iso_utc(1_709_164_800), "2024-02-29T00:00:00+00:00");
        assert_eq!(iso_utc(1_709_251_199), "2024-02-29T23:59:59+00:00");
        assert_eq!(iso_utc(1_709_251_200), "2024-03-01T00:00:00+00:00");
        // before the epoch
        assert_eq!(iso_utc(-1), "1969-12-31T23:59:59+00:00");
    }

    #[test]
    fn plain_dates() {
        assert_eq!(iso_date(0), "1970-01-01");
        assert_eq!(iso_date(19_782), "2024-02-29");
        assert_eq!(iso_date(19_783), "2024-03-01");
        assert_eq!(iso_date(-1), "1969-12-31");
    }
}
