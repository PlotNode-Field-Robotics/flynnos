//! What a session's work covers (ledger build, lane 2A). A session bound to
//! a work order covers the order's ticket, that ticket's parents and directly
//! linked items, what the session holds and what it has read, plus the files
//! and devices the order names. A session with no order covers only what it
//! holds.

use crate::core::first_unseen;
use flynnos_items::ids::make_id;
use flynnos_items::model::{ItemState, View, id_of_ref};
use flynnos_sextant::{Session, Shown};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scope {
    pub work: Option<u64>,
    pub ticket: Option<u64>,
    pub role: Option<String>,
    pub items: BTreeSet<u64>,
    pub paths: Vec<String>,
    pub devices: Vec<String>,
}

pub fn scope_of(v: &View, now: i64, s: &Session, shown: &BTreeMap<u64, Shown>) -> Scope {
    let mut items: BTreeSet<u64> = v
        .claims
        .values()
        .filter(|c| c.live(now) && c.holder.agent == s.agent && c.holder.session == s.id)
        .flat_map(|c| c.items.keys().copied())
        .collect();
    let Some((work, order)) = s.work.and_then(|n| Some((n, order_of(v, n)?))) else {
        return Scope {
            items,
            ..Scope::default()
        };
    };
    let text = |k: &str| {
        order
            .fields
            .get(k)
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    let list = |k: &str| -> Vec<String> {
        order
            .fields
            .get(k)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|x| x.as_str().map(str::to_owned))
            .collect()
    };
    let ticket = text("item")
        .and_then(|r| ticket_id(&r))
        .filter(|&id| there(v, id));
    if let Some(t) = ticket {
        items.insert(t);
        // the chain of parents; `insert` also ends a loop
        let mut seen = BTreeSet::from([t]);
        let mut at = v.items.get(&t).and_then(|it| it.parent);
        while let Some(p) = at.filter(|&p| there(v, p) && seen.insert(p)) {
            items.insert(p);
            at = v.items.get(&p).and_then(|it| it.parent);
        }
        let out = v.links_out(t).into_iter().filter_map(|l| id_of_ref(&l.to));
        let back = v
            .backlinks(t)
            .into_iter()
            .filter_map(|l| id_of_ref(&l.from));
        items.extend(out.chain(back).filter(|&id| there(v, id)));
    }
    items.extend(shown.keys().copied().filter(|&id| there(v, id)));
    Scope {
        work: Some(work),
        ticket,
        role: text("role"),
        items,
        paths: list("paths"),
        devices: list("devices"),
    }
}

/// Work order `CP-<n>`, when it is a handoff that still stands. A checkpoint
/// shares the numbers and is not one.
fn order_of(v: &View, n: u64) -> Option<&ItemState> {
    v.items
        .get(&make_id("CP", n)?)
        .filter(|it| it.kind == "handoff" && !it.voided)
}

/// The id a work order's `item` field (`FT-<n>`) names.
fn ticket_id(r: &str) -> Option<u64> {
    make_id("FT", r.strip_prefix("FT-")?.parse().ok()?)
}

fn there(v: &View, id: u64) -> bool {
    v.items.get(&id).is_some_and(|it| !it.voided)
}

impl Scope {
    pub fn holds(&self, id: u64) -> bool {
        self.items.contains(&id)
    }

    /// 16 hex digits that change when anything the scope covers changes.
    pub fn hash(&self) -> String {
        let text = json!([
            self.work,
            self.ticket,
            self.role,
            self.items,
            self.paths,
            self.devices
        ])
        .to_string();
        disc_sha256::sha256(text.as_bytes())[..8]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    /// History entries and comments on the scope's items, from the first seq
    /// after marker `since`, written by a session other than `sid`. `None`:
    /// no marker yet, nothing to measure.
    pub fn changes_by_others(&self, v: &View, sid: &str, since: Option<u64>) -> u64 {
        let Some(m) = since else {
            return 0;
        };
        let lo = first_unseen(m);
        let new = |seq: u64, by: &str| seq >= lo && by != sid;
        let n: usize = self
            .items
            .iter()
            .map(|id| {
                let hist = v.items.get(id).map_or(0, |it| {
                    it.history
                        .iter()
                        .filter(|h| new(h.seq, &h.meta.session))
                        .count()
                });
                let notes = v.comments.get(id).map_or(0, |l| {
                    l.iter().filter(|n| new(n.seq, &n.meta.session)).count()
                });
                hist + notes
            })
            .sum();
        n as u64
    }
}

/// The pairs of `a` and `b` that name a common file. An entry is an exact
/// path or `dir/**` (everything under `dir`). `./` and doubled slashes make no
/// difference; the pairs are given as they were written.
pub fn paths_overlap(a: &[String], b: &[String]) -> Vec<(String, String)> {
    a.iter()
        .flat_map(|x| b.iter().map(move |y| (x, y)))
        .filter(|(x, y)| {
            let (x, y) = (Entry::of(x), Entry::of(y));
            x.covers(&y) || y.covers(&x)
        })
        .map(|(x, y)| (x.clone(), y.clone()))
        .collect()
}

/// One entry of a path list, cut into its names.
struct Entry<'a> {
    names: Vec<&'a str>,
    /// `dir/**`: everything under, not one file.
    under: bool,
}

impl<'a> Entry<'a> {
    fn of(p: &'a str) -> Entry<'a> {
        let dir = p.strip_suffix("/**");
        Entry {
            names: dir
                .unwrap_or(p)
                .split('/')
                .filter(|n| !n.is_empty() && *n != ".")
                .collect(),
            under: dir.is_some(),
        }
    }

    /// Does `self` take in all that `other` names?
    fn covers(&self, other: &Entry<'_>) -> bool {
        if self.under {
            other.names.starts_with(&self.names)
                && (other.under || other.names.len() > self.names.len())
        } else {
            !other.under && other.names == self.names
        }
    }
}
