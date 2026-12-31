//! What a session's work covers (ledger build). The minimal form: the
//! session's own live claims. Lane 2A completes it with the order's ticket,
//! its parents, linked items and the items read; until then `work`, `ticket`
//! and `role` are `None`, so nothing treats a session as bound to an order.

use crate::core::first_unseen;
use flynnos_items::model::View;
use flynnos_sextant::{Session, Shown};
use serde_json::json;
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

pub fn scope_of(v: &View, now: i64, s: &Session, _shown: &BTreeMap<u64, Shown>) -> Scope {
    let items = v
        .claims
        .values()
        .filter(|c| c.live(now) && c.holder.agent == s.agent && c.holder.session == s.id)
        .flat_map(|c| c.items.keys().copied())
        .collect();
    Scope {
        items,
        ..Scope::default()
    }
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
/// path or `dir/**` (everything under `dir`).
pub fn paths_overlap(a: &[String], b: &[String]) -> Vec<(String, String)> {
    let covers = |p: &str, q: &str| {
        p == q
            || p.strip_suffix("**")
                .is_some_and(|dir| dir.ends_with('/') && q.starts_with(dir))
    };
    a.iter()
        .flat_map(|x| b.iter().map(move |y| (x, y)))
        .filter(|(x, y)| covers(x, y) || covers(y, x))
        .map(|(x, y)| (x.clone(), y.clone()))
        .collect()
}
