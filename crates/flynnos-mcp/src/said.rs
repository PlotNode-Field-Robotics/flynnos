//! `get @said` (FT-1913): the comments that keep what Flynn said, newest
//! first. The structure is in each batch's journal record (`said` and `ask`,
//! written by `flynnos_tron::said`); this only reads it back. A row's label is
//! the one he last gave it on the Portal, else the one it was written with.

use flynnos_items::model::{Comment, View};
use flynnos_tron::said::{MAX_WORDS_CHARS, ask_entry, owner_labels};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(crate) const REGISTRY: &str = "@said";
/// The most rows one read gives.
const PAGE: usize = 50;
/// Kept back from `max_bytes` for what stands around the rows.
const AROUND: usize = 600;
/// What ends words that were too long to show whole.
const CUT: &str = " [cut]";

/// His words for one row, and whether they were cut. A `relay_answer`'s are
/// in the receipt; a plain comment's are the `span` of its body, never stored
/// twice.
fn words(said: &Value, body: &str) -> Option<(String, bool)> {
    let all = match said["words"].as_str() {
        Some(w) => w,
        // a form's answer: he picked, and typed nothing
        None if said["span"].is_null() => "",
        None => {
            let at = |i: usize| usize::try_from(said["span"][i].as_u64()?).ok();
            body.get(at(0)?..at(1)?)?
        }
    };
    Some(if all.chars().count() <= MAX_WORDS_CHARS {
        (all.to_owned(), false)
    } else {
        let kept: String = all.chars().take(MAX_WORDS_CHARS - CUT.len()).collect();
        (kept + CUT, true)
    })
}

/// The entry of receipt list `key` for the comment at place `at`.
fn entry<'a>(blob: &'a Value, key: &str, at: u64) -> Option<&'a Value> {
    blob.get(key)?
        .as_array()?
        .iter()
        .find(|e| e["at"].as_u64() == Some(at))
}

/// One question as it was asked, with what he chose.
fn question(q: &Value, said: &Value) -> Value {
    let mut out = json!({"n": q["n"], "q": q["q"], "rec": q["rec"]});
    if let Some(a) = said["answers"]
        .as_array()
        .and_then(|l| l.iter().find(|a| a["n"] == q["n"]))
    {
        out["choice"] = a["choice"].clone();
        out["followed"] = a["followed"].clone();
    }
    out
}

/// Every comment that keeps his words and sits on a live item, oldest first.
fn kept(v: &View) -> Vec<(&Comment, &Value, u64)> {
    // walks every comment on each call; once journal blobs are kept as text,
    // `j.blob` here must go through `JournalRec`'s blob accessor
    let mut all: Vec<&Comment> = v
        .comments
        .values()
        .flatten()
        .filter(|c| {
            v.journal
                .get(&c.meta.rc)
                .is_some_and(|j| j.blob.get("said").is_some())
        })
        .collect();
    all.sort_by_key(|c| c.no);
    // a batch's comments are numbered in a row: a comment's place in its
    // batch is counted from the batch's first
    let mut first: BTreeMap<u64, u64> = BTreeMap::new();
    for c in &all {
        first.entry(c.meta.rc).or_insert(c.no);
    }
    all.into_iter()
        .filter(|c| v.items.get(&c.item).is_some_and(|i| !i.voided))
        .filter_map(|c| {
            let blob = &v.journal.get(&c.meta.rc)?.blob;
            let at = c.no - first.get(&c.meta.rc)?;
            entry(blob, "said", at)?;
            Some((c, blob, at))
        })
        .collect()
}

/// The rows of `@said`, or of `@said/cm-N` (those recorded before cm-N).
/// `None` when the id is neither. `name` writes an item's id and `local` an
/// instant.
pub(crate) fn read(
    v: &View,
    id: &str,
    max_bytes: usize,
    name: impl Fn(u64) -> String,
    local: impl Fn(i64) -> String,
) -> Option<Value> {
    let before = match id.strip_prefix(REGISTRY)? {
        "" => u64::MAX,
        rest => rest.strip_prefix("/cm-")?.parse().ok()?,
    };
    let all = kept(v);
    let older: Vec<_> = all.iter().filter(|(c, _, _)| c.no < before).collect();
    let labels = owner_labels(v);
    let mut rows: Vec<Value> = Vec::new();
    let mut used = AROUND;
    let mut last = 0;
    for &&(c, blob, at) in older.iter().rev().take(PAGE) {
        let said = entry(blob, "said", at)?;
        let Some((words, cut)) = words(said, &c.body) else {
            continue;
        };
        let mut row = json!({"comment": format!("cm-{}", c.no), "item": name(c.item),
            "label": labels.get(&c.no).map_or_else(|| said["label"].clone(), |l| json!(l)),
            "said_at": said["said_at"], "words": words,
            "recorded": local(c.meta.t), "by": c.meta.agent, "session": c.meta.session});
        if cut {
            row["cut"] = json!(true);
        }
        // an answer to a round asked earlier: the questions are on that ask
        let ask = match said["to"].as_str() {
            Some(to) => {
                row["to"] = json!(to);
                to.strip_prefix("cm-")
                    .and_then(|n| n.parse().ok())
                    .and_then(|n| ask_entry(v, n))
            }
            None => entry(blob, "ask", at).cloned(),
        };
        if let Some(qs) = ask.as_ref().and_then(|a| a["qs"].as_array()) {
            let mine = |q: &&Value| {
                said["to"].is_null()
                    || said["answers"]
                        .as_array()
                        .is_some_and(|l| l.iter().any(|a| a["n"] == q["n"]))
            };
            row["qs"] = qs.iter().filter(mine).map(|q| question(q, said)).collect();
        }
        used += row.to_string().len() + 1;
        if used > max_bytes && !rows.is_empty() {
            break;
        }
        last = c.no;
        rows.push(row);
    }
    let mut out = json!({"count": all.len(), "shown": rows.len()});
    if rows.len() < older.len() {
        out["older"] = json!(format!("get {REGISTRY}/cm-{last}"));
    }
    out["said"] = Value::Array(rows);
    Some(out)
}
