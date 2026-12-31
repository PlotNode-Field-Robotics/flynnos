//! Advice part `changed` (lane 5B): what others did, since this session read
//! them, to the items the plan touches. Field names and counts only.

use super::AdviceCx;
use crate::core::{Core, first_unseen, id_str};
use flynnos_items::model::Event;
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// The most items listed, and the most names per item.
const SHOWN: usize = 5;

fn name_of(ev: &Event, out: &mut BTreeSet<String>) {
    let word = match ev {
        Event::Patched { set, unset, .. } => {
            out.extend(set.keys().cloned());
            out.extend(unset.iter().cloned());
            return;
        }
        Event::Closed { .. } => "closed",
        Event::Reopened { .. } => "reopened",
        Event::Moved { .. } => "parent",
        Event::Voided {} => "voided",
        Event::LinkAdded { .. } | Event::LinkRemoved { .. } => "links",
        Event::Tagged { .. } => "tags",
        Event::KindChanged { .. } => "kind",
        // comments are counted apart, and a claim changes nothing
        _ => return,
    };
    out.insert(word.to_owned());
}

pub(crate) fn part<S: disc::Store>(core: &Core<S>, cx: &AdviceCx<'_>) -> Option<Value>
where
    S::Error: std::fmt::Debug,
{
    let sid = cx.session?.id.as_str();
    let shown = super::shown(core, cx.session);
    let rows: Vec<Value> = cx
        .targets
        .iter()
        .filter_map(|id| {
            let seen = shown.get(id)?;
            let it = cx.v.items.get(id)?;
            let mut what = BTreeSet::new();
            let mut by = None;
            for h in &it.history {
                if h.version > seen.v && h.meta.session != sid {
                    let mut names = BTreeSet::new();
                    name_of(&h.ev, &mut names);
                    if !names.is_empty() {
                        by = Some(&h.meta.agent);
                        what.append(&mut names);
                    }
                }
            }
            let lo = first_unseen(seen.m);
            let mut notes = 0;
            for c in cx.v.comments.get(id).into_iter().flatten() {
                if c.seq >= lo && c.meta.session != sid {
                    notes += 1;
                    by = by.or(Some(&c.meta.agent));
                }
            }
            let mut row = json!({"id": id_str(core, cx.v, *id), "by": by?});
            if !what.is_empty() {
                row["what"] = json!(what.into_iter().take(SHOWN).collect::<Vec<_>>());
            }
            if notes > 0 {
                row["notes"] = json!(notes);
            }
            Some(row)
        })
        .take(SHOWN)
        .collect();
    (!rows.is_empty()).then_some(Value::Array(rows))
}
