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
            let id = pick(*i)?;
            json!({"op": "close", "id": d(id), "expected_version": ver(id), "resolution": if *done { "done" } else { "wont_do" }})
        }
        G::Reopen(i) => {
            let id = pick(*i)?;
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

proptest! {
    #![proptest_config(ProptestConfig::with_cases(
        std::env::var("PROPTEST_CASES").ok().and_then(|c| c.parse().ok()).unwrap_or(64)
    ))]

    #[test]
    fn seeded_is_full_and_old_violations_never_block(
        w in proptest::collection::vec(g(), 0..30),
        b in proptest::collection::vec(g(), 1..8),
    ) {
        let (r, _w) = world(&w);
        let Some(p) = batch(&r, &b) else { return Ok(()) };
        let set = set_of(vec![tk(), as_pack()]);
        r.read(|v, _| {
            let j = judge(&set, v, &p);
            let (old, new) = full(&set, v, &p);
            let got = refused(&j);
            prop_assert_eq!(&got, &new);
            prop_assert!(got.is_disjoint(&old));
            // rights never refuse; they list what they went past
            prop_assert!(j.refusals(Gate::Rights).is_empty());
            prop_assert_eq!(j.warned(Gate::Rights).len(), got.len());
            Ok(())
        })?;
    }

    #[test]
    fn judging_is_deterministic_and_order_free_and_packs_only_tighten(
        w in proptest::collection::vec(g(), 0..30),
        b in proptest::collection::vec(g(), 1..8),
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
