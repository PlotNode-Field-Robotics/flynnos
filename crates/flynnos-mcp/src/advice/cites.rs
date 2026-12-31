//! Advice part `cites` (lane 5A): the ids the ops write in their text that
//! do not stand up: unknown, voided, retired or superseded, changed since
//! the session read them, or never shown to it. An id that is fine is not
//! listed. The ids are read by the one mention parser of the records.

use super::AdviceCx;
use crate::core::Core;
use flynnos_items::plan::parse_id;
use flynnos_sextant::Shown;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// The most cited ids listed.
const SHOWN: usize = 5;
/// Keys whose strings say which item is written, not what is cited.
const NOT_TEXT: [&str; 6] = ["op", "kind", "id", "as", "expected_version", "where"];

fn texts<'a>(v: &'a Value, out: &mut Vec<&'a str>) {
    match v {
        Value::String(s) => out.push(s),
        Value::Array(a) => a.iter().for_each(|v| texts(v, out)),
        Value::Object(m) => m
            .iter()
            .filter(|(k, _)| !NOT_TEXT.contains(&k.as_str()))
            .for_each(|(_, v)| texts(v, out)),
        _ => {}
    }
}

fn state_of(cx: &AdviceCx<'_>, shown: &BTreeMap<u64, Shown>, id: u64) -> Option<&'static str> {
    let Some(it) = cx.v.items.get(&id) else {
        return Some("unknown");
    };
    if it.voided {
        return Some("voided");
    }
    match it.fields.get("state").and_then(Value::as_str) {
        Some("retired") => return Some("retired"),
        Some("superseded") => return Some("superseded"),
        _ => {}
    }
    let sid = cx.session?.id.as_str();
    match shown.get(&id) {
        Some(s) if s.v < it.version && it.updated.session != sid => Some("changed"),
        None if it.created.session != sid => Some("unseen"),
        _ => None,
    }
}

pub(crate) fn part<S: disc::Store>(core: &Core<S>, cx: &AdviceCx<'_>) -> Option<Value>
where
    S::Error: std::fmt::Debug,
{
    let planned = super::planned(core, cx);
    let shown = super::shown(core, cx.session);
    let mut all = Vec::new();
    planned.iter().for_each(|o| texts(&o.raw, &mut all));
    let schema = core.store.schema();
    let rows: Vec<Value> = flynnos_records::mentions::links(all)
        .into_iter()
        .filter_map(|(_, id)| {
            let n = parse_id(&**schema, &id).ok()?;
            // what the plan writes is `changed`'s to judge
            if cx.targets.contains(&n) {
                return None;
            }
            Some(json!({"id": id, "state": state_of(cx, &shown, n)?}))
        })
        .take(SHOWN)
        .collect();
    (!rows.is_empty()).then_some(Value::Array(rows))
}
