//! Advice part `rules` (lane 5A): the live rules whose `applies_to` names
//! this kind of change, by id and first line. A rule with no `applies_to` is
//! never here: the brief has it.

use super::{AdviceCx, Op};
use crate::core::Core;
use flynnos_items::model::View;
use flynnos_items::plan::parse_id;
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// The most rules named.
const SHOWN: usize = 5;
/// The most characters of a rule's first line.
const LINE: usize = 60;

/// The op's keys that are not fields of the item.
const NOT_FIELDS: [&str; 13] = [
    "op",
    "kind",
    "id",
    "as",
    "expected_version",
    "reason",
    "where",
    "template",
    "values",
    "fields",
    "set",
    "unset",
    "links",
];

/// What a trigger can name in one op.
#[derive(Default)]
struct Facts {
    op: String,
    kinds: BTreeSet<String>,
    fields: BTreeSet<String>,
    tags: BTreeSet<String>,
}

fn words(v: &Value) -> impl Iterator<Item = String> + '_ {
    v.as_array()
        .into_iter()
        .flatten()
        .chain(v.is_string().then_some(v))
        .filter_map(|s| s.as_str().map(str::to_owned))
}

fn facts(v: &View, o: &Op) -> Facts {
    let mut f = Facts {
        op: o.op.clone(),
        ..Facts::default()
    };
    f.kinds.extend(words(&o.raw["kind"]));
    for key in ["fields", "set"] {
        if let Some(m) = o.raw[key].as_object() {
            f.fields.extend(m.keys().cloned());
        }
    }
    f.fields.extend(words(&o.raw["unset"]));
    if o.op == "create"
        && let Some(m) = o.raw.as_object()
    {
        let top = m.keys().filter(|k| !NOT_FIELDS.contains(&k.as_str()));
        f.fields.extend(top.cloned());
    }
    for tags in [
        &o.raw["tags"],
        &o.raw["fields"]["tags"],
        &o.raw["set"]["tags"],
        &o.raw["add"],
        &o.raw["remove"],
    ] {
        f.tags.extend(words(tags));
    }
    for it in o.items.iter().filter_map(|i| v.items.get(i)) {
        f.kinds.insert(it.kind.clone());
        if let Some(tags) = it.fields.get("tags") {
            f.tags.extend(words(tags));
        }
    }
    f
}

/// Every `+` part of `entry` holds for this one op.
fn matches(entry: &str, f: &Facts) -> bool {
    entry.split('+').all(|part| match part.split_once(':') {
        Some(("op", n)) => f.op == n,
        Some(("kind", n)) => f.kinds.contains(n),
        Some(("field", n)) => f.fields.contains(n),
        Some(("tag", n)) => f.tags.contains(n),
        _ => false,
    })
}

pub(crate) fn part<S: disc::Store>(core: &Core<S>, cx: &AdviceCx<'_>) -> Option<Value>
where
    S::Error: std::fmt::Debug,
{
    let agent = cx
        .session
        .map(|s| s.agent.as_str())
        .or_else(|| cx.who.actor.as_ref().map(|a| a.agent.as_str()));
    let focus = cx.session.and_then(|s| s.focus.as_deref());
    let ops: Vec<Facts> = super::planned(core, cx)
        .iter()
        .map(|o| facts(cx.v, o))
        .collect();
    let schema = core.store.schema();
    // served rules only (live, confirmed, in scope), safety first. The line is
    // read from the record: a served row has lost its line breaks
    let rows: Vec<Value> = core
        .rules_for(cx.v, agent, focus)
        .iter()
        .filter_map(|r| {
            let it = cx.v.items.get(&parse_id(&**schema, r.id()).ok()?)?;
            let applies =
                words(it.fields.get("applies_to")?).any(|e| ops.iter().any(|f| matches(&e, f)));
            let text = it.fields.get("text")?.as_str()?;
            let first = text.lines().next().unwrap_or_default();
            let line: String = first.chars().take(LINE).collect();
            applies.then(|| json!({"id": r.id(), "line": line}))
        })
        .take(SHOWN)
        .collect();
    (!rows.is_empty()).then_some(Value::Array(rows))
}
