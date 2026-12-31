//! The pack's `waiting_on_flynn` part (lane 2E): for the lead, how much waits
//! on the owner and the few answers that free the most. It is the board's
//! `waiting_on_you`, with the rounds asked by `ask_round` comments added,
//! which the board does not see.

use super::PackCx;
use super::desk::{first_words, is_pm};
use super::said::open_asks;
use crate::core::Core;
// needs lane 3B
use crate::now::board_of;
use flynnos_items::plan::parse_id;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

const ROWS: usize = 3;
const TITLE: usize = 50;

pub(crate) fn part<S: disc::Store>(core: &Core<S>, cx: &PackCx<'_>) -> Option<Value>
where
    S::Error: std::fmt::Debug,
{
    if !is_pm(cx) {
        return None;
    }
    // needs lane 3B
    let board = board_of(core, cx.v, cx.now, cx.marks);
    let theirs = &board["waiting_on_you"];
    // item -> (title, how many open tickets the answer frees)
    let mut rows: BTreeMap<String, (String, u64)> = theirs["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| {
            let title = r["title"].as_str().unwrap_or("").to_owned();
            let frees = r["frees"].as_u64().unwrap_or(0);
            Some((r["item"].as_str()?.to_owned(), (title, frees)))
        })
        .collect();
    let mut frees = theirs["frees"].as_u64().unwrap_or(0);
    let mut counted: BTreeSet<u64> = BTreeSet::new();
    for a in open_asks(cx.v) {
        let about: BTreeSet<u64> = a
            .about
            .iter()
            .filter_map(|r| parse_id(&**core.store.schema(), r).ok())
            .filter(|t| cx.v.is_open(*t))
            .collect();
        let mut most = about.len() as u64;
        for &t in &about {
            // a ticket with its own board row is one answer, not two
            match rows.remove(&flynnos_items::ids::display(t)) {
                Some((_, n)) => most = most.max(n),
                None if !counted.contains(&t) => frees += 1,
                None => {}
            }
            counted.insert(t);
        }
        rows.insert(format!("cm-{}", a.comment), (a.first_question, most));
    }
    if rows.is_empty() {
        return None;
    }
    let count = rows.len();
    let mut top: Vec<(String, (String, u64))> = rows.into_iter().collect();
    top.sort_by_key(|(_, (_, n))| std::cmp::Reverse(*n));
    let top: Vec<Value> = top
        .into_iter()
        .take(ROWS)
        .map(|(item, (title, n))| {
            json!({"item": item, "title": first_words(&title, TITLE), "frees": n})
        })
        .collect();
    Some(json!({"count": count, "frees": frees, "rows": top}))
}
