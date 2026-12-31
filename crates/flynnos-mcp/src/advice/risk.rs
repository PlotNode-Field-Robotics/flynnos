//! Advice part `risk` (lane 5C): four questions FlynnOS answers from its own
//! records, and only for a risky write: a void, an undo, a bulk op, a kind
//! change or a field removed, or a change to a rule, instruction, procedure,
//! decision or device.

use super::{AdviceCx, Op};
use crate::core::Core;
use flynnos_items::model::{Event, ItemState};
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// Records that others act on.
const GUARDED: [&str; 6] = [
    "rule",
    "instruction",
    "procedure",
    "decision",
    "legacy_decision",
    "device",
];
/// Fields that hold what a record states.
const STATED: [&str; 5] = ["subject", "title", "body", "text", "words"];

fn kind_changed(o: &Op) -> bool {
    o.op == "update" && !o.raw["set"]["kind"].is_null()
}

fn risky(cx: &AdviceCx<'_>, planned: &[Op]) -> bool {
    let bulk = cx
        .ops
        .as_array()
        .into_iter()
        .flatten()
        .any(|o| o["op"] == "for_each" || o.get("where").is_some());
    bulk || planned.iter().any(|o| {
        let adds_only = matches!(o.op.as_str(), "comment" | "tag" | "untag" | "link");
        matches!(o.op.as_str(), "void" | "undo")
            || kind_changed(o)
            || o.raw["unset"].as_array().is_some_and(|u| !u.is_empty())
            || (!adds_only
                && o.items
                    .iter()
                    .filter_map(|i| cx.v.items.get(i))
                    .any(|it| GUARDED.contains(&it.kind.as_str())))
    })
}

/// Voided, retired or superseded since `seen`, or its statement rewritten by
/// another session.
fn corrected(it: &ItemState, seen: u32, sid: &str) -> bool {
    if it.version <= seen {
        return false;
    }
    let gone = it.voided
        || matches!(
            it.fields.get("state").and_then(Value::as_str),
            Some("retired" | "superseded")
        );
    gone || it.history.iter().any(|h| {
        h.version > seen
            && h.meta.session != sid
            && matches!(&h.ev, Event::Patched { set, .. }
                if STATED.iter().any(|f| set.contains_key(*f)))
    })
}

pub(crate) fn part<S: disc::Store>(core: &Core<S>, cx: &AdviceCx<'_>) -> Option<Value>
where
    S::Error: std::fmt::Debug,
{
    let planned = super::planned(core, cx);
    if !risky(cx, &planned) {
        return None;
    }
    let mut written: BTreeSet<u64> = planned
        .iter()
        .flat_map(|o| o.items.iter().copied())
        .collect();
    if written.is_empty() {
        written.extend(cx.targets);
    }
    let items = || written.iter().filter_map(|i| cx.v.items.get(i));
    let shown = super::shown(core, cx.session);
    // with no session nothing was read
    let read_current = cx.session.is_some()
        && items().all(|it| shown.get(&it.id).is_some_and(|s| s.v >= it.version));
    let corrected_since = cx.session.is_some_and(|session| {
        shown.iter().any(|(id, s)| {
            cx.v.items
                .get(id)
                .is_some_and(|it| corrected(it, s.v, &session.id))
        })
    });
    // an `undo` takes back every write but these
    let way_back = !planned.iter().any(|o| o.op == "void" || kind_changed(o));
    // a written item with acceptance lines says how to tell
    let way_to_check = items().next().is_some()
        && items().all(|it| {
            it.fields
                .get("acceptance")
                .and_then(Value::as_array)
                .is_some_and(|a| !a.is_empty())
        });
    Some(
        json!({"read_current": read_current, "corrected_since": corrected_since,
        "way_back": way_back, "way_to_check": way_to_check}),
    )
}
