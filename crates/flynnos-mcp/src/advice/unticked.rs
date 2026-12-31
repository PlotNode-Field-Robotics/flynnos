//! Advice part `unticked` (lane 5B): the acceptance lines still open on an
//! item the plan closes as done.

use super::{AdviceCx, Op};
use crate::core::{Core, id_str};
use flynnos_items::model::ItemState;
use flynnos_tickets::kinds::{Group, def};
use serde_json::{Value, json};

/// The most lines, and the most characters of one.
const SHOWN: usize = 5;
const LINE: usize = 60;

fn done_status(it: &ItemState, status: &str) -> bool {
    matches!(
        def(&it.kind).and_then(|d| d.group_of(status)),
        Some(Group::Done)
    )
}

/// The status an update sets.
fn new_status(o: &Op) -> Option<&str> {
    o.raw["set"]["status"].as_str()
}

fn closes_as_done(o: &Op, it: &ItemState) -> bool {
    match o.op.as_str() {
        "close" => match (o.raw["status"].as_str(), o.raw["resolution"].as_str()) {
            (Some(s), _) => done_status(it, s),
            (None, Some(r)) => r == "done" || done_status(it, r),
            (None, None) => true,
        },
        "update" => new_status(o).is_some_and(|s| done_status(it, s)),
        _ => false,
    }
}

/// The checklist as the plan leaves it: the last one an op writes, else the
/// item's own.
fn checklist<'a>(planned: &'a [Op], id: u64, it: &'a ItemState) -> Option<&'a Vec<Value>> {
    planned
        .iter()
        .filter(|o| o.items.contains(&id))
        .filter_map(|o| o.raw["set"]["acceptance"].as_array())
        .next_back()
        .or_else(|| it.fields.get("acceptance").and_then(Value::as_array))
}

pub(crate) fn part<S: disc::Store>(core: &Core<S>, cx: &AdviceCx<'_>) -> Option<Value>
where
    S::Error: std::fmt::Debug,
{
    let mut rows = Vec::new();
    let mut done = Vec::new();
    let planned = super::planned(core, cx);
    for o in &planned {
        for id in &o.items {
            let Some(it) = cx.v.items.get(id) else {
                continue;
            };
            // a `where` also reads parents: one with a child among the
            // targets is not itself being closed
            let parent_read = o.raw.get("where").is_some()
                && cx
                    .targets
                    .iter()
                    .any(|t| cx.v.items.get(t).is_some_and(|c| c.parent == Some(*id)));
            if parent_read || it.closed.is_some() || done.contains(id) || !closes_as_done(o, it) {
                continue;
            }
            done.push(*id);
            for (i, line) in checklist(&planned, *id, it)
                .into_iter()
                .flatten()
                .enumerate()
            {
                if line["done"] == Value::Bool(true) {
                    continue;
                }
                let text: String = line["text"]
                    .as_str()
                    .unwrap_or_default()
                    .chars()
                    .take(LINE)
                    .collect();
                rows.push(json!({"id": id_str(core, cx.v, *id), "n": i + 1, "line": text}));
            }
        }
    }
    rows.truncate(SHOWN);
    (!rows.is_empty()).then_some(Value::Array(rows))
}
