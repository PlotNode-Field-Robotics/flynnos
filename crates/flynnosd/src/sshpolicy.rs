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

/// A parsed address or CIDR block: the address and the prefix length.
fn cidr(s: &str) -> Option<(IpAddr, u8)> {
    let (addr, len) = match s.split_once('/') {
        Some((a, l)) => (a, Some(l.parse::<u8>().ok()?)),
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

/// `*` and `?` glob match, ASCII case-insensitive.
fn glob(pat: &[u8], s: &[u8]) -> bool {
    match pat.split_first() {
        None => s.is_empty(),
        Some((b'*', rest)) => (0..=s.len()).any(|i| glob(rest, &s[i..])),
        Some((b'?', rest)) => !s.is_empty() && glob(rest, &s[1..]),
        Some((c, rest)) => s
            .first()
            .is_some_and(|d| d.eq_ignore_ascii_case(c) && glob(rest, &s[1..])),
    }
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
            .any(|a| glob(a.as_bytes(), pattern.as_bytes())),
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

/// Days since the epoch of an `expiry-time` value (`YYYYMMDD` first; a time
/// part and a `Z` are ignored), or `None` when it is not a date.
pub fn expiry_days(value: &str) -> Option<i64> {
    let v = value.get(..8)?;
    date_days(&format!(
        "{}-{}-{}",
        v.get(..4)?,
        v.get(4..6)?,
        v.get(6..8)?
    ))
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
            "100.64.0.0/10",
            "*.lan.example",
            "box.example",
        ] {
            assert!(valid_allowed_from(ok), "{ok}");
        }
        for bad in [
            "",
            "!192.0.2.0/24",
            "192.0.2.0/33",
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
            "100.64.0.0/10",
            "2001:db8::/32",
            "*.lan.example",
        ]);
        assert!(pattern_within("192.0.2.9", &a));
        assert!(pattern_within("192.0.2.128/25", &a));
        assert!(pattern_within("100.100.5.1", &a));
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
        assert_eq!(date_days("1970-01-01"), Some(0));
        assert_eq!(date_days("2000-03-01"), Some(11_017));
        assert_eq!(expiry_value("2027-01-31").as_deref(), Some("20270131"));
        assert_eq!(expiry_value("2027-02-30"), None);
        assert_eq!(expiry_days("20270131"), date_days("2027-01-31"));
        assert_eq!(expiry_days("202701311200Z"), date_days("2027-01-31"));
        assert_eq!(expiry_days("soon"), None);
    }
}
