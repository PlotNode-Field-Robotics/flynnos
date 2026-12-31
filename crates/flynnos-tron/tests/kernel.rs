//! K-1 acceptance: caps on plugin ops (role and kind), owner only through a
//! verified proof, reasons carried with the change, the kernel's checks at
//! start, and idempotency across a real restart.

use disc_store_file::{FileStore, MemStore, Recovery, SyncPolicy};
use flynnos_items::schema::{FieldSpec, FieldType, KindSpec, LinkType, Problem};
use flynnos_items::store::{CounterRng, ItemStore, Rng};
use flynnos_items::{ManualClock, Schema, TestSchema};
use flynnos_tron::{
    Done, OpCtx, OpSpec, OwnerProof, OwnerVerifier, Plugin, Plugins, Principal, Role, RulePack,
    Tron, TronConfig,
};
use serde_json::{Value, json};
use std::sync::Arc;

/// A tiny plugin: questions (`QA-n`) the owner answers.
struct Questions(Vec<KindSpec>);

impl Questions {
    fn new() -> Self {
        Questions(vec![KindSpec {
            name: "question".into(),
            prefix: "QA".into(),
            parent_kinds: vec![],
            fields: vec![
                FieldSpec::new("title", FieldType::Text { max: 200 }, true, ""),
                FieldSpec::new("answer", FieldType::Text { max: 200 }, false, ""),
                FieldSpec::new("flag", FieldType::Text { max: 20 }, false, ""),
            ],
        }])
    }
}

impl Schema for Questions {
    fn name(&self) -> &str {
        "questions-test/1"
    }
    fn kinds(&self) -> &[KindSpec] {
        &self.0
    }
    fn link_types(&self) -> &[LinkType] {
        &[]
    }
    fn summary_fields(&self) -> &[&str] {
        &["title"]
    }
}

fn answer(_: &OpCtx<'_>, op: &Value) -> Result<Value, Vec<Problem>> {
    Ok(
        json!({"op": "update", "id": op["id"], "expected_version": op["expected_version"], "set": {"answer": op["text"]}}),
    )
}

fn flag(_: &OpCtx<'_>, op: &Value) -> Result<Value, Vec<Problem>> {
    Ok(
        json!({"op": "update", "id": op["id"], "expected_version": op["expected_version"], "set": {"flag": "flagged"}}),
    )
}

fn plugins() -> Plugins {
    plugins_from(TestSchema::default())
}

/// The test plugins over `base` (the default, or one with quick capture on).
fn plugins_from(base: TestSchema) -> Plugins {
    let mut b = Plugins::builder();
    b.add(Plugin {
        schema: Arc::new(base),
        ops: vec![],
        rules: RulePack::default(),
    })
    .unwrap();
    b.add(Plugin {
        schema: Arc::new(Questions::new()),
        ops: vec![
            OpSpec {
                op: "answer",
                kinds: &["question"],
                roles: &[Role::Owner],
                handler: answer,
            },
            OpSpec {
                op: "flag",
                kinds: &["question"],
                roles: Role::ALL,
                handler: flag,
            },
        ],
        rules: RulePack::default(),
    })
    .unwrap();
    b.build()
}

/// Accepts the one signature `b"ok"` from key `owner-key`.
struct TestVerifier;
impl OwnerVerifier for TestVerifier {
    fn verify(&self, session: &str, p: &OwnerProof) -> bool {
        p.key_id == "owner-key" && p.signature == b"ok" && p.signed == session.as_bytes()
    }
}

fn boot<S: disc::Store>(s: S) -> Tron<S>
where
    S::Error: std::fmt::Debug,
{
    boot_with(s, plugins())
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

fn applied<T: std::fmt::Debug>(d: Done<T>) -> T {
    match d {
        Done::Applied(t) => t,
        other => panic!("{other:?}"),
    }
}

fn run<S: disc::Store>(t: &Tron<S>, who: &Principal, ops: Value, key: &str)
where
    S::Error: std::fmt::Debug,
{
    let p = t.plan(who, &ops, None).unwrap();
    applied(t.apply(who, p.n, key).unwrap());
}

fn seed<S: disc::Store>(t: &Tron<S>)
where
    S::Error: std::fmt::Debug,
{
    run(
        t,
        &Principal::mcp("a", "s"),
        json!([
            {"op": "create", "kind": "question", "fields": {"title": "Which panel?"}},
            {"op": "create", "kind": "task", "fields": {"title": "Fit it", "description": "d"}}
        ]),
        "seed",
    );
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

#[test]
fn an_agent_plan_of_an_owner_only_op_is_not_permitted() {
    let t = boot(MemStore::new());
    seed(&t);
    let agent = Principal::mcp("a", "s");
    let r = t
        .plan(
            &agent,
            &json!([{"op": "answer", "id": "QA-1", "expected_version": "v:1", "text": "the 400 W one"}]),
            None,
        )
        .unwrap_err();
    assert_eq!(r.problems.len(), 1, "{r:?}");
    assert_eq!(r.problems[0].code, "not_permitted");
    assert_eq!(r.problems[0].path, "/ops/0/op");
    // an op open to every role passes for the same agent
    run(
        &t,
        &agent,
        json!([{"op": "flag", "id": "QA-1", "expected_version": "v:1"}]),
        "flag-1",
    );
    // the owner may answer; the plugin op became an ordinary update
    let o = owner(&t);
    assert_eq!(o.role(), Role::Owner);
    run(
        &t,
        &o,
        json!([{"op": "answer", "id": "QA-1", "expected_version": "v:2", "text": "the 400 W one"}]),
        "answer-1",
    );
    t.reader().read(|v, _| {
        let q = v.items.values().find(|i| i.kind == "question").unwrap();
        assert_eq!(q.fields["answer"], "the 400 W one");
        assert_eq!(q.fields["flag"], "flagged");
    });
}

#[test]
fn an_op_on_a_kind_no_plugin_registered_it_for_is_not_supported() {
    let t = boot(MemStore::new());
    seed(&t);
    let o = owner(&t);
    // FT-1 is a task: `answer` is registered for questions only
    let r = t
        .plan(
            &o,
            &json!([{"op": "answer", "id": "FT-1", "text": "x"}]),
            None,
        )
        .unwrap_err();
    assert_eq!(r.problems[0].code, "not_supported", "{r:?}");
    // a kind no plugin owns at all
    let r = t
        .plan(&o, &json!([{"op": "flag", "kind": "widget"}]), None)
        .unwrap_err();
    assert_eq!(r.problems[0].code, "not_supported", "{r:?}");
    // caps run before the handler and the planner: nothing else is reported
    assert_eq!(r.problems.len(), 1);
}

#[test]
fn owner_only_through_a_verified_proof_and_never_over_mcp() {
    let t = boot(MemStore::new());
    let good = OwnerProof {
        key_id: "owner-key".into(),
        signed: b"s".to_vec(),
        signature: b"ok".to_vec(),
    };
    let bad = OwnerProof {
        signature: b"forged".to_vec(),
        ..good.clone()
    };
    assert!(t.owner(&Principal::cli("x", "s"), &bad).is_none());
    assert!(t.owner(&Principal::mcp("owner", "s"), &good).is_none());
    assert!(
        t.owner(&Principal::connector("conn:x", "s"), &good)
            .is_none()
    );
    assert_eq!(
        t.owner(&Principal::web("x", "s"), &good).unwrap().role(),
        Role::Owner
    );
    // with no verifier configured, nobody is the owner
    let plain = Tron::boot(
        MemStore::new(),
        plugins(),
        TronConfig::default(),
        Arc::new(ManualClock::new(1)),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    assert!(plain.owner(&Principal::cli("x", "s"), &good).is_none());
}

#[test]
fn a_reason_travels_with_the_change_and_a_bad_one_is_refused() {
    let t = boot(MemStore::new());
    seed(&t);
    let a = Principal::mcp("a", "s");
    run(
        &t,
        &a,
        json!([{"op": "update", "id": "FT-1", "expected_version": "v:1", "set": {"title": "Fit it today"}, "reason": "the owner asked in chat"}]),
        "why-1",
    );
    t.reader().read(|v, _| {
        let j = v.journal.values().last().unwrap();
        assert_eq!(j.blob.at("reasons")["0"], "the owner asked in chat");
    });
    let r = t
        .plan(
            &a,
            &json!([{"op": "update", "id": "FT-1", "expected_version": "v:2", "set": {"title": "x"}, "reason": "  "}]),
            None,
        )
        .unwrap_err();
    assert_eq!(r.problems[0].path, "/ops/0/reason");
    // without reasons the journal record is as before
    run(
        &t,
        &a,
        json!([{"op": "update", "id": "FT-1", "expected_version": "v:2", "set": {"title": "y"}}]),
        "why-2",
    );
    t.reader().read(|v, _| {
        assert!(
            v.journal
                .values()
                .last()
                .unwrap()
                .blob
                .get("reasons")
                .is_none()
        )
    });
}

/// What history would show for `FT-n` on the write `rc`: its reasons.
fn reasons_on<S: disc::Store>(t: &Tron<S>, n: u64) -> Vec<String>
where
    S::Error: std::fmt::Debug,
{
    let id = flynnos_items::ids::make_id("FT", n).unwrap();
    t.reader().read(|v, _| {
        let rc = v.items[&id].history.last().unwrap().meta.rc;
        flynnos_items::store::reasons_of(&v.journal[&rc].blob.parse(), id)
    })
}

#[test]
fn a_reason_on_one_op_is_recorded_on_that_ops_items_only() {
    // FT-347: one op with a reason among several; the others show none
    let t = boot(MemStore::new());
    seed(&t);
    run(
        &t,
        &Principal::mcp("a", "s"),
        json!([{"op": "create", "kind": "task", "fields": {"title": "Second", "description": "d"}}]),
        "second-task",
    );
    let a = Principal::mcp("a", "s");
    run(
        &t,
        &a,
        json!([
            {"op": "update", "id": "FT-2", "expected_version": "v:1", "set": {"title": "Fit it now"}},
            {"op": "tag", "id": "FT-1", "tags": ["dash"], "reason": "group dashboard display bugs"},
            {"op": "create", "kind": "task", "fields": {"title": "New one", "description": "d"}}
        ]),
        "per-op-1",
    );
    assert_eq!(reasons_on(&t, 1), vec!["group dashboard display bugs"]);
    assert!(reasons_on(&t, 2).is_empty());
    assert!(reasons_on(&t, 3).is_empty());
    // a reason on a create lands on the new item
    run(
        &t,
        &a,
        json!([
            {"op": "update", "id": "FT-2", "expected_version": "v:2", "set": {"title": "Again"}},
            {"op": "create", "kind": "task", "fields": {"title": "Another", "description": "d"}, "reason": "split out"}
        ]),
        "per-op-2",
    );
    assert!(reasons_on(&t, 2).is_empty());
    assert_eq!(reasons_on(&t, 4), vec!["split out"]);
}

#[test]
fn every_op_that_gave_a_reason_keeps_its_own() {
    let t = boot(MemStore::new());
    seed(&t);
    run(
        &t,
        &Principal::mcp("a", "s"),
        json!([{"op": "create", "kind": "task", "fields": {"title": "Second", "description": "d"}}]),
        "second-task",
    );
    let a = Principal::mcp("a", "s");
    // the same reason on every op: each item shows it
    run(
        &t,
        &a,
        json!([
            {"op": "update", "id": "FT-1", "expected_version": "v:1", "set": {"title": "One"}, "reason": "tidy up"},
            {"op": "update", "id": "FT-2", "expected_version": "v:1", "set": {"title": "Two"}, "reason": "tidy up"}
        ]),
        "all-same",
    );
    assert_eq!(reasons_on(&t, 1), vec!["tidy up"]);
    assert_eq!(reasons_on(&t, 2), vec!["tidy up"]);
    // different reasons: each item shows its own
    run(
        &t,
        &a,
        json!([
            {"op": "update", "id": "FT-1", "expected_version": "v:2", "set": {"title": "A"}, "reason": "first"},
            {"op": "update", "id": "FT-2", "expected_version": "v:2", "set": {"title": "B"}, "reason": "second"}
        ]),
        "all-diff",
    );
    assert_eq!(reasons_on(&t, 1), vec!["first"]);
    assert_eq!(reasons_on(&t, 2), vec!["second"]);
}

#[test]
fn a_record_from_before_per_op_reasons_still_reads_as_it_did() {
    // P11: no `reasons_at` means the old rule, every reason on every item
    let old = json!({"reasons": {"0": "old one", "2": "old two"}});
    let id = flynnos_items::ids::make_id("FT", 9).unwrap();
    let mut got = flynnos_items::store::reasons_of(&old, id);
    got.sort();
    assert_eq!(got, vec!["old one", "old two"]);
    let new = json!({"reasons": {"0": "x", "2": "y"}, "reasons_at": {"FT-9": [2]}});
    assert_eq!(flynnos_items::store::reasons_of(&new, id), vec!["y"]);
    assert!(flynnos_items::store::reasons_of(&new, 1).is_empty());
}

#[test]
fn idempotency_survives_a_restart() {
    let dir = std::env::temp_dir().join(format!("flynnos-tron-k1-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("ledger.disc");
    let _ = std::fs::remove_file(&path);
    let file = || FileStore::open(&path, SyncPolicy::Always, Recovery::Refuse).unwrap();
    let a = Principal::mcp("a", "s1");
    let (rc, head) = {
        let t = boot(file());
        seed(&t);
        let p = t
            .plan(&a, &json!([{"op": "update", "id": "FT-1", "expected_version": "v:1", "set": {"title": "z"}}]), None)
            .unwrap();
        let ok = applied(t.apply(&a, p.n, "once").unwrap());
        let c = applied(
            t.comment(
                &a,
                ok.committed.touched.keys().next().copied().unwrap(),
                "hi",
                "c-once",
            )
            .unwrap(),
        );
        t.sync().unwrap();
        (c.no, t.reader().head())
    };
    // a new process, a new session label: the same agent's keys still hold
    let t = boot(file());
    let a2 = Principal::mcp("a", "s2");
    let item = t
        .reader()
        .read(|v, _| *v.items.keys().find(|k| v.items[k].kind == "task").unwrap());
    match t.comment(&a2, item, "hi", "c-once").unwrap() {
        Done::Replay { rc: r, .. } => assert_eq!(r, rc),
        other => panic!("{other:?}"),
    }
    assert!(matches!(
        t.comment(&a2, item, "something else", "c-once").unwrap(),
        Done::Reused { .. }
    ));
    assert_eq!(t.reader().head(), head, "a replay writes nothing");
    assert!(t.key_known_after_restart("a", "once"));
    let _ = std::fs::remove_file(&path);
}

#[test]
fn the_kernel_takes_only_its_own_store_and_schema() {
    let p = plugins();
    let (r1, _w1) = ItemStore::open_for_tests(
        MemStore::new(),
        p.schema().clone(),
        Arc::new(ManualClock::new(1)),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    let (_r2, w2) = ItemStore::open_for_tests(
        MemStore::new(),
        p.schema().clone(),
        Arc::new(ManualClock::new(1)),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    let e = Tron::open(
        r1,
        w2,
        p,
        TronConfig::default(),
        Arc::new(CounterRng::default()),
    );
    assert!(matches!(e, Err(flynnos_tron::OpenErr::NotOneStore)));
    let (r, w) = ItemStore::open_for_tests(
        MemStore::new(),
        Arc::new(TestSchema::default()),
        Arc::new(ManualClock::new(1)),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    let e = Tron::open(
        r,
        w,
        plugins(),
        TronConfig::default(),
        Arc::new(CounterRng::default()),
    );
    assert!(matches!(e, Err(flynnos_tron::OpenErr::SchemaMismatch)));
}

#[test]
fn registration_refuses_clashing_ops_and_rules() {
    let q = || -> Arc<dyn Schema> { Arc::new(Questions::new()) };
    let op = |name: &'static str, kinds: &'static [&'static str]| OpSpec {
        op: name,
        kinds,
        roles: Role::ALL,
        handler: flag,
    };
    // a core op name
    let mut b = Plugins::builder();
    assert!(
        b.add(Plugin {
            schema: q(),
            ops: vec![op("close", &["question"])],
            rules: RulePack::default()
        })
        .is_err()
    );
    // a kind the plugin does not own
    let mut b = Plugins::builder();
    assert!(
        b.add(Plugin {
            schema: q(),
            ops: vec![op("flag", &["task"])],
            rules: RulePack::default()
        })
        .is_err()
    );
    // the same op twice for one kind
    let mut b = Plugins::builder();
    assert!(
        b.add(Plugin {
            schema: q(),
            ops: vec![op("flag", &["question"]), op("flag", &["question"])],
            rules: RulePack::default()
        })
        .is_err()
    );
    // a duplicate rule id
    let rule = flynnos_tron::Rule {
        id: "QA-001",
        gem: "rules/QA-001",
        ..flynnos_tron::clu::KR_001
    };
    let mut b = Plugins::builder();
    assert!(
        b.add(Plugin {
            schema: q(),
            ops: vec![],
            rules: RulePack {
                plugin: "qa",
                rules: vec![rule.clone(), rule]
            }
        })
        .is_err()
    );
}

#[test]
fn another_principal_cannot_cancel_a_plan() {
    // #133: a foreign apply is NotFound and leaves the plan for its owner
    let t = boot(MemStore::new());
    seed(&t);
    let ops =
        json!([{"op": "update", "id": "FT-1", "expected_version": "v:1", "set": {"title": "b"}}]);
    let a1 = Principal::cli("x", "s1");
    let p = t.plan(&a1, &ops, None).unwrap();
    for other in [
        Principal::cli("x", "s2"),
        Principal::cli("y", "s1"),
        Principal::web("x", "s1"),
    ] {
        assert!(matches!(
            t.apply(&other, p.n, "k-other"),
            Err(flynnos_tron::ApplyErr::NotFound)
        ));
    }
    applied(t.apply(&a1, p.n, "k-owner").unwrap());
}

#[test]
fn a_plan_is_bound_to_its_whole_principal_and_ids_are_not_sequential() {
    let t = boot(MemStore::new());
    seed(&t);
    let ops =
        json!([{"op": "update", "id": "FT-1", "expected_version": "v:1", "set": {"title": "b"}}]);
    let a1 = Principal::cli("x", "s1");
    let p = t.plan(&a1, &ops, None).unwrap();
    // same agent, other session
    assert!(matches!(
        t.apply(&Principal::cli("x", "s2"), p.n, "k1"),
        Err(flynnos_tron::ApplyErr::NotFound)
    ));
    let p = t.plan(&a1, &ops, None).unwrap();
    // same agent and session, other channel
    assert!(matches!(
        t.apply(&Principal::web("x", "s1"), p.n, "k2"),
        Err(flynnos_tron::ApplyErr::NotFound)
    ));
    let p = t.plan(&a1, &ops, None).unwrap();
    // same agent, session and channel, other role (the owner)
    let proof = OwnerProof {
        key_id: "owner-key".into(),
        signed: b"s1".to_vec(),
        signature: b"ok".to_vec(),
    };
    let o = t.owner(&a1, &proof).unwrap();
    assert!(matches!(
        t.apply(&o, p.n, "k3"),
        Err(flynnos_tron::ApplyErr::NotFound)
    ));
    let p = t.plan(&a1, &ops, None).unwrap();
    let q = t.plan(&a1, &ops, None).unwrap();
    assert!(q.n != p.n + 1 && p.n != q.n + 1, "{} {}", p.n, q.n);
    applied(t.apply(&a1, p.n, "k4").unwrap());
}

#[test]
fn the_plugin_op_a_change_was_written_as_is_recorded() {
    let t = boot(MemStore::new());
    seed(&t);
    run(
        &t,
        &Principal::mcp("a", "s"),
        json!([{"op": "flag", "id": "QA-1", "expected_version": "v:1"}]),
        "flag-rec",
    );
    t.reader().read(|v, _| {
        let j = v.journal.values().last().unwrap();
        assert_eq!(j.blob.at("plugin_ops")["0"], "flag");
    });
}

#[test]
fn only_the_kernel_key_opens_a_store_for_writing() {
    struct KernelKey;
    let e = ItemStore::open(
        KernelKey,
        MemStore::new(),
        Arc::new(TestSchema::default()),
        Arc::new(ManualClock::new(1)),
        Arc::new(CounterRng::default()),
    );
    assert!(e.is_err());
}

/// A random source stuck at zero.
struct Zeros;
impl Rng for Zeros {
    fn fill(&self, buf: &mut [u8]) {
        buf.fill(0);
    }
}

#[test]
fn a_stuck_random_source_refuses_a_plan_instead_of_hanging() {
    let t = Tron::boot(
        MemStore::new(),
        plugins(),
        TronConfig::default(),
        Arc::new(ManualClock::new(1_000)),
        Arc::new(Zeros),
    )
    .unwrap();
    let e = t
        .plan(
            &Principal::mcp("a", "s"),
            &json!([{"op": "create", "kind": "task", "fields": {"title": "t"}}]),
            None,
        )
        .unwrap_err();
    assert_eq!(e.problems.len(), 1);
    assert_eq!(e.problems[0].code, "unavailable");
}

#[test]
fn inline_apply_records_a_reason_on_capture_and_create() {
    // capture needs a model with a capture kind: the test schema's, turned on
    let t = boot_with(
        MemStore::new(),
        plugins_from(TestSchema::default().with_capture()),
    );
    seed(&t);
    let a = Principal::mcp("a", "s");
    let ops = json!([{"op": "capture", "title": "an idea", "reason": "asked in chat"}]);
    let made = match t.apply_inline(&a, &ops, "inline-why-1").unwrap() {
        Done::Applied(c) => c.committed.created[0].0,
        other => panic!("{other:?}"),
    };
    t.reader().read(|v, _| {
        let j = v.journal.values().last().unwrap();
        assert_eq!(j.blob.at("reasons")["0"], "asked in chat");
    });
    // and it is what history shows for the new item
    let shown = t.reader().read(|v, _| {
        let rc = v.items[&made].history.last().unwrap().meta.rc;
        flynnos_items::store::reasons_of(&v.journal[&rc].blob.parse(), made)
    });
    assert_eq!(shown, vec!["asked in chat"]);
    // a blank reason is still refused, at the op's reason
    let bad = json!([{"op": "capture", "title": "another", "reason": "  "}]);
    match t.apply_inline(&a, &bad, "inline-why-2") {
        Err(flynnos_tron::ApplyErr::Refused(r)) => {
            assert_eq!(r.problems[0].path, "/ops/0/reason")
        }
        _ => panic!("blank reason should be refused"),
    }
}

/// Plan numbers that count down, so the newest plan has the lowest one.
struct Falling(std::sync::atomic::AtomicU64);
impl Rng for Falling {
    fn fill(&self, buf: &mut [u8]) {
        let n = self.0.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        let bytes = n.to_be_bytes();
        for (b, x) in buf.iter_mut().rev().zip(bytes.iter().rev()) {
            *b = *x;
        }
    }
}

fn falling(clock: &Arc<ManualClock>) -> Tron<MemStore> {
    Tron::boot(
        MemStore::new(),
        plugins(),
        TronConfig::default(),
        clock.clone(),
        Arc::new(Falling(std::sync::atomic::AtomicU64::new(1_000_000))),
    )
    .unwrap()
}

/// One plan, a millisecond after the last.
fn next_plan(t: &Tron<MemStore>, clock: &ManualClock, who: &Principal) -> u64 {
    clock.advance(1);
    let title = format!("plan at {}", flynnos_items::store::Clock::now_ms(clock));
    t.plan(
        who,
        &json!([{"op": "create", "kind": "task", "fields": {"title": title}}]),
        None,
    )
    .unwrap()
    .n
}

#[test]
fn a_full_plan_table_drops_the_oldest_plan_not_the_lowest_number() {
    let clock = Arc::new(ManualClock::new(1_000));
    let t = falling(&clock);
    let a = Principal::mcp("a", "s");
    // 33 are held before the 34th makes room
    let n: Vec<u64> = (0..34).map(|_| next_plan(&t, &clock, &a)).collect();
    assert!(n.windows(2).all(|w| w[1] < w[0]), "newer numbers are lower");
    assert!(matches!(
        t.apply(&a, n[0], "evicted-1"),
        Err(flynnos_tron::ApplyErr::NotFound)
    ));
    for (i, key) in [(1, "second-oldest"), (32, "recent-one"), (33, "newest-one")] {
        applied(t.apply(&a, n[i], key).unwrap());
    }
}

#[test]
fn an_expired_plan_makes_room_before_any_live_one() {
    let clock = Arc::new(ManualClock::new(1_000));
    let t = falling(&clock);
    let a = Principal::mcp("a", "s");
    let first = next_plan(&t, &clock, &a);
    clock.advance(flynnos_tron::PLAN_TTL_MS / 2);
    let live: Vec<u64> = (0..32).map(|_| next_plan(&t, &clock, &a)).collect();
    clock.advance(flynnos_tron::PLAN_TTL_MS / 2);
    let newest = next_plan(&t, &clock, &a);
    assert!(matches!(
        t.apply(&a, first, "expired-1"),
        Err(flynnos_tron::ApplyErr::NotFound)
    ));
    applied(t.apply(&a, live[0], "oldest-live").unwrap());
    applied(t.apply(&a, newest, "newest-one").unwrap());
}

/// A random source that always draws the number the test last set.
struct Fixed(std::sync::atomic::AtomicU64);
impl Rng for Fixed {
    fn fill(&self, buf: &mut [u8]) {
        let n = self.0.load(std::sync::atomic::Ordering::SeqCst);
        for (b, x) in buf.iter_mut().rev().zip(n.to_be_bytes().iter().rev()) {
            *b = *x;
        }
    }
}

#[test]
fn a_full_plan_table_drops_by_creation_order_after_the_clock_steps_back() {
    let clock = Arc::new(ManualClock::new(1_000_000));
    let t = falling(&clock);
    let a = Principal::mcp("a", "s");
    let mut n: Vec<u64> = (0..17).map(|_| next_plan(&t, &clock, &a)).collect();
    // the newer plans now expire before the older ones
    clock.advance(-60_000);
    n.extend((0..17).map(|_| next_plan(&t, &clock, &a)));
    assert!(matches!(
        t.apply(&a, n[0], "evicted-1"),
        Err(flynnos_tron::ApplyErr::NotFound)
    ));
    for (i, key) in [(1, "second-oldest"), (17, "first-after-step")] {
        applied(t.apply(&a, n[i], key).unwrap());
    }
}

#[test]
fn a_retired_plan_number_is_never_drawn_again() {
    let clock = Arc::new(ManualClock::new(1_000));
    let rng = Arc::new(Fixed(std::sync::atomic::AtomicU64::new(7)));
    let t = Tron::boot(
        MemStore::new(),
        plugins(),
        TronConfig::default(),
        clock.clone(),
        rng.clone(),
    )
    .unwrap();
    let a = Principal::mcp("a", "s");
    let ops = json!([{"op": "create", "kind": "task", "fields": {"title": "one"}}]);
    assert_eq!(t.plan(&a, &ops, None).unwrap().n, 7);
    // expired, then pruned by the next plan
    clock.advance(flynnos_tron::PLAN_TTL_MS + 1);
    assert!(t.plan(&a, &ops, None).is_err(), "7 came back");
    rng.0.store(8, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(t.plan(&a, &ops, None).unwrap().n, 8);
}
