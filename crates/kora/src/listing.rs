//! Paging and filtering of "What Kora would have done" (FT-1439): the
//! query `get @kora/would-haves?...` takes, and the cursor of a walk.
//!
//! A walk lists the rows as they stood when its first page was read (`as_of`,
//! the newest time received then), newest first. A row's place in it never
//! changes: rows that arrive later are not in it, and a row that moved to the
//! top since (it started to ask for a person) keeps the place it had, told by
//! its `before_ms`, and `day` still reads the event time it had
//! (`before_at_ms`). `day` and `since` also match a row by when it was last
//! seen, as it is now. So no row is skipped or shown twice because rows arrive
//! or move. Marks are read at each page. Everything a cursor
//! says is read back from the store, so it holds across a restart.

use std::collections::BTreeMap;

use kora_core::hash;

use crate::model::{LAB, Origin, REAL, StoredWouldHave};
use crate::score::{Group, parse_time};
use crate::store::parse_day;
use crate::utc_time;
use crate::views::{MAX_ROWS, WouldHaveQuery};

/// The filters `get @kora/would-haves?...` takes.
pub const FILTERS: [&str; 9] = [
    "playbook", "device", "day", "since", "unscored", "scored", "limit", "cursor", "ns",
];

/// The rows of one MCP page when `limit` is not given.
pub const MCP_PAGE: usize = 50;

/// A row's place in a walk: when it was received, then a hash of its id (a
/// device writes the id, so it is not put in a cursor as it is). Newest first.
pub type Place = (i64, String);

/// Where the next page of a walk goes on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cursor {
    pub lab: bool,
    /// The walk lists the rows as they stood then.
    pub as_of: i64,
    /// The last row shown.
    pub after: Place,
}

impl Cursor {
    pub fn text(&self) -> String {
        let ns = if self.lab { "l" } else { "r" };
        format!("w1.{ns}.{}.{}.{}", self.as_of, self.after.0, self.after.1)
    }

    pub fn parse(s: &str) -> Option<Cursor> {
        let p: Vec<&str> = s.split('.').collect();
        let ["w1", ns @ ("r" | "l"), as_of, at, id] = p.as_slice() else {
            return None;
        };
        if id.len() != 16 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        Some(Cursor {
            lab: *ns == "l",
            as_of: as_of.parse().ok()?,
            after: (at.parse().ok()?, (*id).to_string()),
        })
    }
}

/// The place `grp` has in a walk as of `as_of`, and the time of its event
/// then (what `day` filters on); `None` when it was not stored yet. Kora's
/// copy places the row when there was one by then.
pub fn place(
    grp: &Group<'_>,
    by_id: &std::collections::HashMap<&str, &StoredWouldHave>,
    as_of: i64,
) -> Option<(Place, i64)> {
    grp.ids
        .iter()
        .filter_map(|id| by_id.get(id))
        .filter_map(|w| {
            let (at, event) = if w.received_ms <= as_of {
                (w.received_ms, w.plan.at_ms)
            } else {
                let at = w.before_ms.filter(|b| *b <= as_of)?;
                (at, w.before_at_ms.unwrap_or(w.plan.at_ms))
            };
            let kora = w.origin == Origin::Kora;
            Some((kora, (at, hash::id("", &[&w.plan.id])), event))
        })
        .max_by_key(|(kora, _, _)| *kora)
        .map(|(_, place, event)| (place, event))
}

/// `yes` for a bare flag or `=1`, `no` for `=0`.
fn flag(key: &str, v: &str) -> Result<bool, String> {
    match v {
        "" | "1" => Ok(true),
        "0" => Ok(false),
        _ => Err(format!("{key} is 1 or 0 (or just {key}), not {v:.20}")),
    }
}

/// The home zone's offset from UTC, in seconds, at an instant (unix ms).
pub type Offset<'a> = &'a dyn Fn(i64) -> i32;

/// `+HH:MM` / `-HH:MM` as seconds.
fn zone_of(s: &str) -> Option<i32> {
    let (sign, t) = match s.split_at_checked(1)? {
        ("+", t) => (1, t),
        ("-", t) => (-1, t),
        _ => return None,
    };
    let (h, m) = t.split_once(':')?;
    let two = |x: &str| x.len() == 2 && x.bytes().all(|b| b.is_ascii_digit());
    if !two(h) || !two(m) {
        return None;
    }
    let (h, m): (i32, i32) = (h.parse().ok()?, m.parse().ok()?);
    (h <= 14 && m < 60).then_some(sign * (h * 3600 + m * 60))
}

fn zone_text(secs: i32) -> String {
    let sign = if secs < 0 { '-' } else { '+' };
    let a = secs.unsigned_abs();
    format!("{sign}{:02}:{:02}", a / 3600, a % 3600 / 60)
}

/// The instant a home wall-clock time names (`wall` is that time read as if
/// it were UTC). A time the clocks show twice is the earlier one, and one
/// they skip is read with the later offset: `since` then holds more rows,
/// never fewer.
fn from_home(wall: i64, offset: Offset<'_>) -> i64 {
    const DAY: i64 = 86_400_000;
    let at = |probe: i64| wall.saturating_sub(i64::from(offset(probe)) * 1000);
    let both = [at(wall.saturating_sub(DAY)), at(wall.saturating_add(DAY))];
    both.into_iter()
        .filter(|t| t.saturating_add(i64::from(offset(*t)) * 1000) == wall)
        .min()
        .unwrap_or_else(|| both[0].min(both[1]))
}

/// `since` as unix ms, and how it was read, for the answer.
fn since_of(v: &str, offset: Offset<'_>) -> Option<(i64, String)> {
    let utc = |ms: i64| format!("{} UTC", utc_time(ms));
    if let Ok(ms) = v.parse::<i64>() {
        return Some((ms, format!("received_ms {ms} = {}", utc(ms))));
    }
    let (time, zone) = if let Some(t) = v.strip_suffix('Z') {
        (t, Some(0))
    } else {
        match v
            .len()
            .checked_sub(6)
            .and_then(|i| v.split_at_checked(i))
            .filter(|(_, z)| z.starts_with(['+', '-']))
        {
            Some((t, z)) => (t, Some(zone_of(z)?)),
            None => (v, None),
        }
    };
    if time.ends_with('Z') {
        return None;
    }
    let wall = parse_time(time)?;
    let ms = match zone {
        Some(z) => wall.saturating_sub(i64::from(z) * 1000),
        None => from_home(wall, offset),
    };
    let secs = zone.unwrap_or_else(|| offset(ms));
    let shown = utc_time(ms.saturating_add(i64::from(secs) * 1000));
    let how = if zone.is_some() {
        "the zone given"
    } else {
        "home time"
    };
    Some((
        ms,
        format!("{shown} {} ({how}) = {}", zone_text(secs), utc(ms)),
    ))
}

/// The part of the id after `would-haves?`, as a query, and how its `since`
/// was read; or why not. Unknown devices and playbooks are refused by the
/// caller, which knows them.
pub fn parse(query: &str, offset: Offset<'_>) -> Result<(WouldHaveQuery, Option<String>), String> {
    let mut since_read = None;
    let mut given: BTreeMap<&str, &str> = BTreeMap::new();
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        if !FILTERS.contains(&k) {
            return Err(format!(
                "unknown filter {k:.30}; the filters are {}",
                FILTERS.join(", ")
            ));
        }
        if given.insert(k, v).is_some() {
            return Err(format!("{k} is given twice"));
        }
    }
    let mut q = WouldHaveQuery {
        ns: Some(REAL.to_string()),
        limit: Some(MCP_PAGE),
        ..WouldHaveQuery::default()
    };
    for (k, v) in given {
        match k {
            "ns" => match v {
                "real" | "lab" => q.ns = Some(v.to_string()),
                _ => return Err(format!("ns is real or lab, not {v:.20}")),
            },
            "playbook" => q.playbook = Some(v.to_string()),
            "device" => q.device = Some(v.to_string()),
            "day" => {
                if parse_day(v).is_none() {
                    return Err(format!(
                        "day is YYYY-MM-DD in the home time zone, not {v:.20}"
                    ));
                }
                q.day = Some(v.to_string());
            }
            "since" => {
                let (ms, read) = since_of(v, offset).ok_or_else(|| {
                    format!(
                        "since is the time received or last seen: home time like 2026-12-21T09:30, with Z or +HH:MM for another zone, or a row's received_ms, not {v:.30}"
                    )
                })?;
                q.since_ms = Some(ms);
                since_read = Some(read);
            }
            "unscored" => q.unscored = flag(k, v)?,
            "scored" => q.scored = flag(k, v)?,
            "limit" => {
                q.limit = Some(
                    v.parse::<usize>()
                        .ok()
                        .filter(|n| (1..=MAX_ROWS).contains(n))
                        .ok_or_else(|| format!("limit is 1 to {MAX_ROWS}, not {v:.20}"))?,
                );
            }
            "cursor" => {
                q.cursor = Some(Cursor::parse(v).ok_or_else(|| {
                    "cursor is the next_cursor of the page before, unchanged; leave it out to start again".to_string()
                })?);
            }
            _ => {}
        }
    }
    if q.unscored && q.scored {
        return Err("ask for scored or unscored, not both".into());
    }
    if let Some(c) = &q.cursor
        && c.lab != (q.ns.as_deref() == Some(LAB))
    {
        return Err(format!(
            "this cursor is from ns={}: ask with the same ns",
            if c.lab { LAB } else { REAL }
        ));
    }
    Ok((q, since_read))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utc(_: i64) -> i32 {
        0
    }

    #[test]
    fn a_cursor_reads_back_and_junk_does_not() {
        let c = Cursor {
            lab: true,
            as_of: 20,
            after: (10, "0123456789abcdef".into()),
        };
        assert_eq!(Cursor::parse(&c.text()), Some(c));
        for bad in [
            "",
            "w1",
            "w1.x.1.2.0123456789abcdef",
            "w1.r.a.2.0123456789abcdef",
            "w1.r.1.2.zz",
        ] {
            assert_eq!(Cursor::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_query_names_what_is_wrong() {
        let e = parse("playbok=oom_kill", &utc).unwrap_err();
        assert!(e.contains("unknown filter playbok"), "{e}");
        assert!(FILTERS.iter().all(|f| e.contains(f)), "{e}");
        for (bad, says) in [
            ("ns=live", "real or lab"),
            ("day=today", "YYYY-MM-DD"),
            ("since=yesterday", "received"),
            ("limit=0", "1 to 500"),
            ("unscored=yes", "1 or 0"),
            ("scored&unscored", "not both"),
            ("cursor=nope", "next_cursor"),
            ("device=a&device=b", "twice"),
            ("ns=lab&cursor=w1.r.1.1.0123456789abcdef", "ns=real"),
        ] {
            let e = parse(bad, &utc).unwrap_err();
            assert!(e.contains(says), "{bad}: {e}");
        }
        let (q, _) = parse("since=2026-12-21T09:30&scored=0&unscored", &utc).unwrap();
        assert!(q.unscored && !q.scored && q.since_ms.is_some());
        assert_eq!(q.limit, Some(MCP_PAGE));
    }

    /// New York in 2026: -05:00, then -04:00 from 8 March 07:00 UTC to
    /// 1 November 06:00 UTC.
    fn new_york(ms: i64) -> i32 {
        let t = |s| parse_time(s).unwrap();
        if (t("2026-03-08 07:00")..t("2026-11-01 06:00")).contains(&ms) {
            -4 * 3600
        } else {
            -5 * 3600
        }
    }

    #[test]
    fn since_without_a_zone_is_home_time() {
        let at = |v: &str| {
            let (ms, read) = since_of(v, &new_york).unwrap_or_else(|| panic!("{v}"));
            (utc_time(ms), read)
        };
        for (given, utc) in [
            // around midnight: the home day, not the UTC one
            ("2026-12-20T23:59", "2026-12-21 04:59"),
            ("2026-12-21T00:00", "2026-12-21 05:00"),
            ("2026-07-01 00:00:00", "2026-07-01 04:00"),
            // the day the clocks go forward, both sides of the gap
            ("2026-03-08T00:00", "2026-03-08 05:00"),
            ("2026-03-08T01:59", "2026-03-08 06:59"),
            ("2026-03-08T03:00", "2026-03-08 07:00"),
            // a time they skip holds more rows, never fewer
            ("2026-03-08T02:30", "2026-03-08 06:30"),
            // the day they go back: a time shown twice is the earlier one
            ("2026-11-01T00:00", "2026-11-01 04:00"),
            ("2026-11-01T01:30", "2026-11-01 05:30"),
            ("2026-11-01T02:00", "2026-11-01 07:00"),
            // a zone given is taken as it is
            ("2026-12-21T00:00Z", "2026-12-21 00:00"),
            ("2026-12-21T00:00+05:30", "2026-12-20 18:30"),
            ("2026-12-21T00:00-08:00", "2026-12-21 08:00"),
        ] {
            assert_eq!(at(given).0, utc, "{given}");
        }
        assert_eq!(
            at("2026-12-21T00:00").1,
            "2026-12-21 00:00 -05:00 (home time) = 2026-12-21 05:00 UTC"
        );
        assert_eq!(
            at("2026-12-21T00:00Z").1,
            "2026-12-21 00:00 +00:00 (the zone given) = 2026-12-21 00:00 UTC"
        );
        for bad in [
            "2026-12-21",
            "2026-12-21T09:30ZZ",
            "2026-12-21T09:30+7",
            "2026-12-21T09:30+99:00",
            "2026-12-21T09:30 MST",
        ] {
            assert!(since_of(bad, &new_york).is_none(), "{bad}");
        }
    }
}
