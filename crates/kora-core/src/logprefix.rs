//! The envelope a log shipper puts in front of a line: a syslog or journal
//! prefix (`Oct 27 14:32:01 host kernel: `, also with an ISO time stamp), a
//! dmesg time (`[  12.345678] `), a `prog[pid]: ` or a `kernel: `. Nothing
//! else is stripped: an arbitrary `word:` (`error: `, `a=b: `) is the start
//! of an app's own text, which may hold user-chosen words. A playbook `template` is a glob anchored at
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

/// A program name: `kernel`, `Kmsg`, `systemd-journald`.
fn is_name(n: &str) -> bool {
    n.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
        && n.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

/// A tag: `name[pid]:` always; a bare `name:` only when `bare_ok` (after a
/// time stamp and host) or when the name is `kernel` or `kmsg`.
fn is_tag(t: &str, bare_ok: bool) -> bool {
    let Some(body) = t.strip_suffix(':') else {
        return false;
    };
    if let Some(open) = body.find('[') {
        let (name, pid) = body.split_at(open);
        let pid = &pid[1..];
        return is_name(name)
            && pid.strip_suffix(']').is_some_and(|d| {
                !d.is_empty() && d.len() <= 10 && d.bytes().all(|c| c.is_ascii_digit())
            });
    }
    is_name(body)
        && (bare_ok || body.eq_ignore_ascii_case("kernel") || body.eq_ignore_ascii_case("kmsg"))
}

/// A host name: `host01`, `host01.example.invalid`.
fn is_host(t: &str) -> bool {
    !t.is_empty()
        && !t.ends_with(':')
        && t.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

/// `line` without a leading shipper envelope, or `None` when it has none.
pub fn strip(line: &str) -> Option<&str> {
    let start = line.trim_start();
    let mut rest = start;
    // A dmesg time, `[  12.345678] `.
    if let Some(inner) = rest.strip_prefix('[')
        && let Some(end) = inner.find(']')
        && inner[..end].chars().any(|c| c.is_ascii_digit())
        && inner[..end]
            .trim()
            .chars()
            .all(|c| c.is_ascii_digit() || c == '.')
    {
        rest = inner[end + 1..].trim_start();
    }
    if let Some(r) = skip_stamp(rest) {
        // A time stamp is followed by the host and the tag (or just the tag).
        let (t1, r1) = token(r)?;
        rest = if is_tag(t1, true) {
            r1
        } else {
            let (t2, r2) = token(r1)?;
            if is_host(t1) && is_tag(t2, true) {
                r2
            } else {
                return None;
            }
        };
    } else if let Some((t, r)) = token(rest)
        && is_tag(t, false)
    {
        rest = r;
    }
    if rest.len() == start.len() || rest.is_empty() {
        return None;
    }
    Some(rest)
}
