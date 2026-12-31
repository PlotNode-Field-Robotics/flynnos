//! Advice part `dead_ends` (lane 5C): work near this write that was dropped,
//! and why. Near: an item the plan touches, one linked to it, or one whose
//! title is much like a new item's.

use super::AdviceCx;
use crate::core::{Core, id_str};
use flynnos_items::model::{Event, ItemState, View};
use flynnos_tickets::kinds::{Group, def};
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// The most rows, and the most characters of a reason.
const SHOWN: usize = 3;
const WHY: usize = 80;

/// The word the item was dropped with: a resolution or a canceled status.
/// A duplicate lives on elsewhere, so it is no dead end.
fn dropped(it: &ItemState) -> Option<&str> {
    let closed = it.closed.as_ref().filter(|_| !it.voided)?;
    match closed.resolution.as_deref() {
        Some("duplicate" | "done") => return None,
        Some(r @ ("wont_do" | "obsolete")) => return Some(r),
        _ => {}
    }
    let status = it.fields.get("status")?.as_str()?;
    matches!(def(&it.kind)?.group_of(status), Some(Group::Canceled)).then_some(status)
}

/// The first line of the note written with the close, else of the last one.
fn why(v: &View, it: &ItemState) -> Option<String> {
    let rc = it
        .history
        .iter()
        .rev()
        .find(|h| matches!(h.ev, Event::Closed { .. }))
        .map(|h| h.meta.rc);
    let notes = v.comments.get(&it.id)?;
    let note = notes
        .iter()
        .find(|c| Some(c.meta.rc) == rc)
        .or_else(|| notes.last())?;
    let first = note.body.lines().map(str::trim).find(|l| !l.is_empty())?;
    Some(first.chars().take(WHY).collect())
}

/// The words of a title worth comparing.
fn words(title: &str) -> BTreeSet<String> {
    title
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 4)
        .map(str::to_lowercase)
        .collect()
}

/// At least two words shared, and at least half of all the words.
fn alike(a: &BTreeSet<String>, b: &BTreeSet<String>) -> bool {
    let shared = a.intersection(b).count();
    shared >= 2 && shared * 2 >= a.union(b).count()
}

fn title(of: &Value) -> Option<&str> {
    of["subject"].as_str().or_else(|| of["title"].as_str())
}

pub(crate) fn part<S: disc::Store>(core: &Core<S>, cx: &AdviceCx<'_>) -> Option<Value>
where
    S::Error: std::fmt::Debug,
{
    let mut near = Vec::new();
    for id in cx.targets {
        near.push(*id);
        if let Some(it) = cx.v.items.get(id) {
            near.extend(it.links.iter().map(|l| l.to));
        }
        near.extend(cx.v.inbound.get(id).into_iter().flatten().map(|(_, s)| *s));
    }
    let new: Vec<BTreeSet<String>> = super::planned(core, cx)
        .iter()
        .filter(|o| matches!(o.op.as_str(), "create" | "capture"))
        .filter_map(|o| title(&o.raw).or_else(|| title(&o.raw["fields"])))
        .map(words)
        .collect();
    if !new.is_empty() {
        let like = cx.v.items.values().filter(|it| {
            dropped(it).is_some()
                && ["subject", "title"]
                    .iter()
                    .find_map(|k| it.fields.get(*k)?.as_str())
                    .is_some_and(|t| {
                        let old = words(t);
                        new.iter().any(|n| alike(n, &old))
                    })
        });
        near.extend(like.map(|it| it.id));
    }
    let mut seen = BTreeSet::new();
    let rows: Vec<Value> = near
        .into_iter()
        .filter(|id| seen.insert(*id))
        .filter_map(|id| {
            let it = cx.v.items.get(&id)?;
            let word = dropped(it)?;
            let day = core.cfg.time_zone.date(it.closed.as_ref()?.t);
            let mut row = json!({"id": id_str(core, cx.v, id), "as": word, "day": day});
            if let Some(w) = why(cx.v, it) {
                row["why"] = json!(w);
            }
            Some(row)
        })
        .take(SHOWN)
        .collect();
    (!rows.is_empty()).then_some(Value::Array(rows))
}
