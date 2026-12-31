//! What a withdrawn statement reached (FT-1913, lane 8D): the work to check,
//! in the scope of whoever is reading. Derived on each call, nothing stored.
//!
//! A statement is withdrawn by a receipt with `reverses` (`cm-7`, `rc-7`) or
//! by a `corrects` link to an item (lane 8A). Work is reached two ways, never
//! mixed: `recorded` (a session shown the wrong fact wrote afterwards, or an
//! item links to the one it sits on) and `guess` (text that only names it).
// needs lane 2D: until `withdrawn.rs` calls `reached`, only tests do
#![allow(dead_code)]

use crate::core::{Core, first_unseen};
use crate::wake_pack::PackCx;
use flynnos_items::ids::display;
use flynnos_items::model::{View, id_of_ref};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// The link type that withdraws the item it points at.
const CORRECTS: &str = "corrects";
/// Withdrawals looked at (newest first), and listed; rows listed of each sort.
const LOOKED: usize = 20;
const LISTED: usize = 5;
const ROWS: usize = 8;

struct Withdrawn {
    /// `cm-7`, `rc-7` or an item
    what: String,
    /// what withdrew it
    by: String,
    /// the items the wrong fact sits on
    on: BTreeSet<u64>,
    /// ledger seqs: when it was said (0 for an item) and when it was withdrawn
    said: u64,
    gone: u64,
    said_by: Option<String>,
    /// the writes that are the statement and its withdrawal, not work
    skip: Vec<u64>,
    /// the correcting item, never listed as reached
    corrector: Option<u64>,
}

fn withdrawn(v: &View) -> Vec<Withdrawn> {
    let comment = |n: u64| v.comments.values().flatten().find(|c| c.no == n);
    let mut out = Vec::new();
    for j in v.journal.values() {
        let Some(what) = j.blob.get("reverses").and_then(Value::as_str) else {
            continue;
        };
        let by = v
            .comments
            .values()
            .flatten()
            .find(|c| c.meta.rc == j.no)
            .map_or_else(|| format!("rc-{}", j.no), |c| format!("cm-{}", c.no));
        let target = what
            .split_once('-')
            .and_then(|(k, n)| Some((k, n.parse::<u64>().ok()?)));
        let (on, said, said_by, rc) = match target {
            Some(("cm", n)) => match comment(n) {
                Some(c) => (
                    BTreeSet::from([c.item]),
                    c.seq,
                    c.meta.session.clone(),
                    c.meta.rc,
                ),
                None => continue,
            },
            Some(("rc", n)) => match v.journal.get(&n) {
                Some(t) => {
                    let noted = v.comments.values().flatten().filter(|c| c.meta.rc == n);
                    (
                        t.touched
                            .keys()
                            .copied()
                            .chain(noted.map(|c| c.item))
                            .collect(),
                        t.first_seq,
                        t.meta.session.clone(),
                        n,
                    )
                }
                None => continue,
            },
            _ => continue,
        };
        out.push(Withdrawn {
            what: what.to_owned(),
            by,
            on,
            said,
            gone: j.first_seq,
            said_by: Some(said_by),
            skip: vec![rc, j.no],
            corrector: None,
        });
    }
    for l in v.links.live().filter(|l| l.ty == CORRECTS) {
        let (Some(from), Some(to)) = (id_of_ref(&l.from), id_of_ref(&l.to)) else {
            continue;
        };
        out.push(Withdrawn {
            what: display(to),
            by: display(from),
            on: BTreeSet::from([to]),
            said: 0,
            gone: l.seq,
            said_by: None,
            skip: Vec::new(),
            corrector: Some(from),
        });
    }
    out.sort_by_key(|w| std::cmp::Reverse(w.gone));
    out
}

/// The items written by sessions that had the wrong fact when they wrote, each
/// with those sessions. `seen`: the marker the read log has for a session and
/// an item.
///
/// The read log keeps one marker per item, so a session that read it again
/// after the withdrawal drops out, and a comment (which moves no version) is
/// not seen as read again.
// needs lane 8C: `rl` on a receipt says what its session had seen by then
fn written_after(
    v: &View,
    w: &Withdrawn,
    seen: &dyn Fn(&str, u64) -> Option<u64>,
) -> BTreeMap<u64, BTreeSet<String>> {
    // session -> the first and the end seq of the writes that count
    let mut spans: BTreeMap<&str, Option<(u64, u64)>> = BTreeMap::new();
    let mut out: BTreeMap<u64, BTreeSet<String>> = BTreeMap::new();
    for j in v.journal.values().filter(|j| !w.skip.contains(&j.no)) {
        let sid = j.meta.session.as_str();
        let span = *spans.entry(sid).or_insert_with(|| {
            // whoever said it had it, until it was withdrawn
            if w.said_by.as_deref() == Some(sid) {
                return Some((first_unseen(w.said), w.gone));
            }
            w.on.iter()
                .filter_map(|i| seen(sid, *i))
                .filter(|m| *m >= w.said && *m < w.gone)
                .min()
                .map(|m| (first_unseen(m), u64::MAX))
        });
        if !span.is_some_and(|(lo, end)| j.first_seq >= lo && j.first_seq < end) {
            continue;
        }
        let noted = v
            .comments
            .iter()
            .filter(|(_, l)| l.iter().any(|c| c.meta.rc == j.no))
            .map(|(i, _)| *i);
        for i in j.touched.keys().copied().chain(noted) {
            out.entry(i).or_default().insert(sid.to_owned());
        }
    }
    out
}

/// What the withdrawn statements reached among the items `holds` accepts.
/// `mentions`: the items whose text names an id.
fn reach(
    v: &View,
    holds: &dyn Fn(u64) -> bool,
    seen: &dyn Fn(&str, u64) -> Option<u64>,
    mentions: &dyn Fn(&str) -> Vec<u64>,
) -> Option<Value> {
    let mut out = Vec::new();
    for w in withdrawn(v).into_iter().take(LOOKED) {
        let listed = |i: u64| {
            holds(i) && Some(i) != w.corrector && !v.items.get(&i).is_some_and(|it| it.voided)
        };
        let mut recorded: BTreeMap<u64, Value> = BTreeMap::new();
        let mut guess: BTreeMap<u64, Value> = BTreeMap::new();
        for (i, sessions) in written_after(v, &w, seen) {
            if listed(i) {
                recorded.insert(
                    i,
                    json!({"item": display(i), "why": "written after being shown it", "sessions": sessions}),
                );
            }
        }
        for on in &w.on {
            for l in v.backlinks(*on) {
                let Some(i) = id_of_ref(&l.from).filter(|i| listed(*i)) else {
                    continue;
                };
                if l.ty == CORRECTS || l.seq < w.said {
                    continue;
                }
                // a link made from text is a mention the server recorded
                if l.from_text() {
                    guess.entry(i).or_insert_with(|| {
                        json!({"item": display(i), "why": format!("guess: its text names {}", display(*on))})
                    });
                } else {
                    recorded.entry(i).or_insert_with(|| {
                        json!({"item": display(i), "why": format!("links to {}: {}", display(*on), l.ty)})
                    });
                }
            }
        }
        for i in mentions(&w.what).into_iter().filter(|i| listed(*i)) {
            guess.entry(i).or_insert_with(
                || json!({"item": display(i), "why": format!("guess: its text names {}", w.what)}),
            );
        }
        guess.retain(|i, _| !recorded.contains_key(i));
        if recorded.is_empty() && guess.is_empty() {
            continue;
        }
        let mut row = Map::new();
        row.insert("withdrawn".into(), json!(w.what));
        row.insert("by".into(), json!(w.by));
        let mut more = 0;
        for (key, found) in [("recorded", recorded), ("guess", guess)] {
            if found.is_empty() {
                continue;
            }
            more += found.len().saturating_sub(ROWS);
            row.insert(key.into(), found.into_values().take(ROWS).collect());
        }
        if more > 0 {
            row.insert("more".into(), json!(more));
        }
        out.push(Value::Object(row));
        if out.len() == LISTED {
            break;
        }
    }
    (!out.is_empty()).then_some(Value::Array(out))
}

/// The impact list for the reader of a wake pack: what to check, cut to the
/// reader's scope. `None`: nothing.
pub(crate) fn reached<S: disc::Store>(core: &Core<S>, cx: &PackCx<'_>) -> Option<Value>
where
    S::Error: std::fmt::Debug,
{
    let sx = core.sextant.as_ref()?;
    reach(
        cx.v,
        &|i| cx.scope.holds(i),
        &|sid, i| sx.shown_item(sid, i).map(|s| s.m),
        // needs lane 8B: the mention index
        &|_| Vec::new(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use flynnos_items::ids::make_id;
    use flynnos_items::model::{Comment, JournalRec, Meta, ref_of_id};

    fn id(n: u64) -> u64 {
        make_id("FT", n).unwrap()
    }

    fn meta(rc: u64, session: &str) -> Meta {
        Meta {
            rc,
            t: 0,
            agent: "a".into(),
            session: session.into(),
            wv: 0,
        }
    }

    /// Write `no` at seq `no * 10` by `session`, touching `items`.
    fn write(v: &mut View, no: u64, session: &str, items: &[u64], blob: Value) {
        v.journal.insert(
            no,
            JournalRec {
                no,
                meta: meta(no, session),
                blob,
                touched: items.iter().map(|i| (id(*i), 1)).collect(),
                first_seq: no * 10,
                count: 1,
            },
        );
    }

    fn comment(v: &mut View, no: u64, rc: u64, session: &str, item: u64) {
        v.comments.entry(id(item)).or_default().push(Comment {
            no,
            seq: rc * 10,
            item: id(item),
            body: "the pump is on the north wall".into(),
            meta: meta(rc, session),
        });
    }

    /// `cm-1` on FT-1 at seq 10, withdrawn by `cm-2` at seq 50. `reader` was
    /// shown FT-1 at seq 20 and wrote FT-2 at 30; `other` never saw it.
    fn ledger() -> View {
        let mut v = View::default();
        write(&mut v, 1, "author", &[], json!({}));
        comment(&mut v, 1, 1, "author", 1);
        write(&mut v, 3, "reader", &[2], json!({}));
        write(&mut v, 4, "other", &[3], json!({}));
        write(&mut v, 5, "author", &[], json!({"reverses": "cm-1"}));
        comment(&mut v, 2, 5, "author", 1);
        v
    }

    fn seen(sid: &str, item: u64) -> Option<u64> {
        (sid == "reader" && item == id(1)).then_some(20)
    }

    #[test]
    fn work_written_after_being_shown_it_is_listed_and_no_other() {
        let got = reach(&ledger(), &|_| true, &seen, &|_| Vec::new()).unwrap();
        assert_eq!(
            got,
            json!([{"withdrawn":"cm-1","by":"cm-2","recorded":[
                {"item":"FT-2","why":"written after being shown it","sessions":["reader"]}]}])
        );
    }

    #[test]
    fn the_list_is_cut_to_the_readers_scope() {
        let v = ledger();
        assert_eq!(reach(&v, &|i| i == id(3), &seen, &|_| Vec::new()), None);
    }

    #[test]
    fn a_session_shown_it_only_after_the_withdrawal_is_not_listed() {
        let late = |sid: &str, _: u64| (sid == "reader").then_some(60);
        assert_eq!(reach(&ledger(), &|_| true, &late, &|_| Vec::new()), None);
    }

    #[test]
    fn a_mention_is_labelled_a_guess_and_never_repeats_a_recorded_row() {
        let got = reach(&ledger(), &|_| true, &seen, &|what| {
            assert_eq!(what, "cm-1");
            vec![id(2), id(4)]
        })
        .unwrap();
        assert_eq!(got[0]["recorded"].as_array().unwrap().len(), 1, "{got}");
        assert_eq!(
            got[0]["guess"],
            json!([{"item":"FT-4","why":"guess: its text names cm-1"}])
        );
    }

    #[test]
    fn a_corrects_link_withdraws_an_item_and_lists_what_links_to_it() {
        let mut v = View::default();
        let link = |no: u64, from: u64, ty: &str, to: u64| flynnos_links::LinkRecord {
            no,
            from: ref_of_id(id(from)).unwrap(),
            ty: ty.into(),
            to: ref_of_id(id(to)).unwrap(),
            note: None,
            anchor: None,
            meta: None,
            by: "a".into(),
            session: "author".into(),
            at: 0,
            seq: no * 10,
            removed: None,
            unverified: false,
        };
        assert!(v.links.add(link(1, 2, "references", 1)));
        assert!(v.links.add(link(2, 9, CORRECTS, 1)));
        let got = reach(&v, &|_| true, &|_, _| None, &|_| Vec::new()).unwrap();
        assert_eq!(
            got,
            json!([{"withdrawn":"FT-1","by":"FT-9","recorded":[
                {"item":"FT-2","why":"links to FT-1: references"}]}])
        );
    }
}
