//! The pack's `waiting_on_flynn` part (lane 2E): for the lead, how much waits
//! on the owner and the few answers that free the most. The shape is the
//! board's `waiting_on_you`.
//!
//! needs lane 3B: `now::board` reads the store itself and a part runs under the
//! store's lock, so this is built from the view. When the board can be built
//! from a `View`, take its `waiting_on_you` here.

use super::PackCx;
use super::desk::{field, first_words, is_pm};
use super::said::open_asks;
use crate::core::Core;
use crate::wait::{On, WaitCx, wait_of};
use flynnos_items::ids::display;
use flynnos_items::model::ItemState;
use flynnos_items::plan::parse_id;
use flynnos_tickets::computed::{group_of, status_of, waits_on_owner};
use serde_json::{Value, json};
use std::collections::BTreeSet;

const ROWS: usize = 3;

pub(crate) fn part<S: disc::Store>(core: &Core<S>, cx: &PackCx<'_>) -> Option<Value>
where
    S::Error: std::fmt::Debug,
{
    if !is_pm(cx) {
        return None;
    }
    let v = cx.v;
    // (what to answer, the open tickets it frees, what it asks)
    let mut rows: Vec<(String, BTreeSet<u64>, String)> = Vec::new();
    let mut asked: BTreeSet<u64> = BTreeSet::new();
    let freed_by = |id: u64| -> BTreeSet<u64> {
        let blocks = v.items.get(&id).into_iter().flat_map(|it| &it.links);
        std::iter::once(id)
            .chain(blocks.filter(|l| l.ty == "blocks").map(|l| l.to))
            .filter(|t| v.is_open(*t))
            .collect()
    };
    for a in open_asks(v) {
        let about: Vec<u64> = a
            .about
            .iter()
            .filter_map(|r| parse_id(&**core.store.schema(), r).ok())
            .collect();
        asked.extend(&about);
        let frees = about.into_iter().flat_map(freed_by).collect();
        rows.push((format!("cm-{}", a.comment), frees, a.first_question));
    }
    let watch = WaitCx::of(core, cx.now);
    let waits = |it: &ItemState| {
        // a parked idea says what would bring it back (FT-2022)
        let parked = it.kind == "idea" && status_of(it) == Some("parked");
        (waits_on_owner(it) && !parked)
            || (it.kind == "question" && status_of(it) == Some("asked"))
            || wait_of(v, &watch, it.id).is_some_and(|(w, _, _)| w.on == On::Flynn)
    };
    for it in v.items.values() {
        let open = v.is_open(it.id) && !group_of(it).is_some_and(|g| g.finished());
        if open && !asked.contains(&it.id) && waits(it) {
            let what = field(it, "subject").unwrap_or("").to_owned();
            rows.push((display(it.id), freed_by(it.id), what));
        }
    }
    if rows.is_empty() {
        return None;
    }
    // stable: of two that free as much, the earlier stays first
    rows.sort_by_key(|(_, frees, _)| std::cmp::Reverse(frees.len()));
    let all: BTreeSet<u64> = rows.iter().flat_map(|(_, f, _)| f).copied().collect();
    let top: Vec<String> = rows
        .iter()
        .take(ROWS)
        .map(|(id, f, what)| format!("{id} frees {}: {}", f.len(), first_words(what, 50)))
        .collect();
    Some(json!({"count": rows.len(), "frees": all.len(), "rows": top}))
}

#[cfg(test)]
mod tests {
    use super::super::desk::tests::rig;
    use super::*;

    #[test]
    fn what_waits_on_him_is_counted_with_what_it_frees() {
        let r = rig();
        r.write(json!({"op":"create","kind":"task","subject":"order the paint"}));
        let blocked = r.newest("task");
        r.write(
            json!({"op":"create","kind":"task","subject":"pick a colour",
            "status":"waiting","waiting_on":"flynn: green or blue"}),
        );
        let pick = r.newest("task");
        r.write(
            json!({"op":"create","kind":"task","subject":"sand the gate",
            "status":"waiting","waiting_on":"weather"}),
        );
        r.write(json!({"op":"link","from":pick,"to":blocked,"type":"blocks"}));
        let v = r.view();
        let out = r.run(Some("pm"), None, None, &v, part).unwrap();
        assert_eq!(
            out,
            json!({"count":1,"frees":2,"rows":[format!("{pick} frees 2: pick a colour")]})
        );
        assert!(r.run(Some("builder"), None, None, &v, part).is_none());
    }
}
