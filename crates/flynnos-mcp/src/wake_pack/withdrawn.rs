//! The pack's `withdrawn` part (lane 2D): statements in the session's scope
//! that no longer stand. On a first wake (no earlier look) it lists every one
//! in scope, however old. Three sources feed one list of rows:
//!
//! - [`linked`]: something in scope was superseded or corrected by another item;
//! - [`dropped`]: a decision or rule in scope was withdrawn, rejected or
//!   retired;
//! - [`read_log`]: a statement the session read has changed since (the
//!   sextant's retractions).
//!
//! Lane 8D adds `reached`, the work done on a withdrawn statement, at the seam
//! in [`part`]. A safety row is never cut. Rows over the cap are counted in
//! `more`, and `more_read` is the call that reads them.
//!
//! Runs inside `store.read`, whose lock is not re-entrant: it reads `cx.v` and
//! the sextant only.

use super::PackCx;
use super::since::{age, safety_rule, who_of};
use crate::core::{Core, first_unseen, vtok};
use flynnos_items::ids;
use flynnos_items::model::{Event, HistEntry, ItemState, id_of_ref};
use flynnos_links::Ref;
use flynnos_sextant::retract::{self, classify};
use flynnos_sextant::{RClass, Retraction};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// Rows that are not safety ones; the rest are a count.
const ROWS: usize = 10;

/// Link types whose source withdraws its target, with the word for it.
// needs lane 8A: the `corrects` link type; until then none is recorded
const LINKS: [(&str, &str); 2] = [("corrects", "corrected"), ("supersedes", "superseded")];

/// One withdrawn statement. `key` is what it is about: one row per key.
struct Row {
    key: u64,
    safety: bool,
    seq: u64,
    fields: Map<String, Value>,
}

/// The rows by key: a later source adds what an earlier one did not say.
#[derive(Default)]
struct Rows(BTreeMap<u64, Row>);

impl Rows {
    fn add(&mut self, row: Row) {
        match self.0.get_mut(&row.key) {
            Some(have) => {
                have.safety |= row.safety;
                have.seq = have.seq.max(row.seq);
                for (k, v) in row.fields {
                    have.fields.entry(k).or_insert(v);
                }
            }
            None => {
                self.0.insert(row.key, row);
            }
        }
    }
}

/// A row about one item, as it stands now.
fn about(cx: &PackCx<'_>, it: &ItemState, how: &str, h: &HistEntry) -> Row {
    let mut fields = Map::new();
    fields.insert("id".into(), json!(ids::display(it.id)));
    fields.insert("v".into(), json!(vtok(it.version)));
    fields.insert("how".into(), json!(how));
    fields.insert("age_s".into(), json!(age(cx.now, h.meta.t)));
    Row {
        key: it.id,
        safety: classify(it) == RClass::Safety,
        seq: h.seq,
        fields,
    }
}

/// Items in scope that another item now supersedes or corrects.
fn linked(cx: &PackCx<'_>, inside: &BTreeSet<u64>, lo: u64, rows: &mut Rows) {
    for id in inside {
        let Some(target) = cx.v.items.get(id) else {
            continue;
        };
        for (ty, how) in LINKS {
            for (got, from) in cx.v.inbound.get(id).into_iter().flatten() {
                if got != ty {
                    continue;
                }
                let added = cx.v.items.get(from).and_then(|f| {
                    f.history.iter().rev().find(|h| match &h.ev {
                        // parsed, not compared as text: a record says `F-1`
                        // where the id shows as `F-001`
                        Event::LinkAdded { link } => {
                            link.ty == ty
                                && Ref::parse(&link.to).ok().and_then(|r| id_of_ref(&r))
                                    == Some(*id)
                        }
                        Event::Created { links, .. } => {
                            links.iter().any(|l| l.ty == ty && l.to == *id)
                        }
                        _ => false,
                    })
                });
                let Some(h) = added.filter(|h| h.seq >= lo && h.meta.session != cx.session.id)
                else {
                    continue;
                };
                // an agent's take-back of what is his only disputes it (8D)
                let stands = crate::impact::stands(cx.v, &ids::display(*id), h.seq);
                let mut row = about(cx, target, if stands { "disputed" } else { how }, h);
                if stands {
                    row.fields.insert("in_force".into(), json!(true));
                }
                row.fields.insert("by".into(), json!(ids::display(*from)));
                rows.add(row);
            }
        }
    }
}

/// The word a change of this item's status or state withdraws it with.
fn end_word(kind: &str, ev: &Event) -> Option<&'static str> {
    if !matches!(
        kind,
        "decision" | "legacy_decision" | "rule" | "instruction" | "procedure"
    ) {
        return None;
    }
    let Event::Patched { set, .. } = ev else {
        return None;
    };
    let now = set.get("status").or_else(|| set.get("state"))?.as_str()?;
    ["withdrawn", "rejected", "retired"]
        .into_iter()
        .find(|w| *w == now)
}

/// Whether the item still stands withdrawn with that word: one taken back to
/// live since is not listed.
fn still(it: &ItemState, word: &str) -> bool {
    ["status", "state"]
        .iter()
        .any(|f| it.fields.get(*f).and_then(Value::as_str) == Some(word))
}

/// Statements in scope (and, since an earlier look, safety rules anywhere)
/// that someone ended.
fn dropped(cx: &PackCx<'_>, inside: &BTreeSet<u64>, lo: u64, rows: &mut Rows) {
    let since_start = cx.since.is_none();
    for (id, it) in &cx.v.items {
        if !inside.contains(id) && !safety_rule(it) {
            continue;
        }
        // a first wake also asks only about the job, not about every rule
        // ever retired
        if since_start && !inside.contains(id) {
            continue;
        }
        let ended = it
            .history
            .iter()
            .rev()
            .take_while(|h| h.seq >= lo)
            .find_map(|h| Some((h, end_word(&it.kind, &h.ev)?)));
        if let Some((h, how)) =
            ended.filter(|(h, how)| h.meta.session != cx.session.id && still(it, how))
        {
            let mut row = about(cx, it, how, h);
            row.fields.insert("by".into(), json!(who_of(&h.meta)));
            rows.add(row);
        }
    }
}

/// Statements the session read that have changed since: what it was sent and
/// has not acknowledged, then what has changed and was not sent yet. The `ref`
/// is what `reconcile.ack` takes.
fn read_log<S: disc::Store>(core: &Core<S>, cx: &PackCx<'_>, rows: &mut Rows)
where
    S::Error: std::fmt::Debug,
{
    let Some(sx) = core.sextant.as_ref() else {
        return;
    };
    let sid = cx.session.id.as_str();
    let mut all: Vec<Retraction> = sx.open_retractions(sid);
    all.extend(retract::compute(sid, &sx.shown(sid), cx.v).retractions);
    for r in all {
        if r.class == RClass::Informational {
            continue;
        }
        let Some(it) = cx.v.items.get(&r.item) else {
            continue;
        };
        let t = it
            .history
            .iter()
            .rev()
            .find(|h| h.seq == r.seq)
            .map_or(it.updated.t, |h| h.meta.t);
        let mut fields = Map::new();
        fields.insert("id".into(), json!(ids::display(r.item)));
        fields.insert("v".into(), json!(vtok(r.now_v)));
        fields.insert("how".into(), json!("changed since you read it"));
        fields.insert("ref".into(), json!(r.id));
        fields.insert("was".into(), json!(r.was));
        fields.insert("is".into(), json!(r.is));
        fields.insert("by".into(), json!(r.by));
        fields.insert("age_s".into(), json!(age(cx.now, t)));
        rows.add(Row {
            key: r.item,
            safety: r.class == RClass::Safety,
            seq: r.seq,
            fields,
        });
    }
}

/// The most ids one `get` takes.
const GET_IDS: usize = 50;

/// The `get` calls that read `ids`. Text, not a list, so that nothing which
/// trims the pack's lists can drop an id out of it.
fn reads(ids: &[String]) -> String {
    ids.chunks(GET_IDS)
        .map(|c| format!("get {}", json!({"ids": c, "view": "work"})))
        .collect::<Vec<_>>()
        .join(" then ")
}

/// Safety rows first and all of them, then the newest others, and the ids of
/// the rest.
fn cut(rows: Rows) -> (Vec<Value>, Vec<String>) {
    let mut sorted: Vec<Row> = rows.0.into_values().collect();
    sorted.sort_by_key(|r| (!r.safety, std::cmp::Reverse(r.seq), r.key));
    let mut shown = Vec::new();
    let (mut plain, mut more) = (0usize, Vec::new());
    for mut r in sorted {
        if r.safety {
            r.fields.insert("safety".into(), json!(true));
        } else if plain == ROWS {
            more.push(ids::display(r.key));
            continue;
        } else {
            plain += 1;
        }
        shown.push(Value::Object(r.fields));
    }
    (shown, more)
}

pub(crate) fn part<S: disc::Store>(core: &Core<S>, cx: &PackCx<'_>) -> Option<Value>
where
    S::Error: std::fmt::Debug,
{
    let mut inside: BTreeSet<u64> = cx.scope.items.clone();
    inside.extend(cx.scope.work);
    inside.extend(cx.scope.ticket);
    let mut rows = Rows::default();
    // no earlier look: from the start, so a new session is told too
    let lo = cx.since.map_or(0, first_unseen);
    linked(cx, &inside, lo, &mut rows);
    dropped(cx, &inside, lo, &mut rows);
    read_log(core, cx, &mut rows);
    let reached: Option<Value> = crate::impact::reached(core, cx);
    let (shown, more) = cut(rows);
    let mut out = Map::new();
    if !shown.is_empty() {
        out.insert("rows".into(), Value::Array(shown));
    }
    if !more.is_empty() {
        out.insert("more".into(), json!(more.len()));
        out.insert("more_read".into(), json!(reads(&more)));
    }
    if let Some(reached) = reached {
        out.insert("reached".into(), reached);
    }
    (!out.is_empty()).then_some(Value::Object(out))
}

#[cfg(test)]
mod tests {
    use super::super::since::tests::{call, core, marker, num, session, with_cx, write};
    use super::*;

    #[test]
    fn a_superseded_and_a_withdrawn_statement_in_scope_are_listed_once_each() {
        let core = core();
        let made = write(
            &core,
            "desk-a",
            json!([
                {"op":"create","kind":"decision","fields":{"title":"Paint it red"}},
                {"op":"create","kind":"decision","fields":{"title":"Paint it blue"}},
                {"op":"create","kind":"decision","fields":{"title":"Buy a ladder"}}
            ]),
            "k-wd-seed-0001",
        );
        let s = session(&core);
        let from = marker(&core);
        write(
            &core,
            "helper",
            json!([{"op":"link","from":made[1],"type":"supersedes","to":made[0]}]),
            "k-wd-link-0001",
        );
        write(
            &core,
            "helper",
            json!([{"op":"update","id":made[2],"expected_version":"v:1",
                    "set":{"status":"withdrawn"}}]),
            "k-wd-upd-0001",
        );
        let scope = [made[0].as_str(), made[2].as_str()];
        let got = with_cx(&core, &s, &scope, Some(from), |cx| part(&core, cx)).expect("withdrawn");
        let rows = got["rows"].as_array().expect("rows");
        assert_eq!(rows.len(), 2, "{got}");
        let row = |id: &str| rows.iter().find(|r| r["id"] == id).expect("its row");
        assert_eq!(row(&made[0])["how"], "superseded", "{got}");
        assert_eq!(row(&made[0])["by"], made[1].as_str(), "{got}");
        assert_eq!(row(&made[2])["how"], "withdrawn", "{got}");
        for r in rows {
            assert!(r["v"].is_string() && r["age_s"].is_i64(), "{got}");
        }
        // out of scope, neither is this session's business
        assert_eq!(
            with_cx(&core, &s, &[], Some(from), |cx| part(&core, cx)),
            None
        );
    }

    #[test]
    fn regression_ft1913_a_first_wake_lists_superseded_decisions_of_its_job() {
        let core = core();
        let made = write(
            &core,
            "desk-a",
            json!([
                {"op":"create","kind":"decision","fields":{"title":"Paint it red"}},
                {"op":"create","kind":"decision","fields":{"title":"Paint it blue"}}
            ]),
            "k-wd-seed-0003",
        );
        write(
            &core,
            "helper",
            json!([{"op":"link","from":made[1],"type":"supersedes","to":made[0]}]),
            "k-wd-link-0003",
        );
        // the session is new: it has no earlier look and has read nothing
        let s = session(&core);
        let scope = [made[0].as_str()];
        let got = with_cx(&core, &s, &scope, None, |cx| part(&core, cx)).expect("withdrawn");
        let r = &got["rows"][0];
        assert_eq!(r["id"], made[0].as_str(), "{got}");
        assert_eq!(r["how"], "superseded", "{got}");
        assert_eq!(r["by"], made[1].as_str(), "{got}");
    }

    #[test]
    fn regression_ft1913_rows_over_the_cap_can_be_read_by_the_call_given() {
        let core = core();
        let new: Vec<Value> = (0..=ROWS + 2)
            .map(|n| {
                json!({"op":"create","kind":"decision",
                            "fields":{"title":format!("synthetic choice {n}")}})
            })
            .collect();
        let made = write(&core, "desk-a", json!(new), "k-wd-seed-0004");
        let (by, old) = made.split_last().expect("decisions");
        let links: Vec<Value> = old
            .iter()
            .map(|to| json!({"op":"link","from":by,"type":"supersedes","to":to}))
            .collect();
        write(&core, "helper", json!(links), "k-wd-link-0004");
        let s = session(&core);
        let scope: Vec<&str> = old.iter().map(String::as_str).collect();
        let got = with_cx(&core, &s, &scope, None, |cx| part(&core, cx)).expect("withdrawn");
        assert_eq!(got["rows"].as_array().unwrap().len(), ROWS, "{got}");
        assert_eq!(got["more"], 2, "{got}");

        let read = got["more_read"].as_str().expect("the call");
        let args: Value =
            serde_json::from_str(read.strip_prefix("get ").expect("a get")).expect("its args");
        let answer = call(&core, "desk-a", "get", args);
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        for list in [&got["rows"], &answer["items"]] {
            seen.extend(
                list.as_array()
                    .unwrap()
                    .iter()
                    .filter_map(|r| r["id"].as_str()),
            );
        }
        assert_eq!(seen, scope.iter().copied().collect(), "{got} {answer}");
    }

    #[test]
    fn a_decision_the_session_read_and_that_changed_carries_its_ack_ref() {
        let core = core();
        let made = write(
            &core,
            "desk-a",
            json!([{"op":"create","kind":"decision","fields":{"title":"Paint it red"}}]),
            "k-wd-seed-0002",
        );
        let s = session(&core);
        let sx = core.sextant.as_ref().expect("a sextant");
        sx.record_shown(&s.id, &[(num(&core, &made[0]), 1)], marker(&core));
        write(
            &core,
            "helper",
            json!([{"op":"update","id":made[0],"expected_version":"v:1",
                    "set":{"title":"Paint it green"}}]),
            "k-wd-upd-0002",
        );
        let got = with_cx(&core, &s, &[], None, |cx| part(&core, cx)).expect("withdrawn");
        let r = &got["rows"][0];
        assert_eq!(r["id"], made[0].as_str(), "{got}");
        assert!(r["ref"].as_str().unwrap().starts_with("r:"), "{got}");
        assert!(r["is"].as_str().unwrap().contains("green"), "{got}");
    }
}
