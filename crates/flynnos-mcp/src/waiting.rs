//! What waits on Flynn: the one answer behind Home, the bell, Now, Work and
//! the brief's `needs_flynn` (FT-2022).
//!
//! An item waits when it is in the tickets' `needs_flynn` lane, or a session
//! released it with a typed wait on him (3A) that the lane does not show.
//! "Not now" (a later `start`) and a parked idea are not waits. A notice he
//! cleared is not one either, until the item changes or gets a comment.

use crate::wait::typed_on_flynn;
use flynnos_items::ids::display;
use flynnos_items::model::{ItemState, View};
use flynnos_items::schema::Schema;
use flynnos_tron::Tron;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// The person whose clears count.
pub const OWNER: &str = "flynn";
const LANE: &str = "needs_flynn";

/// How far he had seen each item when he cleared its notice.
#[derive(Clone, Debug, Default)]
pub struct Marks {
    versions: BTreeMap<u64, u32>,
    comments: BTreeMap<u64, u64>,
}

impl Marks {
    /// Read it BEFORE the store is read: marking holds the marks while it
    /// reads the store, so the other order can lock up.
    pub fn read<S: disc::Store>(tron: &Tron<S>) -> Self
    where
        S::Error: std::fmt::Debug,
    {
        Marks {
            versions: tron.seen(OWNER),
            comments: tron.seen_comments(OWNER),
        }
    }

    /// Did he clear `it` at the version and the comment it is at now?
    pub fn cleared(&self, v: &View, it: &ItemState) -> bool {
        let talk = v
            .comments
            .get(&it.id)
            .and_then(|c| c.last())
            .map_or(0, |c| c.no);
        self.versions.get(&it.id).is_some_and(|m| *m >= it.version)
            && self.comments.get(&it.id).copied().unwrap_or(0) >= talk
    }
}

/// Item numbers, each list in id order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OnFlynn {
    pub waiting: Vec<u64>,
    /// Would wait, but he cleared the notice.
    pub cleared: Vec<u64>,
}

fn in_lane(v: &View, schema: &dyn Schema, it: &ItemState, now: i64) -> bool {
    schema
        .computed(v, it, now)
        .get("lane")
        .and_then(Value::as_str)
        == Some(LANE)
}

pub fn on_flynn(v: &View, schema: &dyn Schema, now: i64, marks: &Marks) -> OnFlynn {
    let mut out = OnFlynn::default();
    for (&id, it) in &v.items {
        if it.voided || it.closed.is_some() {
            continue;
        }
        let waits = in_lane(v, schema, it, now)
            || (typed_on_flynn(v, id) && {
                // the lane's own rules (put off, parked) for a typed wait too
                let mut as_if = it.clone();
                as_if.fields.insert("waiting_on".into(), json!("owner"));
                in_lane(v, schema, &as_if, now)
            });
        if !waits {
            continue;
        }
        if marks.cleared(v, it) {
            out.cleared.push(id);
        } else {
            out.waiting.push(id);
        }
    }
    out
}

/// The schema's brief sections with `needs_flynn` as [`on_flynn`] has it.
pub fn brief_sections(
    v: &View,
    schema: &dyn Schema,
    now: i64,
    limit: usize,
    since: Option<u64>,
    marks: &Marks,
) -> serde_json::Map<String, Value> {
    let mut m = schema.brief(v, now, limit, since);
    let on = on_flynn(v, schema, now, marks);
    let listed = m.get("needs_flynn_total").and_then(Value::as_u64);
    // nothing cleared and nothing added: the plugin's own section stands
    if on.cleared.is_empty() && listed == Some(on.waiting.len() as u64) {
        return m;
    }
    let all = schema.brief(v, now, usize::MAX, None);
    let theirs: BTreeMap<&str, &Value> = all
        .get("needs_flynn")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|r| Some((r["id"].as_str()?, r)))
        .collect();
    let rows: Vec<Value> = on
        .waiting
        .iter()
        .take(limit)
        .filter_map(|id| {
            let named = display(*id);
            if let Some(r) = theirs.get(named.as_str()) {
                return Some((*r).clone());
            }
            let it = v.items.get(id)?;
            let title = it.fields.get("subject").cloned();
            Some(json!({"id": named, "kind": it.kind, "title": title}))
        })
        .collect();
    m.insert("needs_flynn_total".into(), json!(on.waiting.len()));
    m.insert("needs_flynn".into(), Value::Array(rows));
    m
}
