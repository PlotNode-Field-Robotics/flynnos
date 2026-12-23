//! CLU's properties (kernel spec §6), on random worlds of up to 30 items
//! and random batches of up to 8 ops, built through a real item store in
//! memory:
//!
//! - **seeded check = full check**: the violations a batch creates, found by
//!   seeding, are exactly those found by judging every rule on every item
//!   before and after;
//! - **no new breakage only**: an item that already broke a rule never
//!   refuses a batch;
//! - **determinism**: the same batch over the same state gives the same
//!   judgement, and the order packs register in changes neither verdicts nor
//!   the fingerprint;
//! - **only tighten**: adding a pack never turns a refusal into an accept.
//!
//! 64 cases in `ci`; set `PROPTEST_CASES` for the nightly run.

use clu::{
    Batch, Check, Gate, Group, Hop, Look, Mode, Role, Rule, RuleCode, RulePack, RuleSet, Watch,
    Witness, group_of, prefix_of, text,
};
use disc_store_file::MemStore;
use flynnos_items::model::{Actor, Meta, View};
use flynnos_items::rec::{after_view, resolve};
use flynnos_items::schema::{FieldSpec, FieldType, KindSpec, LinkType};
use flynnos_items::store::{CounterRng, ItemReader, ItemStore, ItemWriter, Stamp};
use flynnos_items::{ManualClock, Schema};
use proptest::prelude::*;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::sync::Arc;

struct Tix {
    kinds: Vec<KindSpec>,
    links: Vec<LinkType>,
}

const STATUSES: &[&str] = &["todo", "doing", "waiting", "done"];
const KINDS: &[&str] = &["epic", "task", "maintenance", "asset"];

impl Tix {
    fn new() -> Self {
        let f = || {
            vec![
                FieldSpec::new("title", FieldType::Text { max: 200 }, true, ""),
                FieldSpec::new(
                    "status",
                    FieldType::Enum(STATUSES.iter().map(|s| s.to_string()).collect()),
                    false,
                    "",
                ),
                FieldSpec::new("waiting_on", FieldType::Text { max: 200 }, false, ""),
            ]
        };
        let kind = |name: &str, prefix: &str, parents: &[&str]| KindSpec {
            name: name.into(),
            prefix: prefix.into(),
            parent_kinds: parents.iter().map(|p| p.to_string()).collect(),
            fields: f(),
        };
        Tix {
            kinds: vec![
                kind("epic", "FT", &[]),
                kind("task", "FT", &["epic"]),
                kind("maintenance", "FT", &["epic"]),
                kind("asset", "AS", &[]),
            ],
            links: vec![
                LinkType {
                    name: "about".into(),
                    acyclic: false,
                    description: String::new(),
                },
                LinkType {
                    name: "blocks".into(),
                    acyclic: true,
                    description: String::new(),
                },
            ],
        }
    }
}

impl Schema for Tix {
    fn name(&self) -> &str {
        "tix-prop/1"
    }
    fn kinds(&self) -> &[KindSpec] {
        &self.kinds
    }
    fn link_types(&self) -> &[LinkType] {
        &self.links
    }
    fn summary_fields(&self) -> &[&str] {
        &["title"]
    }
}

fn epic_closes_last(l: &Look<'_>, id: u64) -> Option<Witness> {
    let e = l.item(id)?;
    if e.kind != "epic" || l.group(e) != Group::Done {
        return None;
    }
    let open: Vec<u64> = l
        .children(id)
        .into_iter()
        .filter(|c| !group_of(c).finished())
        .map(|c| c.id)
        .collect();
    (!open.is_empty()).then(|| Witness::with("status", open))
}

fn waiting_has_reason(l: &Look<'_>, id: u64) -> Option<Witness> {
    let t = l.item(id)?;
    (l.group(t) == Group::Waiting && text(t, "waiting_on").is_none_or(str::is_empty))
        .then(|| Witness::at("waiting_on"))
}

fn maintenance_has_asset(l: &Look<'_>, id: u64) -> Option<Witness> {
    let t = l.item(id)?;
    (t.kind == "maintenance"
        && !t.voided
        && !l
            .links_from(id, "about")
            .iter()
            .any(|to| prefix_of(*to).as_deref() == Some("AS")))
    .then(|| Witness::at(""))
}

fn done_not_blocked(l: &Look<'_>, id: u64) -> Option<Witness> {
    let t = l.item(id)?;
    if l.group(t) != Group::Done {
        return None;
    }
    let open: Vec<u64> = l
        .links_to(id, "blocks")
        .into_iter()
        .filter(|b| l.item(*b).is_some_and(|b| !group_of(b).finished()))
        .collect();
    (!open.is_empty()).then(|| Witness::with("status", open))
}

fn rule(id: &'static str, watch: Watch, check: fn(&Look<'_>, u64) -> Option<Witness>) -> Rule {
    Rule {
        id,
        rev: 1,
        says: "test rule.",
        fix: "fix it",
        gem: "rules/test",
        code: RuleCode::IllegalState,
        mode: Mode::Enforce,
        watch,
        check: Check::State(check),
    }
}

fn tk() -> RulePack {
    RulePack {
        plugin: "tk",
        rules: vec![
            rule(
                "TK-001",
                Watch {
                    kinds: &["*"],
                    fields: &["status", "kind", "closed", "voided", "parent"],
                    links: &["parent"],
                    hop: Hop::Parent,
                },
                epic_closes_last,
            ),
            rule(
                "TK-002",
                Watch {
                    kinds: &["*"],
                    fields: &["status", "waiting_on", "kind", "closed"],
                    links: &[],
                    hop: Hop::None,
                },
                waiting_has_reason,
            ),
            rule(
                "TK-003",
                Watch {
                    kinds: &["*"],
                    fields: &["status", "closed", "voided"],
                    links: &["blocks"],
                    hop: Hop::LinkFrom("blocks"),
                },
                done_not_blocked,
            ),
        ],
    }
}

fn as_pack() -> RulePack {
    RulePack {
        plugin: "as",
        rules: vec![rule(
            "AS-001",
            Watch {
                kinds: &["maintenance"],
                fields: &["kind"],
                links: &["about"],
                hop: Hop::None,
            },
            maintenance_has_asset,
        )],
    }
}

fn set_of(packs: Vec<RulePack>) -> RuleSet {
    let mut s = RuleSet::kernel();
    for p in packs {
        s.add(p).unwrap();
    }
    s
}

/// One random op, over item indices (taken modulo the items there are).
#[derive(Clone, Debug)]
enum G {
    Create {
        kind: usize,
        parent: Option<usize>,
        status: Option<usize>,
        waiting_on: bool,
        about: Option<usize>,
    },
    Status(usize, usize),
    WaitingOn(usize, bool),
    Close(usize, bool),
    Reopen(usize),
    Move(usize, Option<usize>),
    Link(usize, bool, usize),
    Unlink(usize, bool, usize),
    Kind(usize, usize),
    Void(usize),
}

/// Batch ops: biased to the state changes the rules watch (close, reopen,
/// status, moves under epics, blocks links).
fn gb() -> impl Strategy<Value = G> {
    prop_oneof![
        3 => (0..40usize, any::<bool>()).prop_map(|(i, b)| G::Close(i, b)),
        3 => (0..40usize).prop_map(G::Reopen),
        3 => (0..40usize, 0..4usize).prop_map(|(i, s)| G::Status(i, s)),
        1 => (0..40usize, any::<bool>()).prop_map(|(i, b)| G::WaitingOn(i, b)),
        2 => (0..40usize, proptest::option::of(0..40usize)).prop_map(|(i, p)| G::Move(i, p)),
        2 => (0..40usize, any::<bool>(), 0..40usize).prop_map(|(i, b, t)| G::Link(i, b, t)),
        2 => (0..40usize, any::<bool>(), 0..40usize).prop_map(|(i, b, t)| G::Unlink(i, b, t)),
        1 => (0..40usize, 0..3usize).prop_map(|(i, k)| G::Kind(i, k)),
        1 => (0..40usize).prop_map(G::Void),
        1 => g(),
    ]
}

fn g() -> impl Strategy<Value = G> {
    prop_oneof![
        3 => (0..4usize, proptest::option::of(0..40usize), proptest::option::of(0..4usize), any::<bool>(), proptest::option::of(0..40usize))
            .prop_map(|(kind, parent, status, waiting_on, about)| G::Create { kind, parent, status, waiting_on, about }),
        2 => (0..40usize, 0..4usize).prop_map(|(i, s)| G::Status(i, s)),
        1 => (0..40usize, any::<bool>()).prop_map(|(i, b)| G::WaitingOn(i, b)),
        2 => (0..40usize, any::<bool>()).prop_map(|(i, b)| G::Close(i, b)),
        1 => (0..40usize).prop_map(G::Reopen),
        1 => (0..40usize, proptest::option::of(0..40usize)).prop_map(|(i, p)| G::Move(i, p)),
        2 => (0..40usize, any::<bool>(), 0..40usize).prop_map(|(i, b, t)| G::Link(i, b, t)),
        1 => (0..40usize, any::<bool>(), 0..40usize).prop_map(|(i, b, t)| G::Unlink(i, b, t)),
        1 => (0..40usize, 0..3usize).prop_map(|(i, k)| G::Kind(i, k)),
        1 => (0..40usize).prop_map(G::Void),
    ]
}

/// The op as JSON over `view` (live, not voided items only).
fn op_json(view: &View, g: &G) -> Option<Value> {
    let ids: Vec<u64> = view
        .items
        .values()
        .filter(|i| !i.voided)
        .map(|i| i.id)
        .collect();
    let pick = |n: usize| (!ids.is_empty()).then(|| ids[n % ids.len()]);
    // close picks among open items, reopen among closed ones, so both are
    // usually valid
    let pick_where = |n: usize, closed: bool| {
        let c: Vec<u64> = ids
            .iter()
            .copied()
            .filter(|i| view.items[i].closed.is_some() == closed)
            .collect();
        (!c.is_empty()).then(|| c[n % c.len()])
    };
    let d = flynnos_items::ids::display;
    let ver = |id: u64| format!("v:{}", view.items[&id].version);
    Some(match g {
        G::Create {
            kind,
            parent,
            status,
            waiting_on,
            about,
        } => {
            let mut fields = json!({"title": "t"});
            if let Some(s) = status {
                fields["status"] = json!(STATUSES[*s]);
            }
            if *waiting_on {
                fields["waiting_on"] = json!("x");
            }
            let mut op = json!({"op": "create", "kind": KINDS[*kind], "fields": fields});
            if let Some(p) = parent.and_then(pick) {
                op["parent"] = json!(d(p));
            }
            if let Some(a) = about.and_then(pick) {
                op["links"] = json!([{"type": "about", "to": d(a)}]);
            }
            op
        }
        G::Status(i, s) => {
            let id = pick(*i)?;
            json!({"op": "update", "id": d(id), "expected_version": ver(id), "set": {"status": STATUSES[*s]}})
        }
        G::WaitingOn(i, b) => {
            let id = pick(*i)?;
            if *b {
                json!({"op": "update", "id": d(id), "expected_version": ver(id), "set": {"waiting_on": "y"}})
            } else {
                json!({"op": "update", "id": d(id), "expected_version": ver(id), "unset": ["waiting_on"]})
            }
        }
        G::Close(i, done) => {
            let id = pick_where(*i, false)?;
            json!({"op": "close", "id": d(id), "expected_version": ver(id), "resolution": if *done { "done" } else { "wont_do" }})
        }
        G::Reopen(i) => {
            let id = pick_where(*i, true)?;
            json!({"op": "reopen", "id": d(id), "expected_version": ver(id)})
        }
        G::Move(i, p) => {
            let id = pick(*i)?;
            let to = p.and_then(pick).map(d);
            json!({"op": "move", "id": d(id), "expected_version": ver(id), "parent": to})
        }
        G::Link(i, b, t) | G::Unlink(i, b, t) => {
            let (id, to) = (pick(*i)?, pick(*t)?);
            let ty = if *b { "blocks" } else { "about" };
            let op = if matches!(g, G::Link(..)) {
                "link"
            } else {
                "unlink"
            };
            if op == "link" {
                json!({"op": op, "from": d(id), "type": ty, "to": d(to)})
            } else {
                json!({"op": op, "id": d(id), "type": ty, "to": d(to)})
            }
        }
        G::Kind(i, k) => {
            let id = pick(*i)?;
            json!({"op": "update", "id": d(id), "expected_version": ver(id), "set": {"kind": KINDS[*k]}})
        }
        G::Void(i) => {
            let id = pick(*i)?;
            json!({"op": "void", "id": d(id), "expected_version": ver(id)})
        }
    })
}

type Store = (ItemReader<MemStore>, ItemWriter<MemStore>);

fn actor() -> Actor {
    Actor {
        agent: "p".into(),
        session: "s".into(),
    }
}

/// A world: each op that plans is committed on its own, with no rules (so
/// old violations are common).
fn world(gs: &[G]) -> Store {
    let (r, w) = ItemStore::open_for_tests(
        MemStore::new(),
        Arc::new(Tix::new()),
        Arc::new(ManualClock::new(1_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    // a scaffold, so every world has epics with children, assets, a
    // maintenance ticket and a blocks link
    let scaffold = json!([
        {"op": "create", "kind": "asset", "as": "$a", "fields": {"title": "a"}},
        {"op": "create", "kind": "epic", "as": "$e1", "fields": {"title": "e"}},
        {"op": "create", "kind": "epic", "as": "$e2", "fields": {"title": "e", "status": "done"}},
        {"op": "create", "kind": "task", "as": "$t1", "parent": "$e1", "fields": {"title": "t"}},
        {"op": "create", "kind": "task", "parent": "$e1", "fields": {"title": "t", "status": "done"}},
        {"op": "create", "kind": "task", "parent": "$e2", "fields": {"title": "t", "status": "done"}},
        {"op": "create", "kind": "maintenance", "parent": "$e1", "fields": {"title": "m"}, "links": [{"type": "about", "to": "$a"}]},
        {"op": "create", "kind": "task", "fields": {"title": "t", "status": "done"}, "links": [{"type": "blocks", "to": "$t1"}]}
    ]);
    let p = r.plan(&actor(), None, &scaffold).unwrap();
    w.commit(&actor(), &Stamp::AI_GUESS, None, &p, json!({}))
        .unwrap();
    for g in gs {
        let Some(op) = r.read(|v, _| op_json(v, g)) else {
            continue;
        };
        if let Ok(p) = r.plan(&actor(), None, &json!([op])) {
            let _ = w.commit(&actor(), &Stamp::AI_GUESS, None, &p, json!({}));
        }
    }
    (r, w)
}

/// A batch: ops are added one by one while the whole batch still plans.
fn batch(r: &ItemReader<MemStore>, gs: &[G]) -> Option<flynnos_items::Planned> {
    let mut ops: Vec<Value> = Vec::new();
    let mut last = None;
    for g in gs {
        let Some(op) = r.read(|v, _| op_json(v, g)) else {
            continue;
        };
        ops.push(op);
        match r.plan(&actor(), None, &Value::Array(ops.clone())) {
            Ok(p) => last = Some(p),
            Err(_) => {
                ops.pop();
            }
        }
    }
    last
}

fn meta(v: &View) -> Meta {
    Meta {
        rc: v.next_jn,
        t: 2_000,
        agent: "p".into(),
        session: "s".into(),
        wv: 0,
    }
}

fn judge(set: &RuleSet, v: &View, p: &flynnos_items::Planned) -> clu::Judgement {
    let schema = Tix::new();
    let recs = resolve(&schema, v, p).unwrap().recs;
    let table = schema.link_table();
    let m = meta(v);
    set.judge(&Batch {
        before: v,
        recs: &recs,
        steps: &[],
        role: Role::Agent,
        writer_is_flynn: false,
        now: 2_000,
        table: &table,
        meta: &m,
    })
    .unwrap()
}

/// (rule id, item) pairs.
type Pairs = BTreeSet<(String, u64)>;

/// The literal evaluator: every state rule on every item, before and after.
fn full(set: &RuleSet, v: &View, p: &flynnos_items::Planned) -> (Pairs, Pairs) {
    let schema = Tix::new();
    let recs = resolve(&schema, v, p).unwrap().recs;
    let after = after_view(v, &schema.link_table(), &recs, &meta(v)).unwrap();
    let lb = Look::new(v, v, Role::Agent, 2_000);
    let la = Look::new(&after, v, Role::Agent, 2_000);
    let ids: BTreeSet<u64> = v.items.keys().chain(after.items.keys()).copied().collect();
    let (mut old, mut new) = (BTreeSet::new(), BTreeSet::new());
    for r in set.rules() {
        let Check::State(f) = r.check else { continue };
        for id in &ids {
            let (b, a) = (f(&lb, *id).is_some(), f(&la, *id).is_some());
            if b {
                old.insert((r.id.to_owned(), *id));
            }
            if a && !b {
                new.insert((r.id.to_owned(), *id));
            }
        }
    }
    (old, new)
}

fn refused(j: &clu::Judgement) -> Pairs {
    j.refusals(Gate::Enforce)
        .into_iter()
        .map(|f| (f.rule.to_owned(), f.item))
        .collect()
}

fn cases() -> u32 {
    std::env::var("PROPTEST_CASES")
        .ok()
        .and_then(|c| c.parse().ok())
        .unwrap_or(64)
}

fn world_and_batch() -> impl Strategy<Value = (Vec<G>, Vec<G>)> {
    (
        proptest::collection::vec(g(), 0..22),
        proptest::collection::vec(gb(), 1..8),
    )
}

/// Seeded check = full check, old violations never block, rights never
/// refuse; and the run must reach every rule (a minimum coverage, so a
/// generator that stops producing violations fails instead of passing
/// vacuously).
#[test]
fn seeded_is_full_and_old_violations_never_block() {
    use std::sync::Mutex;
    let seen: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
    let old_seen = Mutex::new(0usize);
    // In `ci` (no PROPTEST_CASES) the run is 256 cases from a fixed seed, so
    // the coverage floor below is stable; the nightly run is random and long.
    let mut runner = match std::env::var("PROPTEST_CASES") {
        Ok(_) => proptest::test_runner::TestRunner::new(ProptestConfig::with_cases(cases())),
        Err(_) => proptest::test_runner::TestRunner::new_with_rng(
            ProptestConfig::with_cases(256),
            proptest::test_runner::TestRng::deterministic_rng(
                proptest::test_runner::RngAlgorithm::ChaCha,
            ),
        ),
    };
    let res = runner.run(&world_and_batch(), |(w, b)| {
        let (r, _w) = world(&w);
        let Some(p) = batch(&r, &b) else {
            return Ok(());
        };
        let set = set_of(vec![tk(), as_pack()]);
        r.read(|v, _| {
            let j = judge(&set, v, &p);
            let (old, new) = full(&set, v, &p);
            let got = refused(&j);
            prop_assert_eq!(&got, &new);
            prop_assert!(got.is_disjoint(&old));
            prop_assert!(j.refusals(Gate::Rights).is_empty());
            prop_assert_eq!(j.warned(Gate::Rights).len(), got.len());
            seen.lock()
                .unwrap()
                .extend(got.iter().map(|(r, _)| r.clone()));
            if !old.is_empty() {
                *old_seen.lock().unwrap() += 1;
            }
            Ok(())
        })
    });
    if let Err(e) = res {
        panic!("{e}");
    }
    let seen = seen.into_inner().unwrap();
    for id in ["TK-001", "TK-002", "TK-003", "AS-001"] {
        assert!(seen.contains(id), "no case refused by {id}: {seen:?}");
    }
    assert!(
        old_seen.into_inner().unwrap() > 0,
        "no case had an old violation"
    );
}

/// Reordering independent ops (each on its own existing item, nothing
/// created) does not change which rules refuse on which items.
#[test]
fn reordering_independent_ops_keeps_the_verdict() {
    let mut runner = proptest::test_runner::TestRunner::new(ProptestConfig::with_cases(cases()));
    let res = runner.run(&(world_and_batch(), any::<u64>()), |((w, b), seed)| {
        let (r, _w) = world(&w);
        let Some(p) = batch(&r, &b) else {
            return Ok(());
        };
        // the request ops back as JSON, one per item, no creates
        let ops: Vec<Value> = r.read(|v, _| b.iter().filter_map(|g| op_json(v, g)).collect());
        // An item's current parent counts as touched too: moving a child out
        // from under an item and changing that item's kind are on two items,
        // yet only work in one order ("move it first"), so they are not
        // independent (FT-1777).
        let parent_of: std::collections::BTreeMap<String, Value> = r.read(|v, _| {
            let d = flynnos_items::ids::display;
            v.items
                .values()
                .filter_map(|i| i.parent.map(|p| (json!(d(i.id)).to_string(), json!(d(p)))))
                .collect()
        });
        let mut items = BTreeSet::new();
        let indep: Vec<Value> = ops
            .into_iter()
            .filter(|o| o["op"] != "create")
            .filter(|o| {
                let id = o.get("id").or_else(|| o.get("from")).cloned();
                let to = o.get("to").or_else(|| o.get("parent")).cloned();
                let cur = id
                    .as_ref()
                    .and_then(|x| parent_of.get(&x.to_string()).cloned());
                let fresh =
                    |x: &Option<Value>| x.as_ref().is_none_or(|x| !items.contains(&x.to_string()));
                let ok = fresh(&id) && fresh(&to) && fresh(&cur);
                if ok {
                    for x in [id, to, cur].into_iter().flatten() {
                        items.insert(x.to_string());
                    }
                }
                ok
            })
            .collect();
        let _ = p;
        let Ok(p1) = r.plan(&actor(), None, &Value::Array(indep.clone())) else {
            return Ok(());
        };
        let mut shuffled = indep;
        // a seeded rotation and reversal
        let n = shuffled.len().max(1);
        shuffled.rotate_left((seed as usize) % n);
        if seed % 2 == 0 {
            shuffled.reverse();
        }
        let p2 = r
            .plan(&actor(), None, &Value::Array(shuffled))
            .expect("independent ops plan in any order");
        let set = set_of(vec![tk(), as_pack()]);
        r.read(|v, _| {
            prop_assert_eq!(refused(&judge(&set, v, &p1)), refused(&judge(&set, v, &p2)));
            Ok(())
        })
    });
    if let Err(e) = res {
        panic!("{e}");
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(cases()))]

    #[test]
    fn judging_is_deterministic_and_order_free_and_packs_only_tighten(
        (w, b) in world_and_batch(),
    ) {
        let (r, _w) = world(&w);
        let Some(p) = batch(&r, &b) else { return Ok(()) };
        let ab = set_of(vec![tk(), as_pack()]);
        let ba = set_of(vec![as_pack(), tk()]);
        let tk_only = set_of(vec![tk()]);
        prop_assert_eq!(ab.fingerprint(), ba.fingerprint());
        r.read(|v, _| {
            let j1 = judge(&ab, v, &p);
            prop_assert_eq!(&j1, &judge(&ab, v, &p));
            prop_assert_eq!(&j1, &judge(&ba, v, &p));
            prop_assert!(refused(&judge(&tk_only, v, &p)).is_subset(&refused(&j1)));
            Ok(())
        })?;
    }
}

fn child_of_done_epic_finished(l: &Look<'_>, id: u64) -> Option<Witness> {
    let c = l.item(id)?;
    let p = l.parent(id)?;
    (p.kind == "epic" && l.group(p) == Group::Done && !group_of(c).finished())
        .then(|| Witness::with("status", vec![p.id]))
}

fn open_blocks_done(l: &Look<'_>, id: u64) -> Option<Witness> {
    let b = l.item(id)?;
    if group_of(b).finished() {
        return None;
    }
    let done: Vec<u64> = l
        .links_from(id, "blocks")
        .into_iter()
        .filter(|t| l.item(*t).is_some_and(|t| l.group(t) == Group::Done))
        .collect();
    (!done.is_empty()).then(|| Witness::with("status", done))
}

/// Over the scaffold plus `setup`, judge `ops` with `rule` alone: what the
/// seeded check refuses, and what the full check finds new.
fn hop_case(setup: Value, ops: Value, rule: Rule) -> (Pairs, Pairs) {
    let (r, w) = world(&[]);
    if setup.as_array().is_some_and(|a| !a.is_empty()) {
        let p = r.plan(&actor(), None, &setup).unwrap();
        w.commit(&actor(), &Stamp::AI_GUESS, None, &p, json!({}))
            .unwrap();
    }
    let p = r.plan(&actor(), None, &ops).unwrap();
    let set = set_of(vec![RulePack {
        plugin: "hop",
        rules: vec![rule],
    }]);
    r.read(|v, _| (refused(&judge(&set, v, &p)), full(&set, v, &p).1))
}

/// Each hop is needed: with it the seeded check finds the violation on the
/// far item (as the full check does); with `Hop::None` it is missed.
#[test]
fn each_hop_reaches_its_far_item() {
    let watch = |hop| Watch {
        kinds: &["*"],
        fields: &["status", "closed", "voided", "parent", "kind"],
        links: &["blocks", "parent"],
        hop,
    };
    type CheckFn = fn(&Look<'_>, u64) -> Option<Witness>;
    let cases: Vec<(&str, Value, Value, Hop, CheckFn, &str)> = vec![
        // a child of the done epic FT-2 reopens: the epic (its parent) breaks
        (
            "parent",
            json!([]),
            json!([{"op": "update", "id": "FT-5", "expected_version": "v:1", "set": {"status": "todo"}}]),
            Hop::Parent,
            epic_closes_last,
            "FT-2",
        ),
        // epic FT-1 becomes done: its open child FT-3 breaks
        (
            "children",
            json!([]),
            json!([{"op": "update", "id": "FT-1", "expected_version": "v:1", "set": {"status": "done"}}]),
            Hop::Children,
            child_of_done_epic_finished,
            "FT-3",
        ),
        // the blocker FT-7 reopens: the done FT-3 it blocks breaks
        (
            "link-from",
            json!([{"op": "update", "id": "FT-3", "expected_version": "v:1", "set": {"status": "done"}}]),
            json!([{"op": "update", "id": "FT-7", "expected_version": "v:1", "set": {"status": "todo"}}]),
            Hop::LinkFrom("blocks"),
            done_not_blocked,
            "FT-3",
        ),
        // FT-3 becomes done: its open blocker FT-7 breaks
        (
            "link-to",
            json!([{"op": "update", "id": "FT-7", "expected_version": "v:1", "set": {"status": "todo"}}]),
            json!([{"op": "update", "id": "FT-3", "expected_version": "v:1", "set": {"status": "done"}}]),
            Hop::LinkTo("blocks"),
            open_blocks_done,
            "FT-7",
        ),
    ];
    for (name, setup, ops, hop, check, far) in cases {
        let far = flynnos_items::plan::parse_id(&Tix::new(), far).unwrap();
        let r = |hop| rule("HP-001", watch(hop), check);
        let (got, new) = hop_case(setup.clone(), ops.clone(), r(hop));
        assert!(
            new.contains(&("HP-001".to_owned(), far)),
            "{name}: full check {new:?}"
        );
        assert_eq!(got, new, "{name}");
        let (got, _) = hop_case(setup, ops, r(Hop::None));
        assert!(
            !got.contains(&("HP-001".to_owned(), far)),
            "{name}: found without the hop, so the case does not test it"
        );
    }
}

/// Judging a small batch costs the same over a small and a large ledger:
/// the after state is a delta over the view, never a copy of it.
#[test]
fn judge_time_does_not_grow_with_the_ledger() {
    let build = |n: usize| {
        let (r, w) = world(&[]);
        for _ in 0..n / 50 {
            let ops: Vec<Value> = (0..50)
                .map(|_| json!({"op": "create", "kind": "task", "fields": {"title": "filler", "status": "todo"}}))
                .collect();
            let p = r.plan(&actor(), None, &Value::Array(ops)).unwrap();
            w.commit(&actor(), &Stamp::AI_GUESS, None, &p, json!({}))
                .unwrap();
        }
        (r, w)
    };
    let set = set_of(vec![tk(), as_pack()]);
    let ops = json!([
        {"op": "update", "id": "FT-5", "expected_version": "v:1", "set": {"status": "todo"}},
        {"op": "update", "id": "FT-3", "expected_version": "v:1", "set": {"status": "waiting"}}
    ]);
    let time = |n: usize| {
        let (r, _w) = build(n);
        let p = r.plan(&actor(), None, &ops).unwrap();
        r.read(|v, _| {
            let mut best = std::time::Duration::MAX;
            for _ in 0..40 {
                let t = std::time::Instant::now();
                let j = judge(&set, v, &p);
                best = best.min(t.elapsed());
                assert_eq!(refused(&j).len(), 2);
            }
            best
        })
    };
    let small = time(50);
    let large = time(1_000);
    eprintln!("judge: {small:?} at 50 items, {large:?} at 1,000");
    assert!(
        large <= small * 4 + std::time::Duration::from_micros(500),
        "judging over 1,000 items took {large:?}, over 50 items {small:?}"
    );
}

fn boom_on_done(l: &Look<'_>, id: u64) -> Option<Witness> {
    let t = l.item(id)?;
    if text(t, "status") == Some("done") {
        panic!("a broken rule");
    }
    None
}

/// Panics are listed for the log: on an old record (no verdict changes) and
/// after the batch (Enforce refuses, Shadow only warns).
#[test]
fn panics_are_listed_for_the_log() {
    let watch = Watch {
        kinds: &["*"],
        fields: &["status"],
        links: &[],
        hop: Hop::None,
    };
    let enforce = rule("BX-001", watch, boom_on_done);
    let shadow = Rule {
        id: "BX-002",
        mode: Mode::Shadow,
        ..rule("BX-002", watch, boom_on_done)
    };
    let (r, _w) = world(&[]);
    let set = set_of(vec![RulePack {
        plugin: "bx",
        rules: vec![enforce, shadow],
    }]);
    // FT-5 is done before: an old record the check panics on
    let p = r
        .plan(
            &actor(),
            None,
            &json!([{"op": "update", "id": "FT-5", "expected_version": "v:1", "set": {"status": "todo"}}]),
        )
        .unwrap();
    r.read(|v, _| {
        let j = judge(&set, v, &p);
        assert!(j.refusals(Gate::Enforce).is_empty(), "{j:?}");
        assert_eq!(j.panics.len(), 2);
        assert!(j.panics.iter().all(|p| p.when == clu::When::Before));
        assert!(j.panics[0].log_line().contains("an old record"));
    });
    // FT-3 becomes done: both panic after the batch
    let p = r
        .plan(
            &actor(),
            None,
            &json!([{"op": "update", "id": "FT-3", "expected_version": "v:1", "set": {"status": "done"}}]),
        )
        .unwrap();
    r.read(|v, _| {
        let j = judge(&set, v, &p);
        let refused: Vec<&str> = j.refusals(Gate::Enforce).iter().map(|f| f.rule).collect();
        assert_eq!(refused, ["BX-001"]);
        assert_eq!(j.refusals(Gate::Enforce)[0].code, "internal_error");
        let warned: Vec<&str> = j.warned(Gate::Enforce).iter().map(|f| f.rule).collect();
        assert_eq!(warned, ["BX-002"]);
        assert_eq!(j.panics.len(), 2);
        assert!(j.panics[1].log_line().contains("shadow: warned"));
    });
}
