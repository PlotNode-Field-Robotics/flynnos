//! `get @said` (FT-1913): the comments that keep what Flynn said, newest
//! first. The structure is in each batch's journal record (`said` and `ask`,
//! written by `flynnos_tron::said`); this only reads it back. A row's label is
//! the one he last gave it on the Portal, else the one it was written with.

use flynnos_items::model::{Comment, View};
use flynnos_tron::said::{MAX_WORDS_CHARS, ask_entry, owner_labels};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::rc::Rc;

pub(crate) const REGISTRY: &str = "@said";
/// The most rows one read gives.
const PAGE: usize = 50;
/// Kept back from `max_bytes` for what stands around the rows.
const AROUND: usize = 600;
/// The most of a question that a row of `@said` shows: the rows go into the
/// wake pack. `get @said/whole/cm-N` gives it whole. His words are short
/// already; only a plain comment's quote can be longer than
/// [`MAX_WORDS_CHARS`], and a row cuts that one too.
const SHOWN_Q: usize = 200;
/// What ends a text that was too long to show whole.
const CUT: &str = " [cut]";

/// `all` in at most `max` characters, and whether it was cut.
fn shorten(all: &str, max: usize) -> (String, bool) {
    if all.chars().count() <= max {
        return (all.to_owned(), false);
    }
    let kept: String = all.chars().take(max - CUT.len()).collect();
    (kept + CUT, true)
}

/// His words for one row. A `relay_answer`'s are in the receipt; a plain
/// comment's are the `span` of its body, never stored twice.
fn words<'a>(said: &'a Value, body: &'a str) -> Option<&'a str> {
    match said["words"].as_str() {
        Some(w) => Some(w),
        // a form's answer: he picked, and typed nothing
        None if said["span"].is_null() => Some(""),
        None => {
            let at = |i: usize| usize::try_from(said["span"][i].as_u64()?).ok();
            body.get(at(0)?..at(1)?)
        }
    }
}

/// The entry of receipt list `key` for the comment at place `at`.
fn entry<'a>(blob: &'a Value, key: &str, at: u64) -> Option<&'a Value> {
    blob.get(key)?
        .as_array()?
        .iter()
        .find(|e| e["at"].as_u64() == Some(at))
}

/// One question as it was asked, with what he chose, the question in at most
/// `max` characters; and whether it was cut.
fn question(q: &Value, said: &Value, max: usize) -> (Value, bool) {
    let (text, cut) = shorten(q["q"].as_str().unwrap_or_default(), max);
    let mut out = json!({"n": q["n"], "q": text, "rec": q["rec"]});
    if let Some(a) = said["answers"]
        .as_array()
        .and_then(|l| l.iter().find(|a| a["n"] == q["n"]))
    {
        out["choice"] = a["choice"].clone();
        out["followed"] = a["followed"].clone();
    }
    (out, cut)
}

/// Every comment that keeps his words or a round put to him, and sits on a
/// live item, oldest first.
fn kept(v: &View) -> Vec<(&Comment, Rc<Value>, u64)> {
    // walks every comment on each call: the journal is asked only for the two
    // member names, and a blob is parsed only for a comment that has one
    let mut all: Vec<&Comment> = v
        .comments
        .values()
        .flatten()
        .filter(|c| {
            v.journal
                .get(&c.meta.rc)
                .is_some_and(|j| j.blob.has("said") || j.blob.has("ask"))
        })
        .collect();
    all.sort_by_key(|c| c.no);
    // a batch's comments are numbered in a row: a comment's place in its
    // batch is counted from the batch's first
    let mut first: BTreeMap<u64, u64> = BTreeMap::new();
    for c in &all {
        first.entry(c.meta.rc).or_insert(c.no);
    }
    // one parsed copy for all the comments of a batch
    let mut blobs: BTreeMap<u64, Rc<Value>> = BTreeMap::new();
    all.into_iter()
        .filter(|c| v.items.get(&c.item).is_some_and(|i| !i.voided))
        .filter_map(|c| {
            let rc = c.meta.rc;
            let blob = match blobs.get(&rc) {
                Some(b) => Rc::clone(b),
                None => {
                    let b = Rc::new(v.journal.get(&rc)?.blob.parse());
                    blobs.insert(rc, Rc::clone(&b));
                    b
                }
            };
            let at = c.no - first.get(&rc)?;
            entry(&blob, "said", at).or_else(|| entry(&blob, "ask", at))?;
            Some((c, blob, at))
        })
        .collect()
}

/// The row of one comment, its texts cut to fit `max` (words, question). A
/// round just asked has no words.
fn row(
    v: &View,
    labels: &BTreeMap<u64, String>,
    (c, blob, at): &(&Comment, Rc<Value>, u64),
    (words_max, q_max): (usize, usize),
    name: &impl Fn(u64) -> String,
    local: &impl Fn(i64) -> String,
) -> Option<Value> {
    let said = entry(blob, "said", *at);
    let mut row = json!({"comment": format!("cm-{}", c.no), "item": name(c.item),
        "recorded": local(c.meta.t), "by": c.meta.agent, "session": c.meta.session});
    let mut cut = false;
    if let Some(said) = said {
        let (text, short) = shorten(words(said, &c.body)?, words_max);
        cut = short;
        row["label"] = labels
            .get(&c.no)
            .map_or_else(|| said["label"].clone(), |l| json!(l));
        row["said_at"] = said["said_at"].clone();
        row["words"] = json!(text);
    }
    let said = said.unwrap_or(&Value::Null);
    // an answer to a round asked earlier: the questions are on that ask
    let ask = match said["to"].as_str() {
        Some(to) => {
            row["to"] = json!(to);
            to.strip_prefix("cm-")
                .and_then(|n| n.parse().ok())
                .and_then(|n| ask_entry(v, n))
        }
        None => entry(blob, "ask", *at).cloned(),
    };
    if let Some(qs) = ask.as_ref().and_then(|a| a["qs"].as_array()) {
        let mine = |q: &&Value| {
            said["to"].is_null()
                || said["answers"]
                    .as_array()
                    .is_some_and(|l| l.iter().any(|a| a["n"] == q["n"]))
        };
        row["qs"] = qs
            .iter()
            .filter(mine)
            .map(|q| {
                let (q, short) = question(q, said, q_max);
                cut |= short;
                q
            })
            .collect();
    }
    if cut {
        row["cut"] = json!(true);
        row["whole"] = json!(format!("get {REGISTRY}/whole/cm-{}", c.no));
    }
    Some(row)
}

/// The rows of `@said`, or of `@said/cm-N` (those recorded before cm-N), or
/// of `@said/whole/X`: nothing cut, for one comment (`cm-N`) or one item's
/// comments, rounds not yet answered too. `None` when the id is none of these.
/// `name` writes an item's id and `local` an instant.
pub(crate) fn read(
    v: &View,
    id: &str,
    max_bytes: usize,
    name: impl Fn(u64) -> String,
    local: impl Fn(i64) -> String,
) -> Option<Value> {
    let rest = id.strip_prefix(REGISTRY)?;
    let whole = rest.strip_prefix("/whole/");
    let before = match (whole, rest) {
        (Some(_), _) | (None, "") => u64::MAX,
        (None, rest) => rest.strip_prefix("/cm-")?.parse().ok()?,
    };
    let max = match whole {
        Some(_) => (usize::MAX, usize::MAX),
        None => (MAX_WORDS_CHARS, SHOWN_Q),
    };
    let mut all = kept(v);
    match whole {
        // one comment, or all of one item's
        Some(of) => all.retain(|(c, _, _)| {
            format!("cm-{}", c.no) == of || name(c.item).eq_ignore_ascii_case(of)
        }),
        // the list is of what he said
        None => all.retain(|(_, blob, at)| entry(blob, "said", *at).is_some()),
    }
    let older: Vec<_> = all.iter().filter(|(c, _, _)| c.no < before).collect();
    let labels = owner_labels(v);
    let mut rows: Vec<Value> = Vec::new();
    let mut used = AROUND;
    let mut last = 0;
    for &one in older.iter().rev().take(PAGE) {
        let Some(row) = row(v, &labels, one, max, &name, &local) else {
            continue;
        };
        used += row.to_string().len() + 1;
        if used > max_bytes && !rows.is_empty() {
            break;
        }
        last = one.0.no;
        rows.push(row);
    }
    let mut out = json!({"count": all.len(), "shown": rows.len()});
    // one item's older rows are each read by their comment
    if rows.len() < older.len() && whole.is_none() {
        out["older"] = json!(format!("get {REGISTRY}/cm-{last}"));
    }
    out["said"] = Value::Array(rows);
    Some(out)
}
