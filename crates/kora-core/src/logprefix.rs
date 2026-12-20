//! The envelope a log shipper puts in front of a line: a syslog or journal
//! prefix (`Oct 27 14:32:01 host kernel: `), an ISO time stamp, a bare
//! `tag[pid]: `, a dmesg time (`[  12.345678] `) or a run of `key=value`
//! fields (`pid=1 comm=x: `). A playbook `template` is a glob anchored at
//! the start of the line, so one prefix in front of the words made every
//! such playbook miss (FT-1218, FT-1191). [`strip`] gives the line without
//! its envelope so the match can try both; it never changes the line itself.
//! Pure `std`, no allocation.

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// The first white-space separated token of `s` and what follows it (with
/// the white space after the token removed). `s` must not start with white
/// space.
fn token(s: &str) -> Option<(&str, &str)> {
    if s.is_empty() {
        return None;
    }
    let end = s.find(char::is_whitespace).unwrap_or(s.len());
    Some((&s[..end], s[end..].trim_start()))
}

fn is_clock(t: &str) -> bool {
    let b = t.as_bytes();
    b.len() >= 8
        && b[0].is_ascii_digit()
        && b[1].is_ascii_digit()
        && b[2] == b':'
        && b[3].is_ascii_digit()
        && b[4].is_ascii_digit()
        && b[5] == b':'
        && b[6].is_ascii_digit()
        && b[7].is_ascii_digit()
}

fn is_iso_date(t: &str) -> bool {
    let b = t.as_bytes();
    b.len() >= 10
        && b[..4].iter().all(u8::is_ascii_digit)
        && b[4] == b'-'
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[7] == b'-'
        && b[8..10].iter().all(u8::is_ascii_digit)
}

/// Skip one time stamp at the start of `s`, if there is one.
fn skip_stamp(s: &str) -> Option<&str> {
    let (t1, r1) = token(s)?;
    if is_iso_date(t1) {
        // `2023-10-27T14:32:01Z host ...` or `2023-10-27 14:32:01 host ...`.
        let mut rest = if t1.len() > 10 {
            if !t1[10..].starts_with(['T', 't']) || !is_clock(&t1[11..]) {
                return None;
            }
            r1
        } else {
            let (t2, r2) = token(r1)?;
            if !is_clock(t2) {
                return None;
            }
            r2
        };
        // A separate zone token: `+0000`, `-07:00`, `UTC`, `Z`.
        if let Some((z, r)) = token(rest) {
            let zone = z == "UTC" || z == "Z" || (z.starts_with(['+', '-']) && z.len() >= 5);
            if zone {
                rest = r;
            }
        }
        return Some(rest);
    }
    if MONTHS.contains(&t1) {
        // `Oct 27 14:32:01 ...` (the day may be padded with a second space).
        let (t2, r2) = token(r1)?;
        if t2.is_empty() || t2.len() > 2 || !t2.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        let (t3, r3) = token(r2)?;
        if !is_clock(t3) {
            return None;
        }
        return Some(r3);
    }
    None
}

/// Is `t` a log tag: `kernel:`, `Kmsg:`, `sshd[1234]:`, `systemd-journald[1]:`?
fn is_tag(t: &str) -> bool {
    let Some(body) = t.strip_suffix(':') else {
        return false;
    };
    body.chars().next().is_some_and(char::is_alphanumeric)
        && body
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | '[' | ']' | '@'))
}

/// Skip a run of `key=value` tokens that ends in `:` or in `]` (`[pid=1 comm=x]`
/// or `pid=1 comm=x uuid=y:`).
fn skip_fields(s: &str) -> Option<&str> {
    let mut rest = s;
    let mut n = 0;
    while let Some((t, r)) = token(rest) {
        let t = if n == 0 {
            t.strip_prefix('[').unwrap_or(t)
        } else {
            t
        };
        let (k, _) = t.split_once('=')?;
        if k.is_empty() || !k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return None;
        }
        n += 1;
        if t.ends_with(':') || t.ends_with("]:") || t.ends_with(']') {
            return Some(r);
        }
        if n > 8 {
            return None;
        }
        rest = r;
    }
    None
}

/// `line` without a leading shipper envelope, or `None` when it has none.
pub fn strip(line: &str) -> Option<&str> {
    let start = line.trim_start();
    let mut rest = start;
    if let Some(r) = skip_fields(rest) {
        return Some(r).filter(|r| !r.is_empty());
    }
    // A dmesg time, `[  12.345678] `.
    if let Some(inner) = rest.strip_prefix('[')
        && let Some(end) = inner.find(']')
        && inner[..end]
            .trim()
            .chars()
            .all(|c| c.is_ascii_digit() || c == '.')
        && inner[..end].chars().any(|c| c.is_ascii_digit())
    {
        rest = inner[end + 1..].trim_start();
    }
    let mut stamped = false;
    if let Some(r) = skip_stamp(rest) {
        rest = r;
        stamped = true;
    }
    // The host (only after a time stamp), then the tag.
    if let Some((t, r)) = token(rest) {
        if is_tag(t) {
            rest = r;
        } else if stamped
            && let Some((t2, r2)) = token(r)
            && is_tag(t2)
        {
            rest = r2;
        }
    }
    if rest.len() == start.len() || rest.is_empty() {
        return None;
    }
    Some(rest)
}
