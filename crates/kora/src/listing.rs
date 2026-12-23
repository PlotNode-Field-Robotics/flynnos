//! Paging and filtering of "What Kora would have done" (FT-1439): the
//! query `get @kora/would-haves?...` takes, and the cursor of a walk.
//!
//! A walk lists the rows as they stood when its first page was read (`as_of`,
//! the newest time received then), newest first. A row's place in it never
//! changes: rows that arrive later are not in it, and a row that moved to the
//! top since (it started to ask for a person) keeps the place it had, told by
//! its `before_ms`. So no row is skipped or shown twice. Everything a cursor
//! says is read back from the store, so it holds across a restart.

use std::collections::BTreeMap;

use kora_core::hash;

use crate::model::{LAB, Origin, REAL, StoredWouldHave};
use crate::score::{Group, parse_time};
use crate::store::parse_day;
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

/// The place `grp` has in a walk as of `as_of`; `None` when it was not stored
/// yet. Kora's copy places the row when there was one by then.
pub fn place(
    grp: &Group<'_>,
    by_id: &std::collections::HashMap<&str, &StoredWouldHave>,
    as_of: i64,
) -> Option<Place> {
    grp.ids
        .iter()
        .filter_map(|id| by_id.get(id))
        .filter_map(|w| {
            let at = if w.received_ms <= as_of {
                Some(w.received_ms)
            } else {
                w.before_ms.filter(|b| *b <= as_of)
            }?;
            Some((w.origin == Origin::Kora, at, hash::id("", &[&w.plan.id])))
        })
        .max_by_key(|(kora, _, _)| *kora)
        .map(|(_, at, id)| (at, id))
}

/// `yes` for a bare flag or `=1`, `no` for `=0`.
fn flag(key: &str, v: &str) -> Result<bool, String> {
    match v {
        "" | "1" => Ok(true),
        "0" => Ok(false),
        _ => Err(format!("{key} is 1 or 0 (or just {key}), not {v:.20}")),
    }
}

/// The part of the id after `would-haves?`, as a query, or why not. Unknown
/// devices and playbooks are refused by the caller, which knows them.
pub fn parse(query: &str) -> Result<WouldHaveQuery, String> {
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
                let ms = v.parse::<i64>().ok().or_else(|| parse_time(v));
                q.since_ms = Some(ms.ok_or_else(|| {
                    format!(
                        "since is the time received: UTC like 2026-12-21T09:30, or a row's received_ms, not {v:.30}"
                    )
                })?);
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
    Ok(q)
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let e = parse("playbok=oom_kill").unwrap_err();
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
            let e = parse(bad).unwrap_err();
            assert!(e.contains(says), "{bad}: {e}");
        }
        let q = parse("since=2026-12-21T09:30&scored=0&unscored").unwrap();
        assert!(q.unscored && !q.scored && q.since_ms.is_some());
        assert_eq!(q.limit, Some(MCP_PAGE));
    }
}
