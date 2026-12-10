//! Where an SSH key may be used from, and until when (FT-191).
//!
//! `[ssh] allowed_from` lists the networks every FlynnOS-managed
//! `authorized_keys` line may be pinned to with `from=`; `[sextant.ssh_expires]`
//! gives a worker key an end date that sshd itself enforces through the
//! `expiry-time` option (sshd(8), AUTHORIZED_KEYS FILE FORMAT: `from` takes a
//! pattern-list of addresses, CIDR blocks and host names; `expiry-time` takes
//! a YYYYMMDD date or a YYYYMMDDHHMM[SS] time, local unless suffixed Z).
//!
//! Pure `std`; nothing here reads a file or the clock. The honest limit is
//! hygiene and attribution: a stolen key stops working off the home
//! networks, but whoever has root on the box can still edit `authorized_keys`.

use std::net::IpAddr;

/// The longest list entry read.
const MAX_PATTERN: usize = 64;

/// A parsed address or CIDR block: the address and the prefix length. The
/// mask is ASCII digits only (`"+24"` and the like are refused).
fn cidr(s: &str) -> Option<(IpAddr, u8)> {
    let (addr, len) = match s.split_once('/') {
        Some((a, l)) => {
            if l.is_empty() || l.len() > 3 || !l.bytes().all(|c| c.is_ascii_digit()) {
                return None;
            }
            (a, Some(l.parse::<u8>().ok()?))
        }
        None => (s, None),
    };
    let ip: IpAddr = addr.parse().ok()?;
    let max = if ip.is_ipv4() { 32 } else { 128 };
    let len = len.unwrap_or(max);
    (len <= max).then_some((ip, len))
}

fn bits(ip: IpAddr) -> u128 {
    match ip {
        IpAddr::V4(a) => u128::from(u32::from(a)),
        IpAddr::V6(a) => u128::from(a),
    }
}

/// Whether the block `outer` holds all of `inner` (same family only).
fn holds(outer: (IpAddr, u8), inner: (IpAddr, u8)) -> bool {
    if outer.0.is_ipv4() != inner.0.is_ipv4() || inner.1 < outer.1 {
        return false;
    }
    let width: u32 = if outer.0.is_ipv4() { 32 } else { 128 };
    let shift = width - u32::from(outer.1);
    if shift >= 128 {
        return true;
    }
    (bits(outer.0) >> shift) == (bits(inner.0) >> shift)
}

/// Whether every host name the pattern `from` can match is also matched by
/// the pattern `allowed`. The characters of `from` are tokens: a literal is
/// matched by the same literal (any case), `?` or `*` in `allowed`; a `?` in
/// `from` only by `?` or `*`; a `*` in `from` only by `*`. Iterative
/// two-pointer match with one backtrack point: O(n*m) in the lengths of the
/// two patterns at worst, never exponential.
fn pattern_contains(allowed: &[u8], from: &[u8]) -> bool {
    let (mut p, mut t) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while t < from.len() {
        let ok = match allowed.get(p) {
            Some(b'*') => {
                star = Some((p, t));
                p += 1;
                continue;
            }
            Some(b'?') => from[t] != b'*',
            Some(c) => !matches!(from[t], b'*' | b'?') && c.eq_ignore_ascii_case(&from[t]),
            None => false,
        };
        if ok {
            p += 1;
            t += 1;
        } else if let Some((sp, st)) = star {
            p = sp + 1;
            t = st + 1;
            star = Some((sp, st + 1));
        } else {
            return false;
        }
    }
    allowed[p..].iter().all(|c| *c == b'*')
}

/// A valid `allowed_from` entry: an address, a CIDR block, or a host-name
/// pattern (letters, digits, `.-_` and the `*` `?` wildcards). No `!`: a
/// negation belongs in a `from=` list, not in the limit.
pub fn valid_allowed_from(s: &str) -> bool {
    if s.is_empty() || s.len() > MAX_PATTERN {
        return false;
    }
    if s.contains('/') || s.contains(':') || s.chars().all(|c| c.is_ascii_digit() || c == '.') {
        return cidr(s).is_some();
    }
    s.chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '*' | '?'))
}

/// The positive patterns of one `from=` value (`!`-negations only narrow).
pub fn from_patterns(value: &str) -> Vec<&str> {
    value
        .split(',')
        .map(str::trim)
        .filter(|p| !p.is_empty() && !p.starts_with('!'))
        .collect()
}

/// Whether everything one `from=` pattern admits is inside the allowed list.
/// An address or block must sit inside an allowed block; a host-name pattern
/// must match an allowed host-name pattern.
pub fn pattern_within(pattern: &str, allowed: &[String]) -> bool {
    match cidr(pattern) {
        Some(p) => allowed.iter().filter_map(|a| cidr(a)).any(|a| holds(a, p)),
        None => allowed
            .iter()
            .filter(|a| cidr(a).is_none())
            .any(|a| pattern_contains(a.as_bytes(), pattern.as_bytes())),
    }
}

/// A calendar date `YYYY-MM-DD` as (year, month, day), checked.
pub fn parse_date(s: &str) -> Option<(i64, u32, u32)> {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let n = |r: std::ops::Range<usize>| -> Option<u32> {
        let t = s.get(r)?;
        if t.bytes().all(|c| c.is_ascii_digit()) {
            t.parse().ok()
        } else {
            None
        }
    };
    let (y, m, d) = (i64::from(n(0..4)?), n(5..7)?, n(8..10)?);
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let dim = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    (y >= 2000 && (1..=dim).contains(&d)).then_some((y, m, d))
}

/// Days since 1970-01-01 of a civil date (proleptic Gregorian).
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = i64::from((m + 9) % 12);
    let doy = (153 * mp + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The `expiry-time` value for a `YYYY-MM-DD` date: `YYYYMMDD`. sshd stops
/// accepting the key at the start of that day (system time zone).
pub fn expiry_value(date: &str) -> Option<String> {
    parse_date(date).map(|_| date.replace('-', ""))
}

/// An sshd `expiry-time` read strictly: `YYYYMMDD`, `YYYYMMDDHHMM` or
/// `YYYYMMDDHHMMSS`, each with an optional trailing `Z` or `UTC`, in any case
/// (UTC; otherwise the system time zone), as sshd's `parse_absolute_time`
/// (misc.c) matches the suffix with `strcasecmp`. Returns the time padded to 14 digits and whether it is
/// UTC. Anything else (signs, spaces, other lengths, impossible dates or
/// times) is `None`.
pub fn parse_expiry(v: &str) -> Option<(String, bool)> {
    let (digits, utc) = if let Some(d) = v.strip_suffix(['Z', 'z']) {
        (d, true)
    } else if v.len() > 3
        && v.is_char_boundary(v.len() - 3)
        && v[v.len() - 3..].eq_ignore_ascii_case("UTC")
    {
        (&v[..v.len() - 3], true)
    } else {
        (v, false)
    };
    if !matches!(digits.len(), 8 | 12 | 14) || !digits.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    parse_date(&format!(
        "{}-{}-{}",
        &digits[..4],
        &digits[4..6],
        &digits[6..8]
    ))?;
    let part = |r: std::ops::Range<usize>| digits.get(r).map_or(Some(0), |t| t.parse::<u32>().ok());
    if part(8..10)? > 23 || part(10..12)? > 59 || part(12..14)? > 59 {
        return None;
    }
    Some((format!("{digits:0<14}"), utc))
}

/// Days since the epoch of the date part of a 14-digit time.
pub fn norm_days(t: &str) -> Option<i64> {
    date_days(&format!(
        "{}-{}-{}",
        t.get(..4)?,
        t.get(4..6)?,
        t.get(6..8)?
    ))
}

/// A Unix time as a 14-digit `YYYYMMDDHHMMSS` (UTC).
pub fn stamp_of_unix(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // civil_from_days (Howard Hinnant)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}{m:02}{d:02}{:02}{:02}{:02}",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// Days since the epoch for a `YYYY-MM-DD` date.
pub fn date_days(date: &str) -> Option<i64> {
    parse_date(date).map(|(y, m, d)| days_from_civil(y, m, d))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn l(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn entries_are_checked() {
        for ok in [
            "192.0.2.0/24",
            "198.51.100.7",
            "2001:db8::/32",
            "203.0.113.0/24",
            "*.lan.example",
            "box.example",
        ] {
            assert!(valid_allowed_from(ok), "{ok}");
        }
        for bad in [
            "",
            "!192.0.2.0/24",
            "192.0.2.0/33",
            "192.0.2.0/+24",
            "192.0.2.0/",
            "192.0.2.0/ 24",
            "2001:db8::/129",
            "300.1.1.1",
            "a b",
            "a,b",
            "x/24",
            "\"x\"",
        ] {
            assert!(!valid_allowed_from(bad), "{bad}");
        }
    }

    #[test]
    fn containment() {
        let a = l(&[
            "192.0.2.0/24",
            "203.0.113.0/24",
            "2001:db8::/32",
            "*.lan.example",
        ]);
        assert!(pattern_within("192.0.2.9", &a));
        assert!(pattern_within("192.0.2.128/25", &a));
        assert!(pattern_within("203.0.113.5", &a));
        assert!(pattern_within("2001:db8:1::5", &a));
        assert!(pattern_within("desk.lan.example", &a));
        assert!(!pattern_within("192.0.3.1", &a));
        assert!(!pattern_within("192.0.0.0/16", &a));
        assert!(!pattern_within("198.51.100.1", &a));
        assert!(!pattern_within("*", &a));
        assert!(!pattern_within("desk.other.example", &a));
        // a block never matches a host-name entry and the other way round
        assert!(!pattern_within("192.0.2.1", &l(&["*.lan.example"])));
        assert!(!pattern_within("box.example", &l(&["192.0.2.0/24"])));
        assert!(!pattern_within("192.0.2.1", &[]));
        // wildcards: `*` only by `*`, `?` only by `?` or `*`
        assert!(pattern_within("desk?.x", &l(&["desk*.x"])));
        assert!(!pattern_within("desk*.x", &l(&["desk?.x"])));
        assert!(pattern_within("desk?.x", &l(&["desk?.x"])));
        assert!(!pattern_within("desk*.x", &l(&["desk??.x"])));
        assert!(pattern_within("desk*.x", &l(&["desk*.x"])));
        assert!(pattern_within("a*b.x", &l(&["*.x"])));
        assert!(!pattern_within("*.x", &l(&["a*.x"])));
        assert!(!pattern_within("*.x", &l(&["?.x"])));
        assert!(pattern_within("*.x", &l(&["*"])));
        // no blow-up on adversarial input
        let evil = "a*".repeat(200) + "b";
        let allowed = l(&[&("*a".repeat(200) + "c")]);
        assert!(!pattern_within(&evil, &allowed));
        assert_eq!(
            from_patterns("192.0.2.0/24,!192.0.2.9, 198.51.100.1"),
            ["192.0.2.0/24", "198.51.100.1"]
        );
    }

    #[test]
    fn dates() {
        assert_eq!(parse_date("2027-02-29"), None);
        assert_eq!(parse_date("2028-02-29"), Some((2028, 2, 29)));
        assert_eq!(parse_date("2027-13-01"), None);
        assert_eq!(parse_date("27-01-01"), None);
        assert_eq!(parse_date("2027-1-01x"), None);
        // expiry dates before 2000 are refused on purpose
        assert_eq!(date_days("1970-01-01"), None);
        assert_eq!(date_days("2000-01-01"), Some(10_957));
        assert_eq!(date_days("2000-03-01"), Some(11_017));
        assert_eq!(expiry_value("2027-01-31").as_deref(), Some("20270131"));
        assert_eq!(expiry_value("2027-02-30"), None);
        assert_eq!(
            parse_expiry("20270131"),
            Some(("20270131000000".into(), false))
        );
        assert_eq!(
            parse_expiry("202701311230Z"),
            Some(("20270131123000".into(), true))
        );
        // sshd matches the suffix without regard to case: `z`, `utc`
        assert_eq!(
            parse_expiry("202701311230z"),
            Some(("20270131123000".into(), true))
        );
        assert_eq!(
            parse_expiry("20270131utc"),
            Some(("20270131000000".into(), true))
        );
        assert_eq!(
            parse_expiry("20270131235959"),
            Some(("20270131235959".into(), false))
        );
        for bad in [
            "soon",
            "",
            "2027013",
            "202701311",
            "+2027013",
            "20270131 ",
            "2027-01-31",
            "20270230",
            "202701312460",
            "202701311260",
            "20270131235960",
            "20270131ZZ",
            "20270131zz",
            "20270131 UTC",
            "UTC",
            "\u{0661}\u{0662}\u{0662}\u{0667}0131",
        ] {
            assert_eq!(parse_expiry(bad), None, "{bad:?}");
        }
        assert_eq!(norm_days("20270131000000"), date_days("2027-01-31"));
        assert_eq!(stamp_of_unix(0), "19700101000000");
        assert_eq!(stamp_of_unix(1_800_000_000), "20270115080000");
    }
}
