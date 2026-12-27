//! Checkpoints and open loops per project, for the Portal (stage 6, F-057.2).
//!
//! [`StoreLoops`] answers `GET /api/v1/loops` from the item store's read
//! model. Read only; it writes nothing.
//!
//! * Per project: the latest checkpoint (what was done, decided, what is next,
//!   what is blocked, who wrote it and when) and the open loops, oldest first,
//!   each with its age and who owes it. Checkpoints are append-only, so the
//!   latest is the newest one written. Handoffs are not checkpoints and are
//!   not shown.
//! * A loop belongs to the project its `item` points at (the project itself,
//!   or a stage or step under it, or what [`crate::filing`] says of that
//!   item). A loop with no such item belongs to the project of the newest
//!   checkpoint that lists it. A checkpoint that names no project is filed by
//!   [`crate::filing`] (FT-1677). Anything else goes in the no-project bucket.
//! * Text goes through [`plain_str`]: a field its kind marks sensitive is
//!   dropped, never clipped or masked. Person records are never read, and a
//!   loop about a person is left out whole (RL-53; the same rule as the
//!   browser index, [`HIDDEN_KINDS`]).
//! * Ages are the real time since the record was written (RL-16). A loop with
//!   an unreadable time is not given an invented one.

use crate::filing::Filing;
use crate::portal_find::{HIDDEN_KINDS, clip, plain_str};
use flynnos_items::ids::{display, make_id, split_id};
use flynnos_items::model::{ItemState, View};
use flynnos_items::schema::{KindSpec, Schema, is_sensitive};
use flynnos_items::store::ItemReader;
use flynnos_portal_api::LoopsSource;
use flynnos_records::kinds::{CHECKPOINT, OPEN_LOOP};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const PROJECT_KIND: &str = "project";
const PROJECT_PREFIX: &str = "PJ";
/// The most projects, loops per project, list lines and text lengths shown.
const MAX_PROJECTS: usize = 40;
const MAX_LOOPS: usize = 20;
const MAX_LINES: usize = 20;
const MAX_LINE: usize = 200;
const MAX_TEXT: usize = 300;
const MAX_NAME: usize = 120;
/// Steps up from a loop's item to find its project (step, stage, project).
const MAX_HOPS: usize = 4;

/// The loops and checkpoints over the store.
pub struct StoreLoops<S: disc::Store>
where
    S::Error: std::fmt::Debug,
{
    reader: ItemReader<S>,
}

impl<S: disc::Store> StoreLoops<S>
where
    S::Error: std::fmt::Debug,
{
    pub fn new(reader: ItemReader<S>) -> Self {
        StoreLoops { reader }
    }
}

impl<S: disc::Store + Send + Sync + 'static> LoopsSource for StoreLoops<S>
where
    S::Error: std::fmt::Debug,
{
    fn view(&self) -> Value {
        let schema = self.reader.schema().clone();
        self.reader.read(|v, now| build(v, &*schema, now))
    }
}

/// `PJ-3` to the item id, or `None` for anything that is not a ref.
pub(crate) fn parse_ref(s: &str) -> Option<u64> {
    let (p, n) = s.trim().split_once('-')?;
    if p.is_empty() || n.is_empty() || n.len() > 12 || !n.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    make_id(p, n.parse().ok()?)
}

/// A live item that may be shown at all (not voided, not a hidden kind).
fn shown(v: &View, id: u64) -> Option<&ItemState> {
    v.items
        .get(&id)
        .filter(|it| !it.voided && !HIDDEN_KINDS.contains(&it.kind.as_str()))
}

/// The id a ref field holds, if the field is plain (not sensitive).
fn plain_ref(spec: &KindSpec, it: &ItemState, name: &str) -> Option<u64> {
    plain_str(spec, it, name).and_then(parse_ref)
}

/// A list of text lines the kind does not mark sensitive. Lines that name a
/// hidden kind's record (a person) are dropped.
fn plain_list(v: &View, spec: &KindSpec, it: &ItemState, name: &str) -> Vec<String> {
    if spec.field(name).is_some_and(|f| is_sensitive(&f.ty)) {
        return Vec::new();
    }
    let Some(Value::Array(a)) = it.fields.get(name) else {
        return Vec::new();
    };
    a.iter()
        .filter_map(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .filter(|s| !parse_ref(s).is_some_and(|id| hidden(v, id)) && !names_hidden(s))
        .take(MAX_LINES)
        .map(|s| clip(s, MAX_LINE))
        .collect()
}

/// The id prefixes of the kinds in [`HIDDEN_KINDS`] (person: PE, mark: MK).
const HIDDEN_PREFIXES: [&str; 2] = [
    flynnos_records::kinds::PERSON_PREFIX,
    flynnos_records::kinds::MARK_PREFIX,
];

/// Does `s` hold a ref token of a hidden kind anywhere (`PE-12`, at a word
/// boundary, any case)? Such text is dropped whole. A person named without
/// an id cannot be caught mechanically.
fn names_hidden(s: &str) -> bool {
    let up = s.to_ascii_uppercase();
    let b = up.as_bytes();
    HIDDEN_PREFIXES.iter().any(|p| {
        let pat = format!("{p}-");
        up.match_indices(&pat).any(|(i, _)| {
            let before = i == 0 || !b[i - 1].is_ascii_alphanumeric();
            before && b.get(i + pat.len()).is_some_and(u8::is_ascii_digit)
        })
    })
}

/// Plain text of a field with a hidden-kind ref token in it dropped.
fn clean_str<'a>(spec: &KindSpec, it: &'a ItemState, name: &str) -> Option<&'a str> {
    plain_str(spec, it, name).filter(|s| !names_hidden(s))
}

/// Is `id` a record of a kind that is never shown?
fn hidden(v: &View, id: u64) -> bool {
    v.items
        .get(&id)
        .is_some_and(|it| HIDDEN_KINDS.contains(&it.kind.as_str()))
}

/// The live project that `id` is, or sits under (step, stage, project).
pub(crate) fn project_of(v: &View, id: u64) -> Option<u64> {
    let mut cur = id;
    for _ in 0..MAX_HOPS {
        let it = v.items.get(&cur)?;
        if it.voided {
            return None;
        }
        if split_id(cur).is_some_and(|(p, _)| p == PROJECT_PREFIX) {
            return (it.kind == PROJECT_KIND).then_some(cur);
        }
        cur = it.parent?;
    }
    None
}

fn checkpoint_json(v: &View, spec: &KindSpec, n: u64, it: &ItemState, count: usize) -> Value {
    json!({
        "id": display(n),
        "summary": clean_str(spec, it, "summary").map(|s| clip(s, MAX_TEXT)),
        "done": plain_list(v, spec, it, "done"),
        "decided": plain_list(v, spec, it, "decided"),
        "next": plain_list(v, spec, it, "next"),
        "blocked": plain_list(v, spec, it, "blocked"),
        "by": it.created.agent,
        "by_kind": plain_str(spec, it, "by_kind").map(|s| clip(s, 20)),
        "at_ms": it.created.t,
        "count": count,
    })
}

/// One open loop as a row, or `None` when it must not be shown.
fn loop_json(v: &View, spec: &KindSpec, n: u64, it: &ItemState, now: i64) -> Option<Value> {
    let item = plain_ref(spec, it, "item");
    // a loop about a person is not shown at all (RL-53); nor is one whose
    // item is set but cannot be read (a sensitive field may hold a person)
    if item.is_some_and(|id| hidden(v, id)) {
        return None;
    }
    let unreadable = spec.field("item").is_some_and(|f| is_sensitive(&f.ty))
        && it
            .fields
            .get("item")
            .is_some_and(|x| !x.is_null() && x.as_str() != Some(""));
    if unreadable {
        return None;
    }
    // a loop whose own words carry a person's id is left out whole too
    if names_hidden(plain_str(spec, it, "text").unwrap_or(""))
        || names_hidden(plain_str(spec, it, "owes").unwrap_or(""))
    {
        return None;
    }
    let item = item.filter(|id| shown(v, *id).is_some());
    Some(json!({
        "id": display(n),
        "text": clean_str(spec, it, "text").map(|s| clip(s, MAX_TEXT)),
        "owes": clean_str(spec, it, "owes").map(|s| clip(s, 80)),
        "item": item.map(display),
        "opened_ms": it.created.t,
        "age_ms": (now - it.created.t).max(0),
    }))
}

/// The answer for the whole store.
pub fn build(v: &View, schema: &dyn Schema, now: i64) -> Value {
    // latest checkpoint per project (None: no project), and how many
    let mut latest: BTreeMap<Option<u64>, (i64, u64)> = BTreeMap::new();
    let mut counts: BTreeMap<Option<u64>, usize> = BTreeMap::new();
    // loop id -> the project of the newest checkpoint that lists it
    let mut listed: BTreeMap<u64, (i64, u64, u64)> = BTreeMap::new();
    let filing = Filing::reading(v, schema);
    if let Some(spec) = schema.kind(CHECKPOINT) {
        for (n, it) in &v.items {
            if it.kind != CHECKPOINT || it.voided {
                continue;
            }
            // one that names a project keeps it, readable or not
            let project = if it.fields.get("project").is_some_and(|p| !p.is_null()) {
                plain_ref(spec, it, "project").and_then(|p| project_of(v, p))
            } else {
                filing.checkpoint(it)
            }
            .filter(|p| shown(v, *p).is_some());
            *counts.entry(project).or_default() += 1;
            let e = latest.entry(project).or_insert((i64::MIN, 0));
            if (it.created.t, *n) > *e {
                *e = (it.created.t, *n);
            }
            if let Some(p) = project {
                for l in plain_list(v, spec, it, "loops")
                    .iter()
                    .filter_map(|s| parse_ref(s))
                {
                    let e = listed.entry(l).or_insert((i64::MIN, 0, p));
                    if (it.created.t, *n) >= (e.0, e.1) {
                        *e = (it.created.t, *n, p);
                    }
                }
            }
        }
    }
    // open loops, oldest first, by project
    let mut by_project: BTreeMap<Option<u64>, Vec<(i64, u64, Value)>> = BTreeMap::new();
    let mut loops_total = 0usize;
    if let Some(spec) = schema.kind(OPEN_LOOP) {
        for (n, it) in &v.items {
            if it.kind != OPEN_LOOP || it.voided || it.closed.is_some() {
                continue;
            }
            if it
                .fields
                .get("state")
                .and_then(Value::as_str)
                .is_some_and(|s| s != "open")
            {
                continue;
            }
            let Some(row) = loop_json(v, spec, *n, it, now) else {
                continue;
            };
            let project = plain_ref(spec, it, "item")
                .and_then(|i| filing.item(i))
                .or_else(|| listed.get(n).map(|(_, _, p)| *p))
                .filter(|p| shown(v, *p).is_some());
            loops_total += 1;
            by_project
                .entry(project)
                .or_default()
                .push((it.created.t, *n, row));
        }
    }
    for rows in by_project.values_mut() {
        rows.sort_by_key(|(t, n, _)| (*t, *n));
    }
    let loops_of = |key: Option<u64>, rows: &mut BTreeMap<Option<u64>, Vec<(i64, u64, Value)>>| {
        let all = rows.remove(&key).unwrap_or_default();
        let total = all.len();
        let shown: Vec<Value> = all.into_iter().take(MAX_LOOPS).map(|(_, _, j)| j).collect();
        json!({"total": total, "more": total > shown.len(), "rows": shown})
    };
    let cp_of = |key: Option<u64>| -> Value {
        let (Some(spec), Some((_, n))) = (schema.kind(CHECKPOINT), latest.get(&key)) else {
            return Value::Null;
        };
        match v.items.get(n) {
            Some(it) => checkpoint_json(v, spec, *n, it, counts.get(&key).copied().unwrap_or(0)),
            None => Value::Null,
        }
    };
    // projects: newest checkpoint first, those without one after, by id
    let pspec = schema.kind(PROJECT_KIND);
    let mut projects: Vec<(Option<i64>, u64)> = v
        .items
        .iter()
        .filter(|(n, it)| {
            it.kind == PROJECT_KIND
                && !it.voided
                && split_id(**n).is_some_and(|(p, _)| p == PROJECT_PREFIX)
        })
        .map(|(n, _)| (latest.get(&Some(*n)).map(|(t, _)| *t), *n))
        .collect();
    projects.sort_by(|a, b| match (a.0, b.0) {
        (Some(x), Some(y)) => y.cmp(&x).then(a.1.cmp(&b.1)),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => a.1.cmp(&b.1),
    });
    let projects_total = projects.len();
    let rows: Vec<Value> = projects
        .into_iter()
        .take(MAX_PROJECTS)
        .map(|(_, n)| {
            let it = &v.items[&n];
            json!({
                "id": display(n),
                "name": pspec.and_then(|s| plain_str(s, it, "name")).map(|s| clip(s, MAX_NAME)),
                "status": pspec.and_then(|s| plain_str(s, it, "status")).map(|s| clip(s, 20)),
                "checkpoint": cp_of(Some(n)),
                "loops": loops_of(Some(n), &mut by_project),
            })
        })
        .collect();
    // loops of a project that did not make the cap still count in the total
    // but are not listed; the bucket below is only what has no project
    let none = json!({
        "checkpoint": cp_of(None),
        "loops": loops_of(None, &mut by_project),
    });
    // loops of projects past the cap: counted, not listed
    let loops_unlisted: usize = by_project.values().map(Vec::len).sum();
    let head = if v.any_entry { v.last_seq + 1 } else { 0 };
    json!({
        "now_ms": now,
        "head": head,
        "loops_total": loops_total,
        "loops_unlisted": loops_unlisted,
        "projects_total": projects_total,
        "projects": rows,
        "no_project": none,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use flynnos_items::model::{FieldMap, Meta};
    use flynnos_items::schema::{FieldSpec, FieldType, LinkType};

    struct S(Vec<KindSpec>);
    impl Schema for S {
        fn name(&self) -> &str {
            "loops-test/1"
        }
        fn kinds(&self) -> &[KindSpec] {
            &self.0
        }
        fn link_types(&self) -> &[LinkType] {
            &[]
        }
        fn summary_fields(&self) -> &[&str] {
            &[]
        }
    }

    fn text(max: usize) -> FieldType {
        FieldType::Text { max }
    }

    fn schema(sensitive_summary: bool, sensitive_owes: bool) -> S {
        let mut kinds = flynnos_records::kinds::kind_specs();
        for k in &mut kinds {
            for f in &mut k.fields {
                let hide = (k.name == CHECKPOINT && f.name == "summary" && sensitive_summary)
                    || (k.name == OPEN_LOOP && f.name == "owes" && sensitive_owes);
                if hide {
                    f.ty = FieldType::Sensitive(Box::new(f.ty.clone()));
                }
            }
        }
        let proj = |name: &str, prefix: &str, parents: &[&str]| KindSpec {
            name: name.into(),
            prefix: prefix.into(),
            parent_kinds: parents.iter().map(|s| (*s).into()).collect(),
            fields: vec![
                FieldSpec::new("name", text(120), false, "name"),
                FieldSpec::new("text", text(200), false, "text"),
                FieldSpec::new("status", text(20), false, "status"),
            ],
        };
        kinds.push(proj("project", "PJ", &[]));
        kinds.push(proj("stage", "ST", &["project"]));
        kinds.push(proj("step", "SP", &["stage"]));
        S(kinds)
    }

    const NOW: i64 = 10_000_000;

    fn meta(agent: &str, t: i64) -> Meta {
        Meta {
            rc: 1,
            t,
            agent: agent.into(),
            session: "s".into(),
            wv: 0,
        }
    }

    fn put(
        v: &mut View,
        prefix: &str,
        num: u64,
        kind: &str,
        t: i64,
        f: Value,
        parent: Option<u64>,
    ) {
        let id = make_id(prefix, num).unwrap();
        let fields: FieldMap = f.as_object().unwrap().clone();
        v.items.insert(
            id,
            ItemState {
                id,
                kind: kind.into(),
                fields,
                parent,
                links: vec![],
                closed: None,
                voided: false,
                version: 1,
                created: meta("desk-a", t),
                updated: meta("desk-a", t),
                history: vec![],
            },
        );
    }

    fn id(p: &str, n: u64) -> u64 {
        make_id(p, n).unwrap()
    }

    fn model() -> View {
        let mut v = View::default();
        put(
            &mut v,
            "PJ",
            1,
            "project",
            1,
            json!({"name": "Synthetic shed", "status": "active"}),
            None,
        );
        put(
            &mut v,
            "PJ",
            2,
            "project",
            1,
            json!({"name": "Synthetic fence"}),
            None,
        );
        put(
            &mut v,
            "ST",
            1,
            "stage",
            1,
            json!({"name": "framing"}),
            Some(id("PJ", 1)),
        );
        put(
            &mut v,
            "SP",
            1,
            "step",
            1,
            json!({"text": "cut rafters"}),
            Some(id("ST", 1)),
        );
        // checkpoints: PJ-1 has two (the later wins), PJ-2 has none, one has no project
        put(
            &mut v,
            "CP",
            1,
            "checkpoint",
            100,
            json!({"project": "PJ-1", "summary": "old state", "done": ["a"]}),
            None,
        );
        put(
            &mut v,
            "CP",
            2,
            "checkpoint",
            200,
            json!({"project": "PJ-1", "summary": "new state", "done": ["walls up", "  "],
                   "decided": ["F-9"], "next": ["roof"], "blocked": ["wait on timber"],
                   "loops": ["OL-3"], "by_kind": "written"}),
            None,
        );
        put(
            &mut v,
            "CP",
            3,
            "checkpoint",
            150,
            json!({"summary": "loose end state"}),
            None,
        );
        // loops: OL-1 old, on a step of PJ-1; OL-2 newer on PJ-1 itself; OL-3 only
        // listed by a checkpoint; OL-4 no project; OL-5 closed; OL-6 about a person
        put(
            &mut v,
            "OL",
            1,
            "open_loop",
            NOW - 5_000_000,
            json!({"text": "buy screws", "owes": "owner", "item": "SP-1"}),
            None,
        );
        put(
            &mut v,
            "OL",
            2,
            "open_loop",
            NOW - 1_000,
            json!({"text": "call supplier", "owes": "agent:desk-a", "item": "PJ-1"}),
            None,
        );
        put(
            &mut v,
            "OL",
            3,
            "open_loop",
            NOW - 9_000_000,
            json!({"text": "check permit"}),
            None,
        );
        put(
            &mut v,
            "OL",
            4,
            "open_loop",
            NOW - 3_000_000,
            json!({"text": "water the plants"}),
            None,
        );
        put(
            &mut v,
            "OL",
            5,
            "open_loop",
            NOW - 3_000_000,
            json!({"text": "done thing", "state": "closed"}),
            None,
        );
        put(
            &mut v,
            "PE",
            1,
            "person",
            1,
            json!({"name": "Synthetic Person"}),
            None,
        );
        put(
            &mut v,
            "OL",
            6,
            "open_loop",
            NOW - 3_000_000,
            json!({"text": "send card to relative", "item": "PE-1"}),
            None,
        );
        v.any_entry = true;
        v.last_seq = 41;
        v
    }

    fn pj<'a>(out: &'a Value, id: &str) -> &'a Value {
        out["projects"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["id"] == id)
            .unwrap()
    }

    fn ids(rows: &Value) -> Vec<&str> {
        rows["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].as_str().unwrap())
            .collect()
    }

    #[test]
    fn the_latest_checkpoint_and_the_open_loops_come_per_project() {
        let v = model();
        let out = build(&v, &schema(false, false), NOW);
        assert_eq!(out["now_ms"], NOW);
        assert_eq!(out["head"], 42);
        let p1 = pj(&out, "PJ-1");
        assert_eq!(p1["name"], "Synthetic shed");
        let cp = &p1["checkpoint"];
        assert_eq!(cp["id"], "CP-2");
        assert_eq!(cp["summary"], "new state");
        assert_eq!(cp["done"], json!(["walls up"]), "blank lines are dropped");
        assert_eq!(cp["decided"], json!(["F-9"]));
        assert_eq!(cp["next"], json!(["roof"]));
        assert_eq!(cp["blocked"], json!(["wait on timber"]));
        assert_eq!(cp["by"], "desk-a");
        assert_eq!(cp["at_ms"], 200);
        assert_eq!(cp["count"], 2);
        // oldest first: OL-3 (listed by the checkpoint), OL-1 (a step), OL-2
        assert_eq!(ids(&p1["loops"]), ["OL-3", "OL-1", "OL-2"]);
        assert_eq!(p1["loops"]["total"], 3);
        assert_eq!(p1["loops"]["rows"][0]["age_ms"], 9_000_000);
        assert_eq!(p1["loops"]["rows"][1]["owes"], "owner");
        assert_eq!(p1["loops"]["rows"][1]["item"], "SP-1");
        assert_eq!(p1["loops"]["rows"][2]["age_ms"], 1_000);
        // a project with nothing says so: no invented checkpoint
        let p2 = pj(&out, "PJ-2");
        assert!(p2["checkpoint"].is_null());
        assert_eq!(p2["loops"]["total"], 0);
        // the no-project bucket
        assert_eq!(out["no_project"]["checkpoint"]["id"], "CP-3");
        assert_eq!(ids(&out["no_project"]["loops"]), ["OL-4"]);
        // newest checkpoint first, then the ones without
        let order: Vec<_> = out["projects"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["id"].as_str().unwrap())
            .collect();
        assert_eq!(order, ["PJ-1", "PJ-2"]);
        // the closed loop is gone
        assert!(!out.to_string().contains("done thing"));
    }

    #[test]
    fn a_future_open_time_has_age_zero_not_negative() {
        let mut v = View::default();
        put(
            &mut v,
            "OL",
            1,
            "open_loop",
            NOW + 5_000,
            json!({"text": "clock skew"}),
            None,
        );
        let out = build(&v, &schema(false, false), NOW);
        assert_eq!(out["no_project"]["loops"]["rows"][0]["age_ms"], 0);
    }

    #[test]
    fn person_records_and_loops_about_them_are_never_shown() {
        let v = model();
        let out = build(&v, &schema(false, false), NOW);
        let text = out.to_string();
        assert!(!text.contains("Synthetic Person"));
        assert!(!text.contains("PE-1"));
        assert!(!text.contains("send card to relative"));
        // the loop is left out whole, and is not counted
        assert_eq!(out["loops_total"], 4);
        assert_eq!(out["loops_unlisted"], 0);
        // a checkpoint line naming a person record is dropped too
        let mut v = model();
        put(
            &mut v,
            "CP",
            9,
            "checkpoint",
            900,
            json!({"project": "PJ-2", "summary": "s", "next": ["see PE-1 later", "PE-1", "plain line"]}),
            None,
        );
        let out = build(&v, &schema(false, false), NOW);
        let next = pj(&out, "PJ-2")["checkpoint"]["next"].clone();
        assert_eq!(
            next,
            json!(["plain line"]),
            "a line with a person id anywhere is dropped"
        );
        assert!(!out.to_string().contains("PE-1"));
    }

    #[test]
    fn a_person_id_anywhere_in_text_drops_it_but_lookalikes_stay() {
        assert!(names_hidden("see pe-12 later"));
        assert!(names_hidden("(PE-3)"));
        assert!(!names_hidden("SPEC-1 and PE-x and PE- and PEN-5"));
        let mut v = model();
        put(
            &mut v,
            "CP",
            9,
            "checkpoint",
            900,
            json!({"project": "PJ-2", "summary": "call PE-1 about it"}),
            None,
        );
        put(
            &mut v,
            "OL",
            7,
            "open_loop",
            NOW - 10,
            json!({"text": "ask PE-1 for the key"}),
            None,
        );
        put(
            &mut v,
            "OL",
            8,
            "open_loop",
            NOW - 10,
            json!({"text": "fine", "owes": "PE-1"}),
            None,
        );
        put(
            &mut v,
            "OL",
            9,
            "open_loop",
            NOW - 10,
            json!({"text": "ok text", "owes": "owner"}),
            None,
        );
        let out = build(&v, &schema(false, false), NOW);
        assert!(pj(&out, "PJ-2")["checkpoint"]["summary"].is_null());
        let t = out.to_string();
        assert!(!t.contains("PE-1") && !t.contains("ask PE-1") && !t.contains("\"fine\""));
        assert!(t.contains("ok text"));
        assert_eq!(out["loops_total"], 5);
    }

    #[test]
    fn a_loop_with_an_unreadable_item_is_treated_as_hidden() {
        let mut sch = schema(false, false);
        for k in &mut sch.0 {
            for f in &mut k.fields {
                if k.name == OPEN_LOOP && f.name == "item" {
                    f.ty = FieldType::Sensitive(Box::new(f.ty.clone()));
                }
            }
        }
        let mut v = model();
        put(
            &mut v,
            "OL",
            7,
            "open_loop",
            NOW - 10,
            json!({"text": "secret target loop", "item": "PE-1"}),
            None,
        );
        let out = build(&v, &sch, NOW);
        let t = out.to_string();
        assert!(!t.contains("secret target loop"));
        // every model loop that names an item is gone with it; those without stay
        assert!(t.contains("check permit") && t.contains("water the plants"));
        assert!(!t.contains("buy screws") && !t.contains("call supplier"));
    }

    #[test]
    fn a_sensitive_field_is_dropped_not_masked() {
        let v = model();
        let out = build(&v, &schema(true, true), NOW);
        let text = out.to_string();
        for gone in ["new state", "old state", "loose end state", "agent:desk-a"] {
            assert!(!text.contains(gone), "{gone}");
        }
        assert!(pj(&out, "PJ-1")["checkpoint"]["summary"].is_null());
        assert!(pj(&out, "PJ-1")["loops"]["rows"][2]["owes"].is_null());
        // plain fields of the same records still show
        assert_eq!(pj(&out, "PJ-1")["checkpoint"]["next"], json!(["roof"]));
        assert_eq!(
            pj(&out, "PJ-1")["loops"]["rows"][2]["text"],
            "call supplier"
        );
    }

    #[test]
    fn voided_and_handed_back_records_are_not_shown() {
        let mut v = model();
        v.items.get_mut(&id("OL", 2)).unwrap().voided = true;
        v.items
            .get_mut(&id("OL", 1))
            .unwrap()
            .fields
            .insert("state".into(), json!("handed_back"));
        v.items.get_mut(&id("CP", 2)).unwrap().voided = true;
        let out = build(&v, &schema(false, false), NOW);
        let p1 = pj(&out, "PJ-1");
        assert_eq!(
            p1["checkpoint"]["id"], "CP-1",
            "the older checkpoint is latest now"
        );
        // OL-3 was listed only by the voided checkpoint: it falls to no project
        assert!(p1["loops"]["rows"].as_array().unwrap().is_empty());
        assert_eq!(ids(&out["no_project"]["loops"]), ["OL-3", "OL-4"]);
        // a voided project's loops fall to no project too
        v.items.get_mut(&id("PJ", 1)).unwrap().voided = true;
        let out = build(&v, &schema(false, false), NOW);
        assert!(
            out["projects"]
                .as_array()
                .unwrap()
                .iter()
                .all(|p| p["id"] != "PJ-1")
        );
    }

    #[test]
    fn an_empty_store_is_an_honest_empty_answer() {
        let out = build(&View::default(), &schema(false, false), NOW);
        assert_eq!(out["head"], 0);
        assert_eq!(out["projects"], json!([]));
        assert!(out["no_project"]["checkpoint"].is_null());
        assert_eq!(out["no_project"]["loops"]["total"], 0);
    }

    #[test]
    fn loops_are_capped_with_the_true_total() {
        let mut v = View::default();
        for n in 1..=25u64 {
            put(
                &mut v,
                "OL",
                n,
                "open_loop",
                n as i64,
                json!({"text": "x"}),
                None,
            );
        }
        let out = build(&v, &schema(false, false), NOW);
        let l = &out["no_project"]["loops"];
        assert_eq!(l["total"], 25);
        assert_eq!(l["more"], true);
        assert_eq!(l["rows"].as_array().unwrap().len(), MAX_LOOPS);
        assert_eq!(l["rows"][0]["id"], "OL-1", "oldest first");
    }

    #[test]
    fn old_checkpoints_with_no_project_are_filed_by_what_they_were_about() {
        let mut sch = schema(false, false);
        sch.0.push(KindSpec {
            name: "task".into(),
            prefix: "FT".into(),
            parent_kinds: vec![],
            fields: vec![FieldSpec::new(
                "category",
                FieldType::Text { max: 81 },
                false,
                "category",
            )],
        });
        let mut v = View::default();
        let shed = json!({"name": "Synthetic Shed"});
        put(&mut v, "PJ", 1, "project", 1, shed, None);
        let cat = json!({"category": "synthetic shed.roof"});
        put(&mut v, "FT", 1, "task", 1, cat, None);
        let other = json!({"category": "elsewhere"});
        put(&mut v, "FT", 2, "task", 1, other.clone(), None);
        put(&mut v, "FT", 3, "task", 1, other, None);
        // names a ticket of the area
        let named = json!({"summary": "named", "done": ["FT-1 synthetic roof"]});
        put(&mut v, "CP", 1, "checkpoint", 100, named, None);
        // names nothing: what its session wrote speaks for it
        let quiet = json!({"summary": "by session", "session": "s-roof", "from_m": 1, "to_m": 9});
        put(&mut v, "CP", 2, "checkpoint", 200, quiet, None);
        let wrote = v.items.get_mut(&id("FT", 1)).unwrap();
        let mut by = meta("desk-a", 1);
        by.session = "s-roof".into();
        wrote.history.push(flynnos_items::model::HistEntry {
            version: 1,
            seq: 5,
            meta: by,
            ev: flynnos_items::model::Event::Reopened { was: None },
        });
        // mostly about something else: it stays with no project
        let mixed = json!({"summary": "mixed", "next": ["FT-1 a", "FT-2 b", "FT-3 c"]});
        put(&mut v, "CP", 3, "checkpoint", 300, mixed, None);
        // one named ticket does not outweigh five writes nobody can place
        let many = json!({"summary": "many", "session": "s-many", "from_m": 1, "to_m": 9,
                          "done": ["FT-1 synthetic roof"]});
        put(&mut v, "CP", 4, "checkpoint", 400, many, None);
        for n in 10..15 {
            put(&mut v, "FT", n, "task", 1, json!({}), None);
            let mut by = meta("desk-a", 1);
            by.session = "s-many".into();
            let it = v.items.get_mut(&id("FT", n)).unwrap();
            it.history.push(flynnos_items::model::HistEntry {
                version: 1,
                seq: 5,
                meta: by,
                ev: flynnos_items::model::Event::Reopened { was: None },
            });
        }
        // a loop about the ticket goes with it
        let owed = json!({"text": "synthetic loop", "item": "FT-1"});
        put(&mut v, "OL", 1, "open_loop", 1, owed, None);
        let out = build(&v, &sch, NOW);
        assert_eq!(pj(&out, "PJ-1")["checkpoint"]["id"], "CP-2");
        assert_eq!(pj(&out, "PJ-1")["checkpoint"]["count"], 2);
        assert_eq!(ids(&pj(&out, "PJ-1")["loops"]), ["OL-1"]);
        assert_eq!(out["no_project"]["checkpoint"]["id"], "CP-4");
        assert_eq!(out["no_project"]["checkpoint"]["count"], 2);
        // closing the project does not unfile what is already shown under it
        v.items.get_mut(&id("PJ", 1)).unwrap().closed = Some(flynnos_items::model::Closed {
            resolution: None,
            t: 1,
            agent: "desk-a".into(),
        });
        let out = build(&v, &sch, NOW);
        assert_eq!(pj(&out, "PJ-1")["checkpoint"]["count"], 2);
    }
}
