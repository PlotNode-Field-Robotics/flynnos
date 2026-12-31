//! What a withdrawn statement reached (FT-1913, lane 8D): the work to check,
//! in the scope of whoever is reading. Derived on each call, nothing stored.
//!
//! A statement is withdrawn by a receipt with `reverses` (`cm-7`, `rc-7`) or
//! by a `corrects` link to an item (lane 8A). Work is reached two ways, never
//! mixed: `recorded` (a session shown the wrong fact wrote afterwards, or an
//! item links to the one it sits on) and `guess` (text that only names it).
//!
//! Only he withdraws his own words, a live rule or a decided decision. From
//! anyone else that is a dispute: listed under `disputed` with who and why,
//! and the thing stays in force.
//!
//! The list is never complete, and says so. The read log knows items, not
//! comments (a reader of one comment looks like a reader of its item), and
//! does not log a re-read at an unchanged version, so readers are missed.

use crate::core::{Core, first_unseen};
// needs lane 8B: the mention index
use crate::mentions::Mentions;
use crate::result::write_refused;
use crate::wake_pack::PackCx;
use flynnos_items::ids::{display, make_id};
use flynnos_items::journal_blob::JournalBlob;
use flynnos_items::model::{Comment, JournalRec, View, id_of_ref};
use flynnos_tron::Principal;
use rmcp::model::CallToolResult;
use serde_json::{Map, Value, json};
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};

/// The link type that withdraws the item it points at.
const CORRECTS: &str = "corrects";
/// Withdrawals looked at (newest first), and listed; rows listed of each sort.
const LOOKED: usize = 20;
const LISTED: usize = 5;
const ROWS: usize = 8;
/// What every list says of itself.
const NOTE: &str = "may be incomplete";
/// What a dispute is called, and the most of its reason that is shown.
const STANDS: &str = "questioned by an agent, still stands";
const WHY_CHARS: usize = 200;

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
    /// ledger seq of the take-back, and who wrote it and why
    agent: String,
    session: String,
    why: String,
}

/// Written by him: as the owner, or signed in on the Portal. Every other
/// writer is not him.
fn by_him(blob: &JournalBlob) -> bool {
    match blob.str("role").as_deref() {
        Some("owner") => true,
        Some("human") => blob.str("channel").as_deref() == Some("web"),
        _ => false,
    }
}

/// Is comment `c` his words: written by him, or kept as what he said (a
/// receipt with `said`, or the older `Flynn <date>: "..."` habit).
fn his_words(v: &View, c: &Comment) -> bool {
    let Some(j) = v.journal.get(&c.meta.rc) else {
        return c.body.starts_with("Flynn 2");
    };
    let all = v.comments.values().flatten();
    let first = all.filter(|x| x.meta.rc == c.meta.rc).map(|x| x.no).min();
    let at = c.no - first.unwrap_or(c.no);
    let said = j.blob.at("said");
    let said = said.as_array();
    by_him(&j.blob)
        || said.is_some_and(|l| l.iter().any(|e| e["at"].as_u64() == Some(at)))
        || c.body.starts_with("Flynn 2")
}

/// Is the item his: a live or confirmed rule, a decided decision, something
/// he answered, or something he wrote.
fn his_item(v: &View, id: u64) -> bool {
    let Some(it) = v.items.get(&id) else {
        return false;
    };
    let field = |k: &str| it.fields.get(k).and_then(Value::as_str);
    let binding = match it.kind.as_str() {
        "rule" | "instruction" | "procedure" => {
            matches!(field("state"), Some("live" | "confirmed"))
        }
        "decision" => field("status") == Some("decided"),
        "legacy_decision" => true,
        _ => false,
    };
    binding
        || it.fields.contains_key("answer")
        || v.journal
            .get(&it.created.rc)
            .is_some_and(|j| by_him(&j.blob))
}

/// Is `what` (`cm-7`, `rc-7` or an item) something only he can withdraw?
fn only_his(v: &View, what: &str) -> bool {
    let comment = |n: u64| v.comments.values().flatten().find(|c| c.no == n);
    match what.split_once('-') {
        Some(("cm", n)) => n
            .parse()
            .ok()
            .and_then(comment)
            .is_some_and(|c| his_words(v, c)),
        Some(("rc", n)) => n.parse::<u64>().ok().is_some_and(|n| {
            v.journal.get(&n).is_some_and(|j| {
                by_him(&j.blob) || j.blob.has("said") || j.touched.keys().any(|i| his_item(v, *i))
            })
        }),
        Some((prefix, n)) => n
            .parse()
            .ok()
            .and_then(|n| make_id(prefix, n))
            .is_some_and(|i| his_item(v, i)),
        None => false,
    }
}

/// The write holding ledger seq `seq`.
fn write_at(v: &View, seq: u64) -> Option<&JournalRec> {
    v.journal
        .values()
        .find(|j| j.first_seq <= seq && seq < j.first_seq + u64::from(j.count))
}

/// Does `what` stay in force although the write at `by_seq` takes it back
/// (a `reverses` receipt, or a `corrects` or `supersedes` link)? For every
/// reader that would otherwise call it withdrawn.
pub(crate) fn stands(v: &View, what: &str, by_seq: u64) -> bool {
    only_his(v, what) && !write_at(v, by_seq).is_some_and(|j| by_him(&j.blob))
}

fn withdrawn(v: &View) -> Vec<Withdrawn> {
    let comment = |n: u64| v.comments.values().flatten().find(|c| c.no == n);
    let mut out = Vec::new();
    for j in v.journal.values() {
        let reverses = j.blob.str("reverses");
        let Some(what) = reverses.as_deref() else {
            continue;
        };
        let note = v.comments.values().flatten().find(|c| c.meta.rc == j.no);
        let by = note.map_or_else(|| format!("rc-{}", j.no), |c| format!("cm-{}", c.no));
        let why = note.map(|c| c.body.as_str());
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
            agent: j.meta.agent.clone(),
            session: j.meta.session.clone(),
            why: reason(why),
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
            agent: l.by.clone(),
            session: l.session.clone(),
            why: reason(l.note.as_deref()),
        });
    }
    out.sort_by_key(|w| std::cmp::Reverse(w.gone));
    out
}

/// The reason given, cut with a mark when long.
fn reason(text: Option<&str>) -> String {
    let Some(text) = text else {
        return "no reason given".into();
    };
    match text.char_indices().nth(WHY_CHARS) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_owned(),
    }
}

/// Which writes of a session count: seqs from `lo` to before `end`, after
/// being shown `shown` (`None`: the session said it).
#[derive(Clone, Copy)]
struct Span {
    lo: u64,
    end: u64,
    shown: Option<u64>,
}

/// The sessions that wrote an item, and why it is listed.
#[derive(Default)]
struct Written {
    why: String,
    sessions: BTreeSet<String>,
}

/// The items written by sessions that may have had the wrong fact when they
/// wrote. `seen`: the marker the read log has for a session and an item.
///
/// The read log keeps one marker per item: it cannot tell a reader of one
/// comment from a reader of the item, a session that read the item again
/// after the withdrawal drops out, and a re-read at an unchanged version is
/// not logged at all.
// needs lane 8C: `rl` on a receipt says what its session had seen by then
fn written_after(
    v: &View,
    w: &Withdrawn,
    seen: &dyn Fn(&str, u64) -> Option<u64>,
    noted: &BTreeMap<u64, Vec<u64>>,
) -> BTreeMap<u64, Written> {
    let mut spans: BTreeMap<&str, Option<Span>> = BTreeMap::new();
    let mut out: BTreeMap<u64, Written> = BTreeMap::new();
    for j in v.journal.values().filter(|j| !w.skip.contains(&j.no)) {
        let sid = j.meta.session.as_str();
        let span = *spans.entry(sid).or_insert_with(|| {
            // whoever said it had it, until it was withdrawn
            if w.said_by.as_deref() == Some(sid) {
                return Some(Span {
                    lo: first_unseen(w.said),
                    end: w.gone,
                    shown: None,
                });
            }
            w.on.iter()
                .filter_map(|i| Some((seen(sid, *i)?, *i)))
                .filter(|(m, _)| *m >= w.said && *m < w.gone)
                .min()
                .map(|(m, i)| Span {
                    lo: first_unseen(m),
                    end: u64::MAX,
                    shown: Some(i),
                })
        });
        let Some(span) = span.filter(|s| j.first_seq >= s.lo && j.first_seq < s.end) else {
            continue;
        };
        let why = match span.shown {
            None => format!("wrote after saying {}", w.what),
            // a withdrawn item is itself what was shown
            Some(i) if display(i) == w.what => format!("wrote after being shown {}", w.what),
            Some(i) => format!(
                "wrote after being shown {}; may not have seen {}",
                display(i),
                w.what
            ),
        };
        let commented = noted.get(&j.no).into_iter().flatten().copied();
        for i in j.touched.keys().copied().chain(commented) {
            let row = out.entry(i).or_default();
            // a reader's doubt outranks the author's own writes
            if row.why.is_empty() || span.shown.is_some() {
                row.why.clone_from(&why);
            }
            row.sessions.insert(sid.to_owned());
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
    let (mut real, mut disputed, mut more_disputed) = (Vec::new(), Vec::new(), 0);
    for w in withdrawn(v) {
        let him = write_at(v, w.gone).is_some_and(|j| by_him(&j.blob));
        if him || !only_his(v, &w.what) {
            real.push((w, him));
        } else if w.on.iter().chain(&w.corrector).any(|i| holds(*i)) {
            if disputed.len() == LISTED {
                more_disputed += 1;
                continue;
            }
            disputed.push(json!({"disputed": w.what, "how": STANDS, "by": w.by,
                "who": w.agent, "session": w.session, "why": w.why}));
        }
    }
    // those on the reader's own items first, then his, then the newest
    real.sort_by_key(|(w, him)| (!w.on.iter().any(|i| holds(*i)), !*him));
    let mut noted: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
    for (i, l) in &v.comments {
        for c in l {
            noted.entry(c.meta.rc).or_default().push(*i);
        }
    }
    let (total, mut checked) = (real.len(), 0);
    let mut out = Vec::new();
    for (w, _) in real.into_iter().take(LOOKED) {
        checked += 1;
        let listed = |i: u64| {
            holds(i) && Some(i) != w.corrector && !v.items.get(&i).is_some_and(|it| it.voided)
        };
        let mut recorded: BTreeMap<u64, Value> = BTreeMap::new();
        let mut guess: BTreeMap<u64, Value> = BTreeMap::new();
        for (i, got) in written_after(v, &w, seen, &noted) {
            if listed(i) {
                recorded.insert(
                    i,
                    json!({"item": display(i), "why": got.why, "sessions": got.sessions}),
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
    let not_checked = total - checked;
    if out.is_empty() && disputed.is_empty() && not_checked == 0 {
        return None;
    }
    let mut got = Map::new();
    got.insert("note".into(), json!(NOTE));
    got.insert("list".into(), Value::Array(out));
    if !disputed.is_empty() {
        got.insert("disputed".into(), Value::Array(disputed));
    }
    if more_disputed > 0 {
        got.insert("disputed_more".into(), json!(more_disputed));
    }
    if not_checked > 0 {
        got.insert("not_checked".into(), json!(not_checked));
    }
    Some(Value::Object(got))
}

/// The principal of a `comment` call, with the comment or receipt it takes
/// back (`reverses`), on the receipt and in the request hash. A call without
/// it is exactly what it was.
pub(crate) fn dress<S: disc::Store>(
    core: &Core<S>,
    args: &Value,
    who: Principal,
) -> Result<Principal, Box<CallToolResult>>
where
    S::Error: std::fmt::Debug,
{
    let Some(v) = args.get("reverses") else {
        return Ok(who);
    };
    let refused = |code: &'static str, msg: String| {
        Box::new(write_refused(
            "comment",
            code,
            msg,
            json!({}),
            json!({"argument": "/reverses"}),
        ))
    };
    let target = v.as_str().and_then(|s| {
        let (kind, n) = s.split_once('-')?;
        let digits = !n.starts_with('0') && n.bytes().all(|b| b.is_ascii_digit());
        let n = n.parse::<u64>().ok().filter(|_| digits)?;
        matches!(kind, "cm" | "rc").then_some((s, kind, n))
    });
    let Some((s, kind, n)) = target else {
        return Err(refused(
            "invalid_argument",
            "reverses names a comment (cm-7) or a receipt (rc-7)".into(),
        ));
    };
    let there = core.store.read(|v, _| match kind {
        "cm" => v.comments.values().flatten().any(|c| c.no == n),
        _ => v.journal.contains_key(&n),
    });
    if !there {
        return Err(refused("not_found", format!("no {s} to reverse")));
    }
    Ok(who.with_asked("reverses", json!(s)))
}

/// The impact list for the reader of a wake pack: what to check, cut to the
/// reader's scope, as `{"note":"may be incomplete","list":[..]}`. `None`:
/// nothing found, which is not proof that nothing was reached.
///
/// Called inside `store.read`: it reads `cx.v` and the sextant only.
pub(crate) fn reached<S: disc::Store>(core: &Core<S>, cx: &PackCx<'_>) -> Option<Value>
where
    S::Error: std::fmt::Debug,
{
    let sx = core.sextant.as_ref()?;
    // built once, and only if something was withdrawn
    let index = OnceCell::new();
    reach(
        cx.v,
        &|i| cx.scope.holds(i),
        &|sid, i| sx.shown_item(sid, i).map(|s| s.m),
        // needs lane 8B: the mention index, hits labelled guesses by `reach`
        &|what| {
            index
                .get_or_init(|| Mentions::build(cx.v))
                .naming(cx.v, what)
                .ids
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use flynnos_items::model::{ItemState, Meta, ref_of_id};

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
                blob: blob.into(),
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
            json!({"note":"may be incomplete","list":[{"withdrawn":"cm-1","by":"cm-2","recorded":[
                {"item":"FT-2","why":"wrote after being shown FT-1; may not have seen cm-1",
                 "sessions":["reader"]}]}]})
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
        let row = &got["list"][0];
        assert_eq!(row["recorded"].as_array().unwrap().len(), 1, "{got}");
        assert_eq!(
            row["guess"],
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
            json!({"note":"may be incomplete","list":[{"withdrawn":"FT-1","by":"FT-9","recorded":[
                {"item":"FT-2","why":"links to FT-1: references"}]}]})
        );
    }

    fn item(v: &mut View, n: u64, kind: &str, fields: Value) {
        let Value::Object(fields) = fields else {
            panic!("fields are an object")
        };
        v.items.insert(
            id(n),
            ItemState {
                id: id(n),
                kind: kind.into(),
                fields,
                parent: None,
                links: Vec::new(),
                closed: None,
                voided: false,
                version: 1,
                created: meta(0, "author"),
                updated: meta(0, "author"),
                history: Vec::new(),
            },
        );
    }

    fn all(v: &View) -> Value {
        reach(v, &|_| true, &seen, &|_| Vec::new()).unwrap()
    }

    #[test]
    fn regression_8d_an_agent_cannot_show_his_answer_as_withdrawn() {
        let mut v = ledger();
        v.journal.get_mut(&1).unwrap().blob = json!({"said": [{"at": 0}]}).into();
        let got = all(&v);
        assert_eq!(got["list"], json!([]), "{got}");
        let row = &got["disputed"][0];
        assert_eq!(row["how"], STANDS, "{got}");
        assert_eq!(
            (&row["disputed"], &row["session"]),
            (&json!("cm-1"), &json!("author"))
        );
        assert_eq!(row["why"], "the pump is on the north wall", "{got}");
        assert!(stands(&v, "cm-1", 50));
        // his own take-back does withdraw it
        v.journal.get_mut(&5).unwrap().blob =
            json!({"reverses": "cm-1", "role": "human", "channel": "web"}).into();
        assert!(!stands(&v, "cm-1", 50));
        let got = all(&v);
        assert_eq!(got["list"][0]["withdrawn"], "cm-1", "{got}");
        assert!(got.get("disputed").is_none(), "{got}");
    }

    #[test]
    fn regression_8d_an_agent_cannot_show_a_live_rule_as_withdrawn() {
        let mut v = View::default();
        item(&mut v, 1, "rule", json!({"state": "live"}));
        assert!(v.links.add(flynnos_links::LinkRecord {
            no: 1,
            from: ref_of_id(id(9)).unwrap(),
            ty: CORRECTS.into(),
            to: ref_of_id(id(1)).unwrap(),
            note: Some("it is out of date".into()),
            anchor: None,
            meta: None,
            by: "a".into(),
            session: "author".into(),
            at: 0,
            seq: 10,
            removed: None,
            unverified: false,
        }));
        let got = all(&v);
        assert_eq!(got["list"], json!([]), "{got}");
        assert_eq!(
            got["disputed"],
            json!([{"disputed":"FT-1","how":STANDS,"by":"FT-9","who":"a",
                    "session":"author","why":"it is out of date"}])
        );
    }

    #[test]
    fn regression_8d_other_withdrawals_never_hide_one_in_scope_and_are_counted() {
        let mut v = ledger();
        // newer ones elsewhere, more than are looked at
        for n in 0..LOOKED as u64 + 3 {
            let (said, gone) = (100 + 2 * n, 101 + 2 * n);
            write(&mut v, said, "someone", &[], json!({}));
            comment(&mut v, 100 + n, said, "someone", 50);
            write(
                &mut v,
                gone,
                "someone",
                &[],
                json!({"reverses": format!("cm-{}", 100 + n)}),
            );
        }
        let got = reach(&v, &|i| i == id(1) || i == id(2), &seen, &|_| Vec::new()).unwrap();
        assert_eq!(got["list"][0]["withdrawn"], "cm-1", "{got}");
        assert_eq!(got["not_checked"], json!(4), "{got}");
    }
}
