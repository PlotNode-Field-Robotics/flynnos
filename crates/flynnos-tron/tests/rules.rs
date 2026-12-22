//! K-2 acceptance: CLU, the rules layer, run by TRON at plan time and under
//! the writer lock. A test pack holds the spec's examples (TK-001, TK-002,
//! AS-001) over a small tickets-and-assets schema; every id and value is
//! synthetic.

use disc_store_file::{FileStore, MemStore, Recovery, SyncPolicy};
use flynnos_items::schema::{FieldSpec, FieldType, KindSpec, LinkType};
use flynnos_items::store::CounterRng;
use flynnos_items::{ManualClock, Schema};
use flynnos_tron::clu::{
    Check, Group, Hop, Look, Mode, Rule, RuleCode, RulePack, Watch, Witness, group_of, prefix_of,
    text,
};
use flynnos_tron::{
    ApplyErr, Done, OwnerProof, OwnerVerifier, Plugin, Plugins, Principal, Role, Tron, TronConfig,
};
use serde_json::{Value, json};
use std::sync::Arc;

struct Tix {
    kinds: Vec<KindSpec>,
    links: Vec<LinkType>,
}

impl Tix {
    fn new() -> Self {
        let f = || {
            vec![
                FieldSpec::new("title", FieldType::Text { max: 200 }, true, ""),
                FieldSpec::new(
                    "status",
                    FieldType::Enum(vec![
                        "todo".into(),
                        "doing".into(),
                        "waiting".into(),
                        "done".into(),
                    ]),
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
                    description: "the ticket is about this".into(),
                },
                LinkType {
                    name: "blocks".into(),
                    acyclic: true,
                    description: "from must finish first".into(),
                },
            ],
        }
    }
}

impl Schema for Tix {
    fn name(&self) -> &str {
        "tix-test/1"
    }
    fn kinds(&self) -> &[KindSpec] {
        &self.kinds
    }
    fn link_types(&self) -> &[LinkType] {
        &self.links
    }
    fn summary_fields(&self) -> &[&str] {
        &["title", "status"]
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

/// Only the owner may cancel an epic: a principal-aware rule on the end
/// state, whatever op produced it.
fn owner_cancels_epics(l: &Look<'_>, id: u64) -> Option<Witness> {
    let e = l.item(id)?;
    (e.kind == "epic" && l.group(e) == Group::Canceled && l.role() != Role::Owner)
        .then(|| Witness::at(""))
}

fn boom(_: &Look<'_>, _: u64) -> Option<Witness> {
    panic!("a broken rule")
}

const TK_001: Rule = Rule {
    id: "TK-001",
    rev: 1,
    says: "An epic can't be done while a child is still open.",
    fix: "close or cancel the open children in the same plan, or move them out",
    gem: "rules/TK-001",
    code: RuleCode::IllegalState,
    mode: Mode::Enforce,
    watch: Watch {
        kinds: &["*"],
        fields: &["status", "kind", "closed", "voided", "parent"],
        links: &["parent"],
        hop: Hop::Parent,
    },
    check: Check::State(epic_closes_last),
};

const TK_002: Rule = Rule {
    id: "TK-002",
    rev: 1,
    says: "A ticket in a waiting status says what it waits on.",
    fix: "set waiting_on in the same plan",
    gem: "rules/TK-002",
    code: RuleCode::IllegalState,
    mode: Mode::Enforce,
    watch: Watch {
        kinds: &["*"],
        fields: &["status", "waiting_on", "kind", "closed"],
        links: &[],
        hop: Hop::None,
    },
    check: Check::State(waiting_has_reason),
};

const AS_001: Rule = Rule {
    id: "AS-001",
    rev: 1,
    says: "A maintenance ticket is about at least one asset.",
    fix: "link it about an asset in the same plan",
    gem: "rules/AS-001",
    code: RuleCode::IllegalState,
    mode: Mode::Enforce,
    watch: Watch {
        kinds: &["maintenance"],
        fields: &["kind"],
        links: &["about"],
        hop: Hop::None,
    },
    check: Check::State(maintenance_has_asset),
};

const TK_009: Rule = Rule {
    id: "TK-009",
    rev: 1,
    says: "Only the owner cancels an epic.",
    fix: "ask the owner (op ask)",
    gem: "rules/TK-009",
    code: RuleCode::NotPermitted,
    mode: Mode::Enforce,
    watch: Watch {
        kinds: &["epic"],
        fields: &["closed", "voided"],
        links: &[],
        hop: Hop::None,
    },
    check: Check::State(owner_cancels_epics),
};

fn pack(extra: Vec<Rule>) -> Plugins {
    let mut b = Plugins::builder();
    let mut rules = vec![TK_001, TK_002, AS_001];
    rules.extend(extra);
    b.add(Plugin {
        schema: Arc::new(Tix::new()),
        ops: vec![],
        rules: RulePack {
            plugin: "tix",
            rules,
        },
    })
    .unwrap();
    b.build()
}

struct TestVerifier;
impl OwnerVerifier for TestVerifier {
    fn verify(&self, session: &str, p: &OwnerProof) -> bool {
        p.key_id == "owner-key" && p.signature == b"ok" && p.signed == session.as_bytes()
    }
}

fn boot_with<S: disc::Store>(s: S, plugins: Plugins) -> Tron<S>
where
    S::Error: std::fmt::Debug,
{
    Tron::boot(
        s,
        plugins,
        TronConfig {
            owner_verifier: Some(Arc::new(TestVerifier)),
            exporter: None,
            devices: None,
        },
        Arc::new(ManualClock::new(1_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap()
}

fn boot(extra: Vec<Rule>) -> Tron<MemStore> {
    boot_with(MemStore::new(), pack(extra))
}

fn agent() -> Principal {
    Principal::mcp("a", "s")
}

fn owner<S: disc::Store>(t: &Tron<S>) -> Principal
where
    S::Error: std::fmt::Debug,
{
    let cli = Principal::cli("owner-cli", "cli-1");
    let proof = OwnerProof {
        key_id: "owner-key".into(),
        signed: b"cli-1".to_vec(),
        signature: b"ok".to_vec(),
    };
    t.owner(&cli, &proof).expect("a valid proof")
}

fn run<S: disc::Store>(t: &Tron<S>, who: &Principal, ops: Value, key: &str)
where
    S::Error: std::fmt::Debug,
{
    let p = t.plan(who, &ops, None).unwrap();
    match t.apply(who, p.n, key).unwrap() {
        Done::Applied(_) => {}
        other => panic!("{other:?}"),
    }
}

fn v<S: disc::Store>(t: &Tron<S>, id: &str) -> String
where
    S::Error: std::fmt::Debug,
{
    let n = flynnos_items::plan::parse_id(&**t.reader().schema(), id).unwrap();
    format!("v:{}", t.reader().read(|v, _| v.items[&n].version))
}

/// FT-1 epic with open child FT-2.
fn epic_and_child<S: disc::Store>(t: &Tron<S>)
where
    S::Error: std::fmt::Debug,
{
    run(
        t,
        &agent(),
        json!([
            {"op": "create", "kind": "epic", "as": "$e", "fields": {"title": "Epic"}},
            {"op": "create", "kind": "task", "parent": "$e", "fields": {"title": "Child"}}
        ]),
        "seed",
    );
}

#[test]
fn closing_an_epic_with_an_open_child_is_refused_at_the_close_step() {
    let t = boot(vec![]);
    epic_and_child(&t);
    let r = t
        .plan(
            &agent(),
            &json!([
                {"op": "update", "id": "FT-1", "expected_version": "v:1", "set": {"title": "E"}},
                {"op": "close", "id": "FT-1", "expected_version": "v:1", "resolution": "done"}
            ]),
            None,
        )
        .unwrap_err();
    assert_eq!(r.problems.len(), 1, "{r:?}");
    let p = &r.problems[0];
    assert_eq!(p.code, "illegal_state");
    assert_eq!(p.path, "/ops/1");
    assert!(p.message.starts_with("FT-1: "), "{}", p.message);
    assert_eq!(p.rule.as_deref(), Some("TK-001"));
    assert_eq!(p.gem.as_deref(), Some("rules/TK-001"));
    assert!(!p.message.contains("CLU") && !p.message.contains("TK-001"));
    assert!(p.message.contains("(FT-2)"), "{}", p.message);
    assert!(!p.fix.as_deref().unwrap().contains("GEM"));
    // closing both in one plan passes
    run(
        &t,
        &agent(),
        json!([
            {"op": "close", "id": "FT-1", "expected_version": "v:1", "resolution": "done"},
            {"op": "close", "id": "FT-2", "expected_version": "v:1", "resolution": "done"}
        ]),
        "both",
    );
}

#[test]
fn waiting_needs_waiting_on_in_the_same_plan() {
    let t = boot(vec![]);
    epic_and_child(&t);
    run(
        &t,
        &agent(),
        json!([
            {"op": "update", "id": "FT-2", "expected_version": "v:1", "set": {"status": "waiting"}},
            {"op": "update", "id": "FT-2", "expected_version": "v:1", "set": {"waiting_on": "a part"}}
        ]),
        "two-ops",
    );
    let r = t
        .plan(
            &agent(),
            &json!([{"op": "update", "id": "FT-1", "expected_version": "v:1", "set": {"status": "waiting"}}]),
            None,
        )
        .unwrap_err();
    assert_eq!(r.problems.len(), 1, "{r:?}");
    assert_eq!(r.problems[0].path, "/ops/0/set/waiting_on");
    assert_eq!(r.problems[0].code, "illegal_state");
}

#[test]
fn every_violation_of_a_batch_comes_back_together() {
    let t = boot(vec![]);
    epic_and_child(&t);
    let r = t
        .plan(
            &agent(),
            &json!([
                {"op": "close", "id": "FT-1", "expected_version": "v:1"},
                {"op": "update", "id": "FT-2", "expected_version": "v:1", "set": {"status": "waiting"}}
            ]),
            None,
        )
        .unwrap_err();
    let rules: Vec<&str> = r
        .problems
        .iter()
        .map(|p| p.rule.as_deref().unwrap_or(""))
        .collect();
    assert_eq!(rules, ["TK-001", "TK-002"], "{r:?}");
}

#[test]
fn a_concurrent_unlink_is_caught_under_the_lock_as_the_rule_not_a_conflict() {
    let t = boot(vec![]);
    run(
        &t,
        &agent(),
        json!([
            {"op": "create", "kind": "asset", "as": "$a", "fields": {"title": "Pump"}},
            {"op": "create", "kind": "task", "fields": {"title": "Service"}, "links": [{"type": "about", "to": "$a"}]}
        ]),
        "seed",
    );
    let a = Principal::mcp("agent-a", "s");
    let b = Principal::mcp("agent-b", "s");
    // A: the task becomes a maintenance ticket (it is about an asset: fine)
    let pa = t
        .plan(
            &a,
            &json!([{"op": "update", "id": "FT-1", "expected_version": "v:1", "set": {"kind": "maintenance"}}]),
            None,
        )
        .unwrap();
    // B: removes the only about link of the (still) task: no rule applies
    let pb = t
        .plan(
            &b,
            &json!([{"op": "unlink", "id": "FT-1", "type": "about", "to": "AS-1"}]),
            None,
        )
        .unwrap();
    assert!(matches!(t.apply(&b, pb.n, "b").unwrap(), Done::Applied(_)));
    match t.apply(&a, pa.n, "a") {
        Err(ApplyErr::Failed { failure, .. }) => {
            assert_eq!(failure.code, "illegal_state", "{failure:?}");
            assert!(failure.conflicts.is_empty());
            assert_eq!(failure.problems[0].rule.as_deref(), Some("AS-001"));
            assert!(!failure.message.contains("CLU"), "{}", failure.message);
            assert_eq!(failure.details["rules"], json!(["AS-001"]));
            assert_eq!(failure.details["legal_next"], json!(["plan"]));
        }
        other => panic!("{other:?}"),
    }
    // and an unlink that itself breaks the rule is refused at B's plan
    run(
        &t,
        &a,
        json!([
            {"op": "link", "from": "FT-1", "type": "about", "to": "AS-1"},
            {"op": "update", "id": "FT-1", "expected_version": "v:1", "set": {"kind": "maintenance"}}
        ]),
        "a2",
    );
    let r = t
        .plan(
            &b,
            &json!([{"op": "unlink", "id": "FT-1", "type": "about", "to": "AS-1"}]),
            None,
        )
        .unwrap_err();
    assert!(r.problems[0].rule.as_deref() == Some("AS-001"), "{r:?}");
}

#[test]
fn an_old_violation_does_not_block_an_unrelated_edit() {
    let dir = std::env::temp_dir().join(format!("flynnos-tron-k2-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("old.disc");
    let _ = std::fs::remove_file(&path);
    let file = || FileStore::open(&path, SyncPolicy::Always, Recovery::Refuse).unwrap();
    {
        // before the rules existed: a done epic with an open child that
        // waits on nothing
        let mut b = Plugins::builder();
        b.add(Plugin {
            schema: Arc::new(Tix::new()),
            ops: vec![],
            rules: RulePack::default(),
        })
        .unwrap();
        let t = boot_with(file(), b.build());
        epic_and_child(&t);
        run(
            &t,
            &agent(),
            json!([
                {"op": "close", "id": "FT-1", "expected_version": "v:1", "resolution": "done"},
                {"op": "update", "id": "FT-2", "expected_version": "v:1", "set": {"status": "waiting"}}
            ]),
            "old",
        );
        t.sync().unwrap();
    }
    let t = boot_with(file(), pack(vec![]));
    // the child still breaks TK-002 (and its epic TK-001), but its subject
    // can change: only new breakage is refused
    run(
        &t,
        &agent(),
        json!([{"op": "update", "id": "FT-2", "expected_version": "v:2", "set": {"title": "Kid"}}]),
        "edit",
    );
    // a new violation on top is still refused
    let r = t
        .plan(
            &agent(),
            &json!([{"op": "create", "kind": "task", "fields": {"title": "New", "status": "waiting"}}]),
            None,
        )
        .unwrap_err();
    assert!(
        r.problems[0].rule.as_deref() == Some("TK-002")
            && r.problems[0]
                .message
                .starts_with("the new task at /ops/0: "),
        "{r:?}"
    );
    let fp = t.rules().fingerprint();
    drop(t);
    // the seal of the last batch carries the set's fingerprint
    let st = disc::load(&file(), &disc_sha256::Sha256Digest).unwrap();
    let seal = st
        .records()
        .iter()
        .rev()
        .find(|r| r.header.kind == disc::SEAL_KIND)
        .unwrap();
    assert_eq!(disc::Seal::decode(&seal.payload).unwrap().rules, fp);
    assert_ne!(fp, [0; 32]);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn a_field_the_owner_set_needs_a_reason_but_is_never_protected() {
    let t = boot(vec![]);
    let o = owner(&t);
    run(
        &t,
        &o,
        json!([{"op": "create", "kind": "task", "fields": {"title": "Owner words", "status": "todo"}}]),
        "o1",
    );
    // an agent's change without a reason is refused
    let r = t
        .plan(
            &agent(),
            &json!([{"op": "update", "id": "FT-1", "expected_version": "v:1", "set": {"title": "Agent words"}}]),
            None,
        )
        .unwrap_err();
    assert_eq!(r.problems.len(), 1, "{r:?}");
    assert_eq!(r.problems[0].code, "not_permitted");
    assert_eq!(r.problems[0].path, "/ops/0/set/title");
    assert!(r.problems[0].rule.as_deref() == Some("KR-001"));
    // with a reason it goes through, and the reason is recorded
    run(
        &t,
        &agent(),
        json!([{"op": "update", "id": "FT-1", "expected_version": "v:1", "set": {"title": "Agent words"}, "reason": "typo in the part name"}]),
        "a1",
    );
    let reason = t.reader().read(|v, _| {
        v.journal
            .values()
            .last()
            .and_then(|j| j.blob.get("reasons").cloned())
    });
    assert_eq!(reason, Some(json!({"0": "typo in the part name"})));
    // the agent set the title now: no reason needed for the next change
    run(
        &t,
        &agent(),
        json!([{"op": "update", "id": "FT-1", "expected_version": "v:2", "set": {"title": "Again"}}]),
        "a2",
    );
    // the status is still the owner's: unsetting it needs a reason too
    let r = t
        .plan(
            &agent(),
            &json!([{"op": "update", "id": "FT-1", "expected_version": "v:3", "unset": ["status"]}]),
            None,
        )
        .unwrap_err();
    assert_eq!(r.problems[0].code, "not_permitted", "{r:?}");
    // the owner never needs one
    run(
        &t,
        &o,
        json!([{"op": "update", "id": "FT-1", "expected_version": "v:3", "set": {"status": "doing"}}]),
        "o2",
    );
}

#[test]
fn cancel_leaves_children_open_unless_asked_and_owner_only_rules_hold() {
    let t = boot(vec![TK_009]);
    epic_and_child(&t);
    let (epic, child) = t.reader().read(|v, _| {
        let e = *v.items.keys().find(|k| v.items[k].kind == "epic").unwrap();
        let c = *v.items.keys().find(|k| v.items[k].kind == "task").unwrap();
        (e, c)
    });
    let c = t.cancel_ops(&[epic], false).unwrap();
    assert_eq!(c.left_open, vec![child]);
    assert_eq!(c.ops.as_array().unwrap().len(), 1);
    // an agent's cancel is an ordinary close, and this rule refuses it
    let r = t.plan(&agent(), &c.ops, None).unwrap_err();
    assert_eq!(r.problems[0].code, "not_permitted", "{r:?}");
    assert!(r.problems[0].rule.as_deref() == Some("TK-009"));
    // the owner's passes; TK-001 is about done epics, so the child stays open
    let o = owner(&t);
    run(&t, &o, c.ops.clone(), "cancel");
    t.reader().read(|v, _| {
        assert_eq!(group_of(&v.items[&epic]), Group::Canceled);
        assert!(v.is_open(child));
    });
    // canceling again is nothing to do; the children can still be closed
    assert!(
        t.cancel_ops(&[epic], false)
            .unwrap()
            .ops
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        t.cancel_ops(&[epic], true)
            .unwrap()
            .ops
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn cancel_can_close_the_children_too() {
    let t = boot(vec![]);
    epic_and_child(&t);
    let epic = t
        .reader()
        .read(|v, _| *v.items.keys().find(|k| v.items[k].kind == "epic").unwrap());
    let c = t.cancel_ops(&[epic], true).unwrap();
    assert!(c.left_open.is_empty());
    assert_eq!(c.ops.as_array().unwrap().len(), 2);
    run(&t, &agent(), c.ops, "cancel-all");
    t.reader().read(|v, _| {
        assert!(v.items.values().all(|i| group_of(i) == Group::Canceled));
    });
    assert_eq!(v(&t, "FT-2"), "v:2");
}

#[test]
fn a_shadow_rule_warns_and_a_broken_rule_refuses() {
    let shadow = Rule {
        id: "TK-010",
        mode: Mode::Shadow,
        gem: "rules/TK-010",
        ..TK_002
    };
    let t = boot_with(MemStore::new(), {
        let mut b = Plugins::builder();
        b.add(Plugin {
            schema: Arc::new(Tix::new()),
            ops: vec![],
            rules: RulePack {
                plugin: "tix",
                rules: vec![shadow],
            },
        })
        .unwrap();
        b.build()
    });
    epic_and_child(&t);
    let p = t
        .plan(
            &agent(),
            &json!([{"op": "update", "id": "FT-2", "expected_version": "v:1", "set": {"status": "waiting"}}]),
            None,
        )
        .unwrap();
    assert!(
        p.planned
            .warnings
            .iter()
            .any(|w| w.code == "shadow_rule" && w.rule.as_deref() == Some("TK-010")),
        "{:?}",
        p.planned.warnings
    );
    assert!(matches!(
        t.apply(&agent(), p.n, "s").unwrap(),
        Done::Applied(_)
    ));

    let broken = Rule {
        id: "TK-011",
        gem: "rules/TK-011",
        check: Check::State(boom),
        watch: Watch {
            kinds: &["*"],
            fields: &["waiting_on"],
            links: &[],
            hop: Hop::None,
        },
        ..TK_002
    };
    let t = boot(vec![broken]);
    epic_and_child(&t);
    let r = t
        .plan(
            &agent(),
            &json!([{"op": "update", "id": "FT-2", "expected_version": "v:1", "set": {"waiting_on": "x"}}]),
            None,
        )
        .unwrap_err();
    assert!(
        r.problems
            .iter()
            .any(|p| p.code == "internal_error" && p.rule.as_deref() == Some("TK-011")),
        "{r:?}"
    );
}

#[test]
fn the_rules_list_names_every_rule_with_its_gem_page() {
    let t = boot(vec![]);
    let ids: Vec<&str> = t.rules().describe().iter().map(|r| r.id).collect();
    assert_eq!(ids, ["AS-001", "KR-001", "TK-001", "TK-002"]);
    assert!(
        t.rules()
            .describe()
            .iter()
            .all(|r| r.gem.starts_with("rules/"))
    );
}

/// An agent's op that changes something the owner set: refused by KR-001
/// without a reason, passes with one.
fn needs_reason<S: disc::Store>(t: &Tron<S>, op: Value, key: &str)
where
    S::Error: std::fmt::Debug,
{
    let r = t.plan(&agent(), &json!([op.clone()]), None).unwrap_err();
    assert_eq!(r.problems.len(), 1, "{op}: {r:?}");
    assert_eq!(r.problems[0].code, "not_permitted", "{op}: {r:?}");
    assert!(r.problems[0].rule.as_deref() == Some("KR-001"), "{r:?}");
    let mut with = op;
    with["reason"] = json!("the owner asked in chat");
    run(t, &agent(), json!([with]), key);
}

#[test]
fn kr001_covers_kind_parent_closed_and_voided() {
    let t = boot(vec![]);
    let o = owner(&t);
    run(
        &t,
        &o,
        json!([
            {"op": "create", "kind": "epic", "as": "$e", "fields": {"title": "E"}},
            {"op": "create", "kind": "task", "parent": "$e", "fields": {"title": "Under the epic"}},
            {"op": "create", "kind": "task", "fields": {"title": "To close"}},
            {"op": "create", "kind": "task", "fields": {"title": "To void"}}
        ]),
        "o1",
    );
    run(
        &t,
        &agent(),
        json!([{"op": "create", "kind": "task", "fields": {"title": "Agent's"}}]),
        "a0",
    );
    run(
        &t,
        &o,
        json!([
            {"op": "close", "id": "FT-3", "expected_version": "v:1", "resolution": "done"},
            {"op": "update", "id": "FT-5", "expected_version": "v:1", "set": {"kind": "epic"}}
        ]),
        "o2",
    );
    // reopen of an owner-closed ticket
    needs_reason(
        &t,
        json!({"op": "reopen", "id": "FT-3", "expected_version": "v:2"}),
        "reopen",
    );
    // void of an owner-created item
    needs_reason(
        &t,
        json!({"op": "void", "id": "FT-4", "expected_version": "v:1"}),
        "void",
    );
    // moving out of an owner-set parent
    needs_reason(
        &t,
        json!({"op": "move", "id": "FT-2", "expected_version": "v:1", "parent": null}),
        "move",
    );
    // changing a kind the owner set (on an item an agent created)
    needs_reason(
        &t,
        json!({"op": "update", "id": "FT-5", "expected_version": "v:2", "set": {"kind": "task"}}),
        "kind",
    );
    // the agent set FT-5's kind now: no reason needed to change it again
    run(
        &t,
        &agent(),
        json!([{"op": "update", "id": "FT-5", "expected_version": "v:3", "set": {"kind": "epic"}}]),
        "kind2",
    );
}

#[test]
fn cancel_of_a_voided_item_is_a_no_op() {
    let t = boot(vec![]);
    epic_and_child(&t);
    run(
        &t,
        &agent(),
        json!([{"op": "void", "id": "FT-2", "expected_version": "v:1"}]),
        "void",
    );
    let child = t
        .reader()
        .read(|v, _| *v.items.keys().find(|k| v.items[k].kind == "task").unwrap());
    let c = t.cancel_ops(&[child], true).unwrap();
    assert!(c.ops.as_array().unwrap().is_empty());
    assert!(t.cancel_ops(&[u64::MAX >> 8], false).is_err());
}

#[test]
fn kr001_covers_closing_what_the_owner_created_and_removing_the_owners_links() {
    let t = boot(vec![]);
    let o = owner(&t);
    run(
        &t,
        &o,
        json!([
            {"op": "create", "kind": "asset", "as": "$a", "fields": {"title": "Pump"}},
            {"op": "create", "kind": "task", "fields": {"title": "Owner's"}, "links": [{"type": "about", "to": "$a"}]},
            {"op": "create", "kind": "task", "fields": {"title": "Second"}}
        ]),
        "o1",
    );
    // adding a new link needs no reason, even on the owner's item
    run(
        &t,
        &agent(),
        json!([{"op": "link", "from": "FT-2", "type": "about", "to": "AS-1"}]),
        "link",
    );
    // removing the agent's own link needs none either
    run(
        &t,
        &agent(),
        json!([{"op": "unlink", "id": "FT-2", "type": "about", "to": "AS-1"}]),
        "unlink-own",
    );
    // removing a link the owner made does (it is also how a link is changed)
    needs_reason(
        &t,
        json!({"op": "unlink", "id": "FT-1", "type": "about", "to": "AS-1"}),
        "unlink-owners",
    );
    // closing a ticket the owner created (and so left open)
    needs_reason(
        &t,
        json!({"op": "close", "id": "FT-2", "expected_version": "v:1", "resolution": "done"}),
        "close",
    );
}

/// RL-59: Flynn editing, on the Portal, a field he set there is never asked
/// for a reason. The same edit from an agent is refused by KR-001 (RL-70), and
/// so is a person on another door.
#[test]
fn a_portal_person_may_change_his_own_field_without_a_reason_an_agent_may_not() {
    let t = boot(vec![]);
    let flynn = Principal::web_human("flynn", "portal:1");
    run(
        &t,
        &flynn,
        json!([{"op": "create", "kind": "task", "fields": {"title": "Flynn words", "status": "todo"}}]),
        "p1",
    );
    // an agent's change without a reason is refused
    let r = t
        .plan(
            &agent(),
            &json!([{"op": "update", "id": "FT-1", "expected_version": "v:1", "set": {"title": "Agent words"}}]),
            None,
        )
        .unwrap_err();
    assert_eq!(r.problems.len(), 1, "{r:?}");
    assert!(r.problems[0].rule.as_deref() == Some("KR-001"), "{r:?}");
    // so is the same role on another door (a person's Mac app is not the Portal)
    let mac = Principal::human("flynn", "mac:1");
    let r = t
        .plan(
            &mac,
            &json!([{"op": "update", "id": "FT-1", "expected_version": "v:1", "set": {"title": "Mac words"}}]),
            None,
        )
        .unwrap_err();
    assert!(r.problems[0].rule.as_deref() == Some("KR-001"), "{r:?}");
    // the Portal person edits his own words with no reason, and it applies
    run(
        &t,
        &flynn,
        json!([{"op": "update", "id": "FT-1", "expected_version": "v:1", "set": {"title": "Flynn edits"}}]),
        "p2",
    );
}

/// A ledger as written before FT-1583: FT-2 sits under FT-1, and FT-1 was
/// moved under FT-2.
fn looped_ledger() -> MemStore {
    let mut store = MemStore::new();
    let mut state = disc::load(&store, &disc_sha256::Sha256Digest).unwrap();
    let mk = |kind: u16, sv: u16, stream: u64, sver: u32, mut body: Value| {
        body["m"] = json!({"rc":1,"t":7,"agent":"old","session":"s"});
        disc::Draft {
            kind,
            sv,
            stream,
            sver,
            label: disc::LABEL_AI_GUESS,
            credential: false,
            basis: None,
            payload: serde_json::to_vec(&body).unwrap(),
        }
    };
    let created = |kind: &str, parent: Value| json!({"e":"created","kind":kind,"prefix":"FT","fields":{"title":"t"},"parent":parent,"links":[]});
    let drafts = [
        mk(16, 2, 1, 1, created("epic", json!(null))),
        mk(16, 2, 2, 1, created("task", json!(1))),
        mk(18, 1, 1, 2, json!({"e":"moved","from":null,"to":2})),
    ];
    let ctx = disc::Ctx {
        t_src: 0,
        tsrc: 1,
        ceiling: disc::LABEL_AI_GUESS,
        rules: [0; 32],
        steps: drafts.len() as u8,
        signer: 0,
    };
    disc::append_in_place(&mut state, &drafts, &ctx, &disc_sha256::Sha256Digest).unwrap();
    disc::persist_new(&mut store, &state).unwrap();
    store
}

/// Runs `f` on its own thread, so a walk that never ends fails the test
/// instead of hanging the run.
fn ends(f: impl FnOnce() + Send + 'static) {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        f();
        let _ = tx.send(());
    });
    rx.recv_timeout(std::time::Duration::from_secs(30))
        .expect("the walk did not end, or an assertion above failed");
}

#[test]
fn a_cancel_on_a_parent_loop_ends() {
    ends(|| {
        let t = boot_with(looped_ledger(), pack(vec![]));
        let c = t.cancel_ops(&[1], false).unwrap();
        assert_eq!(c.left_open, [2]);
        assert_eq!(c.ops.as_array().unwrap().len(), 1);
        let c = t.cancel_ops(&[1], true).unwrap();
        assert!(c.left_open.is_empty());
        assert_eq!(c.ops.as_array().unwrap().len(), 2);
    });
}
