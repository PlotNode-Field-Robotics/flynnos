//! Advice part `held_by` (lane 5B): live claims of others on the items the
//! plan touches, and on the files or devices the session or the plan names.
//! A claim keeps those in its own write's journal blob (`paths`, `devices`).

use super::AdviceCx;
use crate::core::{Core, id_str};
use crate::scope::paths_overlap;
use flynnos_items::model::ClaimRec;
use serde_json::{Value, json};

/// The most rows.
const SHOWN: usize = 5;

fn words(v: &Value) -> impl Iterator<Item = String> + '_ {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s.as_str().map(str::to_owned))
}

/// The caller's own claim: its session's, or with no session its connection's.
fn mine(cx: &AdviceCx<'_>, c: &ClaimRec) -> bool {
    match (cx.session, cx.who.actor.as_ref()) {
        (Some(s), _) => c.holder.session == s.id && c.holder.agent == s.agent,
        (None, Some(a)) => c.holder.session == a.session && c.holder.agent == a.agent,
        (None, None) => false,
    }
}

pub(crate) fn part<S: disc::Store>(core: &Core<S>, cx: &AdviceCx<'_>) -> Option<Value>
where
    S::Error: std::fmt::Debug,
{
    let row = |c: &ClaimRec, item: u64| {
        json!({"id": id_str(core, cx.v, item), "by": c.holder.agent,
            "session": c.holder.session, "claim": format!("cl-{}", c.no)})
    };
    let mut rows: Vec<Value> = cx
        .targets
        .iter()
        .filter_map(|id| {
            let c = cx.v.live_claim(*id, cx.now)?;
            (!mine(cx, c)).then(|| row(c, *id))
        })
        .collect();
    let (mut paths, mut devices) = (cx.scope.paths.clone(), cx.scope.devices.clone());
    for o in super::planned(core, cx) {
        for at in [&o.raw, &o.raw["fields"], &o.raw["set"]] {
            paths.extend(words(&at["paths"]));
            devices.extend(words(&at["devices"]));
        }
    }
    if !paths.is_empty() || !devices.is_empty() {
        let others =
            cx.v.claims
                .values()
                .filter(|c| c.live(cx.now) && !mine(cx, c));
        for c in others {
            let Some(blob) = cx.v.journal.get(&c.rc).map(|j| j.blob.parse()) else {
                continue;
            };
            let Some(first) = c.items.keys().next().copied() else {
                continue;
            };
            let held: Vec<String> = words(&blob["paths"]).collect();
            if let Some((_, theirs)) = paths_overlap(&paths, &held).into_iter().next() {
                let mut r = row(c, first);
                r["path"] = json!(theirs);
                rows.push(r);
            }
            if let Some(d) = words(&blob["devices"]).find(|d| devices.contains(d)) {
                let mut r = row(c, first);
                r["device"] = json!(d);
                rows.push(r);
            }
        }
    }
    rows.truncate(SHOWN);
    (!rows.is_empty()).then_some(Value::Array(rows))
}
