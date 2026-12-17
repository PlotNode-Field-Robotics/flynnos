//! The work picture, as the ledger's own definitions give it: who holds what,
//! what is blocked and by what, what is ready next, what waits on the owner,
//! what is due, and which project an item belongs to.
//!
//! One definition, two readers. The MCP `brief` renders these rows as JSON
//! for an agent; the Portal's work overview renders the same rows for a
//! person. Neither re-derives "open", "ready", "blocked" or "urgency": a
//! change here moves both. The functions are pure over a read-model [`View`]
//! and return item numbers, not titles, so each caller decides how a title is
//! shown (the Portal drops sensitive fields; the brief keeps its own rule).
//! `needs`, `overdue` and `due_soon` come from the schema's own `brief`
//! sections (the tickets plugin), parsed back to item numbers.

use flynnos_items::model::{ClaimRec, ItemState, View};
use flynnos_items::plan::parse_id;
use flynnos_items::schema::Schema;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// Is this item shown in lists at all (not voided, a listed kind, not hidden)?
pub fn listed(schema: &dyn Schema, it: &ItemState) -> bool {
    !it.voided && schema.listed(&it.kind) && schema.hidden_unless(it).is_none()
}

/// Open and listed.
pub fn is_open_listed(schema: &dyn Schema, it: &ItemState) -> bool {
    it.closed.is_none() && listed(schema, it)
}

/// The items of `c` that `c` still holds right now, by item number.
pub fn claim_items(v: &View, c: &ClaimRec, now: i64) -> Vec<u64> {
    c.items
        .keys()
        .filter(|i| v.live_claim(**i, now).is_some_and(|x| x.no == c.no))
        .filter_map(|i| v.items.get(i))
        .map(|it| it.id)
        .collect()
}

/// The live claims that still hold at least one item, with those items.
pub fn live_claims(v: &View, now: i64) -> Vec<(&ClaimRec, Vec<u64>)> {
    v.claims
        .values()
        .filter(|c| c.live(now))
        .map(|c| (c, claim_items(v, c, now)))
        .filter(|(_, items)| !items.is_empty())
        .collect()
}

/// Open listed items that an open item still blocks on, with the blockers.
pub fn blocked(schema: &dyn Schema, v: &View) -> Vec<(u64, Vec<u64>)> {
    v.items
        .values()
        .filter(|it| is_open_listed(schema, it))
        .filter_map(|it| {
            let b = v.open_blockers(it.id);
            (!b.is_empty()).then_some((it.id, b))
        })
        .collect()
}

/// Lanes of work someone could not just start (FT-981): it is under way
/// (`in_progress`), waits on something (`blocked_waiting`) or on Flynn
/// (`needs_flynn`, listed on its own).
const NOT_NEXT_LANES: &[&str] = &["in_progress", "blocked_waiting", "needs_flynn"];

/// The suggested next work: open, unblocked, unclaimed, with no open
/// children, not already under way or waiting (FT-981). Ready items (the
/// computed `ready`, the same rule as `find ready:true`) come first, then
/// the rest (FT-1049); within each, most urgent first when the schema ranks
/// by urgency (then the urgency is `Some`), else in id order with `None`.
/// The third value is that `ready` (true when the schema has no `ready`).
pub fn next_ready(schema: &dyn Schema, v: &View, now: i64) -> Vec<(u64, Option<f64>, bool)> {
    let by_urgency = schema.computed_fields().iter().any(|f| f == "urgency");
    let has_ready = schema.computed_fields().iter().any(|f| f == "ready");
    let mut cands: Vec<(bool, f64, &ItemState)> = v
        .items
        .values()
        .filter(|it| is_open_listed(schema, it))
        .filter(|it| v.open_blockers(it.id).is_empty() && v.live_claim(it.id, now).is_none())
        .filter(|it| {
            !v.children
                .get(&it.id)
                .is_some_and(|c| c.iter().any(|k| v.is_open(*k)))
        })
        .filter_map(|it| {
            let c = schema.computed(v, it, now);
            if c.get("lane")
                .and_then(Value::as_str)
                .is_some_and(|l| NOT_NEXT_LANES.contains(&l))
            {
                return None;
            }
            let ready = !has_ready
                || !schema.computes(&it.kind, "ready")
                || c.get("ready").and_then(Value::as_bool) == Some(true);
            if !by_urgency {
                Some((ready, 0.0, it))
            } else if schema.computes(&it.kind, "urgency") {
                c.get("urgency")
                    .and_then(Value::as_f64)
                    .map(|u| (ready, u, it))
            } else {
                None
            }
        })
        .collect();
    cands.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then(if by_urgency {
                b.1.total_cmp(&a.1)
            } else {
                std::cmp::Ordering::Equal
            })
            .then(a.2.id.cmp(&b.2.id))
    });
    cands
        .into_iter()
        .map(|(r, u, it)| (it.id, by_urgency.then_some(u), r))
        .collect()
}

/// Open projects, in id order. Read from the roadmap, not through `listed`:
/// the roadmap kinds are deliberately unlisted (they stay out of the ticket
/// lists), so the brief's own `projects` rows, which filter on `listed`, are
/// empty today; the overview must not inherit that.
pub fn open_projects(v: &View) -> impl Iterator<Item = &ItemState> {
    flynnos_projects::computed::projects(v).filter(|p| p.closed.is_none())
}

/// Which project each item belongs to: an item a step of the project's
/// stages tracks, and everything under such an item (children, deeper).
/// An item in two projects keeps the first (lowest project id).
pub fn project_of(v: &View) -> BTreeMap<u64, u64> {
    let mut out = BTreeMap::new();
    for p in flynnos_projects::computed::projects(v) {
        for stage in flynnos_projects::computed::stages_of(v, p.id) {
            for step in flynnos_projects::computed::steps_of(v, stage.id) {
                for t in flynnos_projects::computed::tracked(v, step.id) {
                    let mut stack = vec![t.id];
                    let mut seen = BTreeSet::new();
                    while let Some(n) = stack.pop() {
                        if !seen.insert(n) {
                            continue;
                        }
                        out.entry(n).or_insert(p.id);
                        if let Some(kids) = v.children.get(&n) {
                            stack.extend(kids.iter().copied());
                        }
                    }
                }
            }
        }
    }
    out
}

/// A row of a plugin brief section, parsed back to its item number and its
/// `due` date when it has one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SectionRow {
    pub id: u64,
    pub due: Option<String>,
}

/// One of the schema's own brief sections: its total and its rows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Section {
    pub total: usize,
    pub rows: Vec<SectionRow>,
}

/// What the owner is waited on for, what is overdue and what is due soon: the
/// tickets plugin's own computation, through the schema's public `brief`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Dates {
    pub needs: Section,
    pub overdue: Section,
    pub due_soon: Section,
}

fn section(schema: &dyn Schema, m: &serde_json::Map<String, Value>, name: &str) -> Section {
    let total = m
        .get(&format!("{name}_total"))
        .and_then(Value::as_u64)
        .unwrap_or(0) as usize;
    let rows = m
        .get(name)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|r| {
                    let id = r
                        .get("id")
                        .and_then(Value::as_str)
                        .and_then(|s| parse_id(schema, s).ok())?;
                    let due = r.get("due").and_then(Value::as_str).map(str::to_owned);
                    Some(SectionRow { id, due })
                })
                .collect()
        })
        .unwrap_or_default();
    Section { total, rows }
}

/// The three sections, up to `limit` rows each.
pub fn dates(schema: &dyn Schema, v: &View, now: i64, limit: usize) -> Dates {
    let m = schema.brief(v, now, limit, None);
    Dates {
        needs: section(schema, &m, "needs_flynn"),
        overdue: section(schema, &m, "overdue"),
        due_soon: section(schema, &m, "due_soon"),
    }
}
