//! The pack's `said` part (lane 2E): for the lead, what the owner said since
//! its last look and the questions still open to him.
//!
//! Each answer carries the label it has on record: `relayed`,
//! `relayed_form_yes`, `owner_confirmed`, `owner`, `disputed` or `standing`.
//! Nothing here works out a higher one. A later `label_of` receipt, which only
//! the owner's own tap writes, replaces it.

use super::PackCx;
use super::desk::{first_words, is_pm};
use crate::core::{Core, first_unseen};
use flynnos_items::ids::display;
use flynnos_items::model::View;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

const ROWS: usize = 8;
const WORDS: usize = 40;

/// The comment number in `cm-12` or `cm-12#2`.
fn comment_no(s: &str) -> Option<u64> {
    s.strip_prefix("cm-")?.split('#').next()?.parse().ok()
}

/// The newest `label_of` of each comment, with where it was written.
/// needs lane 6A: it writes these (`confirm_said`, `dispute_said`).
fn relabelled(v: &View) -> BTreeMap<u64, (String, u64)> {
    let mut out = BTreeMap::new();
    for j in v.journal.values() {
        let Some(l) = j.blob.get("label_of") else {
            continue;
        };
        for l in l.as_array().map_or(std::slice::from_ref(l), Vec::as_slice) {
            let to = l["to"].as_str().and_then(comment_no);
            if let (Some(to), Some(label)) = (to, l["label"].as_str())
                && matches!(label, "owner_confirmed" | "disputed")
            {
                out.insert(to, (label.to_owned(), j.first_seq));
            }
        }
    }
    out
}

/// A round put to the owner that has no answer yet.
pub(super) struct Ask {
    pub comment: u64,
    pub about: Vec<String>,
    pub first_question: String,
}

/// The open asks, oldest first. An ask is answered by a `said` on the same
/// comment (`relay_answer` with its questions) or by one whose `to` names it.
/// needs lane 6A: `ask_round` and `relay_answer {to}`.
pub(super) fn open_asks(v: &View) -> Vec<Ask> {
    let answered: BTreeSet<u64> = v
        .journal
        .values()
        .filter_map(|j| j.blob.get("said")?.as_array())
        .flatten()
        .filter_map(|s| comment_no(s["to"].as_str()?))
        .collect();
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
        };
        let Some(ask) = entry("ask") else { continue };
        let live = v.items.get(&c.item).is_some_and(|i| !i.voided);
        if !live || entry("said").is_some() || answered.contains(&c.no) {
            continue;
        }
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
            first_question: ask["qs"][0]["q"].as_str().unwrap_or("").to_owned(),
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
    let labels = relabelled(v);
    let lo = cx.since.map_or(0, first_unseen);
    // newest first; an older answer comes back when its label changed since
    let fresh: Vec<(&Value, u64)> = read["said"]
        .as_array()?
        .iter()
        .filter_map(|r| Some((r, comment_no(r["comment"].as_str()?)?)))
        .filter(|(_, no)| {
            seqs.get(no).is_some_and(|s| *s >= lo)
                || cx.since.is_some() && labels.get(no).is_some_and(|(_, s)| *s >= lo)
        })
        .collect();
    let rows: Vec<String> = fresh
        .iter()
        .take(ROWS)
        .map(|(r, no)| {
            let label = labels
                .get(no)
                .map(|(l, _)| l.as_str())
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

#[cfg(test)]
mod tests {
    use super::super::desk::tests::{Rig, rig};
    use super::*;
    use flynnos_items::model::JournalRec;

    fn answered(r: &Rig) -> (String, u64) {
        r.write(json!({"op":"create","kind":"task","subject":"paint the gate"}));
        let ticket = r.newest("task");
        r.write(json!({"op":"relay_answer","about":ticket,
            "qs":[{"n":1,"q":"Paint the gate?","rec":"yes"}],
            "answers":[{"n":1,"choice":"yes"}],
            "words":"yes paint it","said_at":"2026-03-09T17:29"}));
        let no = r
            .view()
            .comments
            .values()
            .flatten()
            .map(|c| c.no)
            .max()
            .unwrap();
        (ticket, no)
    }

    /// A receipt as lane 6A writes one, added to a copy of the view.
    fn receipt(v: &mut View, blob: Value) -> u64 {
        let no = v.journal.keys().next_back().unwrap() + 1;
        let last = v.journal.values().next_back().unwrap().clone();
        let seq = v.last_seq + 1;
        let rec = JournalRec {
            no,
            blob,
            first_seq: seq,
            ..last
        };
        v.journal.insert(no, rec);
        v.last_seq = seq;
        no
    }

    #[test]
    fn an_answer_shows_its_recorded_label_and_is_never_raised() {
        let r = rig();
        let (ticket, no) = answered(&r);
        let v = r.view();
        let out = r.run(Some("pm"), None, None, &v, part).unwrap();
        assert_eq!(
            out["rows"],
            json!([format!(
                "cm-{no} {ticket} 03-09 17:29 relayed: 1=yes \"yes paint it\""
            )])
        );
        assert!(r.run(Some("builder"), None, None, &v, part).is_none());
    }

    #[test]
    fn a_later_tap_changes_the_label_and_brings_the_row_back() {
        let r = rig();
        let (_, no) = answered(&r);
        let mut v = r.view();
        let seen = v.last_seq;
        assert!(r.run(Some("pm"), Some(seen), None, &v, part).is_none());
        receipt(
            &mut v,
            json!({"label_of":{"to":format!("cm-{no}"),"label":"disputed"}}),
        );
        let out = r.run(Some("pm"), Some(seen), None, &v, part).unwrap();
        assert!(
            out["rows"][0].as_str().unwrap().contains(" disputed: "),
            "{out}"
        );
        // a label the list does not give a tap is not taken
        receipt(
            &mut v,
            json!({"label_of":{"to":format!("cm-{no}"),"label":"owner"}}),
        );
        let out = r.run(Some("pm"), Some(seen), None, &v, part).unwrap();
        assert!(
            out["rows"][0].as_str().unwrap().contains(" disputed: "),
            "{out}"
        );
    }

    #[test]
    fn an_ask_is_open_until_an_answer_names_it() {
        let r = rig();
        let (ticket, _) = answered(&r);
        let mut v = r.view();
        let id = r.id(&ticket);
        let jn = receipt(
            &mut v,
            json!({"ask":[{"at":0,"about":[ticket],"qs":[{"n":1,"q":"Which colour?"}]}]}),
        );
        let mut c = v.comments[&id].last().unwrap().clone();
        c.no += 1;
        c.meta.rc = jn;
        let ask = c.no;
        v.comments.get_mut(&id).unwrap().push(c);
        let out = r.run(Some("pm"), Some(v.last_seq), None, &v, part).unwrap();
        assert_eq!(out["open_asks"], json!([format!("cm-{ask}")]), "{out}");
        receipt(&mut v, json!({"said":[{"at":0,"to":format!("cm-{ask}")}]}));
        assert!(open_asks(&v).is_empty());
    }
}
