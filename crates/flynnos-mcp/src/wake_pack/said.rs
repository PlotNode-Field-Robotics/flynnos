//! The pack's `said` part (lane 2E): for the lead, what the owner said since
//! its last look and the questions still open to him.
//!
//! Each answer carries the label it has on record: `relayed`,
//! `relayed_form_yes`, `owner_confirmed`, `owner`, `disputed` or `standing`.
//! Nothing here works out a higher one: the current label is
//! `tron::said::owner_labels`, which only the owner's own taps change.

use super::PackCx;
use super::desk::{first_words, is_pm};
use crate::core::{Core, first_unseen};
use flynnos_items::ids::display;
use flynnos_items::model::View;
// needs lane 6A
use flynnos_tron::said::owner_labels;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

const ROWS: usize = 8;
const WORDS: usize = 40;

/// The comment number in `cm-12` or `cm-12#2`.
fn comment_no(s: &str) -> Option<u64> {
    s.strip_prefix("cm-")?.split('#').next()?.parse().ok()
}

/// The comments whose label was changed at ledger position `lo` or later.
fn relabelled_since(v: &View, lo: u64) -> BTreeSet<u64> {
    v.journal
        .values()
        .filter(|j| j.first_seq >= lo)
        .filter_map(|j| comment_no(j.blob.get("label_of")?["to"].as_str()?))
        .collect()
}

/// A round put to the owner that has no answer yet.
pub(crate) struct Ask {
    pub comment: u64,
    pub about: Vec<String>,
    pub first_question: String,
}

/// The open asks, oldest first: every comment that asked a question nobody
/// has answered yet, whether on that comment (`relay_answer` with its
/// questions) or later by a `said` whose `to` names it (`relay_answer {to}`,
/// lane 6A). It reads the view alone, so `mcp/said.rs` or the board can take
/// it over as it is.
pub(crate) fn open_asks(v: &View) -> Vec<Ask> {
    let numbers = |said: &Value| -> Vec<u64> {
        said["answers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| a["n"].as_u64())
            .collect()
    };
    // comment number -> the questions answered later
    let mut later: BTreeMap<u64, BTreeSet<u64>> = BTreeMap::new();
    for said in v
        .journal
        .values()
        .filter_map(|j| match j.blob.get("said") {
            Some(Value::Array(a)) => Some(a),
            _ => None,
        })
        .flatten()
    {
        if let Some(to) = said["to"].as_str().and_then(comment_no) {
            later.entry(to).or_default().extend(numbers(&said));
        }
    }
    // a comment's place in its batch is counted from the batch's first
    let mut first: BTreeMap<u64, u64> = BTreeMap::new();
    for c in v.comments.values().flatten() {
        let no = first.entry(c.meta.rc).or_insert(c.no);
        *no = (*no).min(c.no);
    }
    let mut out = Vec::new();
    for c in v.comments.values().flatten() {
        let Some(j) = v.journal.get(&c.meta.rc) else {
            continue;
        };
        let at = c.no - first[&c.meta.rc];
        let entry = |key: &str| {
            j.blob
                .get(key)?
                .as_array()?
                .iter()
                .find(|e| e["at"].as_u64() == Some(at))
                .cloned()
        };
        let Some(ask) = entry("ask") else { continue };
        if v.items.get(&c.item).is_none_or(|i| i.voided) {
            continue;
        }
        let mut answered = later.get(&c.no).cloned().unwrap_or_default();
        answered.extend(entry("said").as_ref().map(numbers).unwrap_or_default());
        let Some(open) = ask["qs"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|q| q["n"].as_u64().is_some_and(|n| !answered.contains(&n)))
        else {
            continue;
        };
        let about = match &ask["about"] {
            Value::Array(a) => a
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
            Value::String(s) => vec![s.clone()],
            _ => vec![display(c.item)],
        };
        out.push(Ask {
            comment: c.no,
            about,
            first_question: open["q"].as_str().unwrap_or("").to_owned(),
        });
    }
    out.sort_by_key(|a| a.comment);
    out
}

pub(crate) fn part<S: disc::Store>(_core: &Core<S>, cx: &PackCx<'_>) -> Option<Value>
where
    S::Error: std::fmt::Debug,
{
    if !is_pm(cx) {
        return None;
    }
    let v = cx.v;
    // one reader of his words: what `get @said` shows
    let read = crate::said::read(v, crate::said::REGISTRY, usize::MAX, display, |_| {
        String::new()
    })?;
    let seqs: BTreeMap<u64, u64> = v
        .comments
        .values()
        .flatten()
        .map(|c| (c.no, c.seq))
        .collect();
    // needs lane 6A
    let labels = owner_labels(v);
    let lo = cx.since.map_or(0, first_unseen);
    let changed = cx
        .since
        .map(|_| relabelled_since(v, lo))
        .unwrap_or_default();
    // newest first; an older answer comes back when its label changed since
    let fresh: Vec<(&Value, u64)> = read["said"]
        .as_array()?
        .iter()
        .filter_map(|r| Some((r, comment_no(r["comment"].as_str()?)?)))
        .filter(|(_, no)| seqs.get(no).is_some_and(|s| *s >= lo) || changed.contains(no))
        .collect();
    let rows: Vec<String> = fresh
        .iter()
        .take(ROWS)
        .map(|(r, no)| {
            let label = labels
                .get(no)
                .map(String::as_str)
                .or_else(|| r["label"].as_str())
                .unwrap_or("relayed");
            let at = r["said_at"].as_str().unwrap_or("");
            let at = at.get(5..).unwrap_or(at).replace('T', " ");
            let picks: String = r["qs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|q| {
                    let choice = first_words(q["choice"].as_str()?, 16);
                    Some(format!(" {}={choice}", q["n"]))
                })
                .collect();
            format!(
                "cm-{no} {} {at} {label}:{picks} \"{}\"",
                r["item"].as_str().unwrap_or(""),
                first_words(r["words"].as_str().unwrap_or(""), WORDS)
            )
        })
        .collect();
    let asks: Vec<String> = open_asks(v)
        .iter()
        .map(|a| format!("cm-{}", a.comment))
        .collect();
    if rows.is_empty() && asks.is_empty() {
        return None;
    }
    let mut out = json!({"rows": rows});
    if fresh.len() > ROWS {
        out["more"] = json!(format!("{} more: get @said", fresh.len() - ROWS));
    }
    if !asks.is_empty() {
        out["open_asks"] = json!(asks);
    }
    Some(out)
}
