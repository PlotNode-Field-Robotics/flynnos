//! Tickets view round 2 (F-021), through TRON: per-field re-plan of stale
//! writes (#110), `answer` clears the wait on the owner (#111), and the
//! owner's release of any claim without its token (#112). Synthetic data
//! only.

use disc_store_file::{FileStore, MemStore, Recovery, SyncPolicy};
use flynnos_items::model::Event;
use flynnos_items::schema::{FieldSpec, FieldType, KindSpec, LinkType, Questions};
use flynnos_items::store::{CounterRng, Failure};
use flynnos_items::{ManualClock, Presented, Refused, Schema};
use flynnos_tron::{
    ApplyErr, ApplyOk, Done, OwnerProof, OwnerVerifier, PlanOut, Plugins, Principal, Tron,
    TronConfig,
};
use serde_json::{Value, json};
use std::sync::Arc;

// ------------------------------------------------------------------ model

/// A small ticket model: tasks and chores that can wait, and questions.
struct Tickets(Vec<KindSpec>, Vec<LinkType>);

fn ticket(name: &str) -> KindSpec {
    KindSpec {
        name: name.into(),
        prefix: "FT".into(),
        parent_kinds: vec!["task".into()],
        fields: vec![
            FieldSpec::new("title", FieldType::Text { max: 200 }, true, ""),
            FieldSpec::new(
                "status",
                FieldType::Enum(
                    ["backlog", "todo", "doing", "waiting", "done"]
                        .map(String::from)
                        .to_vec(),
                ),
                false,
                "",
            ),
            FieldSpec::new("priority", FieldType::Int { min: 0, max: 4 }, false, ""),
            FieldSpec::new("planned", FieldType::Text { max: 40 }, false, ""),
            FieldSpec::new("body", FieldType::Text { max: 4000 }, false, ""),
            FieldSpec::new("waiting_on", FieldType::Text { max: 80 }, false, ""),
            FieldSpec::new(
                "tags",
                FieldType::TextList {
                    max_items: 20,
                    max_len: 40,
                },
                false,
                "",
            ),
        ],
    }
}

impl Tickets {
    fn new() -> Self {
        let question = KindSpec {
            name: "question".into(),
            prefix: "FT".into(),
            parent_kinds: vec![],
            fields: vec![
                FieldSpec::new("title", FieldType::Text { max: 200 }, true, ""),
                FieldSpec::new(
                    "status",
                    FieldType::Enum(
                        ["open", "asked", "answered", "dropped"]
                            .map(String::from)
                            .to_vec(),
                    ),
                    false,
                    "",
                ),
                FieldSpec::new(
                    "choices",
                    FieldType::TextList {
                        max_items: 8,
                        max_len: 200,
                    },
                    false,
                    "",
                ),
                FieldSpec::new("recommendation", FieldType::Text { max: 500 }, false, ""),
                FieldSpec::new("answer", FieldType::Text { max: 8000 }, false, ""),
            ],
        };
        Tickets(
            vec![ticket("task"), ticket("chore"), question],
            vec![
                LinkType {
                    name: "blocks".into(),
                    acyclic: true,
                    description: "from must finish before to can start".into(),
                },
                LinkType {
                    name: "relates".into(),
                    acyclic: false,
                    description: "loose relation".into(),
                },
            ],
        )
    }
}

impl Schema for Tickets {
    fn name(&self) -> &str {
        "tickets-f021-test/1"
    }
    fn kinds(&self) -> &[KindSpec] {
        &self.0
    }
    fn link_types(&self) -> &[LinkType] {
        &self.1
    }
    fn summary_fields(&self) -> &[&str] {
        &["title", "status"]
    }
    fn questions(&self) -> Option<Questions> {
        Some(Questions {
            kind: "question".into(),
            asked: "asked".into(),
            answered: "answered".into(),
        })
    }
}

/// Accepts the one signature `b"ok"` from key `owner-key`.
struct TestVerifier;
impl OwnerVerifier for TestVerifier {
    fn verify(&self, session: &str, p: &OwnerProof) -> bool {
        p.key_id == "owner-key" && p.signature == b"ok" && p.signed == session.as_bytes()
    }
}

fn boot<S: disc::Store>(s: S) -> (Tron<S>, Arc<ManualClock>)
where
    S::Error: std::fmt::Debug,
{
    let clock = Arc::new(ManualClock::new(1_000));
    let t = Tron::boot(
        s,
        Plugins::schema_only(Arc::new(Tickets::new())),
        TronConfig {
            owner_verifier: Some(Arc::new(TestVerifier)),
            exporter: None,
            devices: None,
        },
        clock.clone(),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    (t, clock)
}

fn mem() -> (Tron<MemStore>, Arc<ManualClock>) {
    boot(MemStore::new())
}

fn agent() -> Principal {
    Principal::mcp("claude", "s1")
}

/// The owner: a CLI caller whose owner proof TRON verified.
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

fn applied<T: std::fmt::Debug>(d: Done<T>) -> T {
    match d {
        Done::Applied(t) => t,
        other => panic!("{other:?}"),
    }
}

fn plan<S: disc::Store>(t: &Tron<S>, who: &Principal, ops: Value) -> PlanOut
where
    S::Error: std::fmt::Debug,
{
    t.plan(who, &ops, None)
        .unwrap_or_else(|r| panic!("plan refused: {:?}", r.problems))
}

fn apply<S: disc::Store>(t: &Tron<S>, who: &Principal, p: &PlanOut, key: &str) -> ApplyOk
where
    S::Error: std::fmt::Debug,
{
    match t.apply(who, p.n, key) {
        Ok(d) => applied(d),
        Err(ApplyErr::Failed { failure, .. }) => panic!("apply refused: {failure:?}"),
        Err(e) => panic!("{e:?}"),
    }
}

fn run<S: disc::Store>(t: &Tron<S>, who: &Principal, ops: Value, key: &str) -> ApplyOk
where
    S::Error: std::fmt::Debug,
{
    let p = plan(t, who, ops);
    apply(t, who, &p, key)
}

fn refused<S: disc::Store>(t: &Tron<S>, who: &Principal, ops: Value) -> Refused
where
    S::Error: std::fmt::Debug,
{
    match t.plan(who, &ops, None) {
        Err(r) => r,
        Ok(p) => panic!("expected a refusal, got {:?}", p.planned.preview),
    }
}

fn apply_err<S: disc::Store>(t: &Tron<S>, who: &Principal, p: &PlanOut, key: &str) -> Failure
where
    S::Error: std::fmt::Debug,
{
    match t.apply(who, p.n, key) {
        Err(ApplyErr::Failed { failure, .. }) => failure,
        other => panic!("expected a refused apply, got {other:?}"),
    }
}

fn id(n: u64) -> u64 {
    flynnos_items::ids::make_id("FT", n).unwrap()
}

fn fields<S: disc::Store>(t: &Tron<S>, n: u64) -> Value
where
    S::Error: std::fmt::Debug,
{
    t.reader()
        .read(|v, _| Value::Object(v.items[&id(n)].fields.clone()))
}

fn version<S: disc::Store>(t: &Tron<S>, n: u64) -> u32
where
    S::Error: std::fmt::Debug,
{
    t.reader().read(|v, _| v.items[&id(n)].version)
}

fn closed<S: disc::Store>(t: &Tron<S>, n: u64) -> bool
where
    S::Error: std::fmt::Debug,
{
    t.reader().read(|v, _| v.items[&id(n)].closed.is_some())
}

/// FT-1: a task the agent made, in `doing`.
fn seed<S: disc::Store>(t: &Tron<S>)
where
    S::Error: std::fmt::Debug,
{
    run(
        t,
        &agent(),
        json!([{"op": "create", "kind": "task", "fields": {"title": "Fit the panel", "status": "doing", "priority": 1, "body": "mount, wire, test"}}]),
        "seed",
    );
}

// -------------------------------------------------- #110 per-field re-plan

#[test]
fn agent_sets_planned_and_the_owners_stale_priority_edit_applies_replanned() {
    let (t, _) = mem();
    seed(&t);
    let o = owner(&t);
    // the owner read FT-1 at v:1; then the agent sets `planned`
    run(
        &t,
        &agent(),
        json!([{"op": "update", "id": "FT-1", "expected_version": "v:1", "set": {"planned": "2026-12-08"}}]),
        "a-planned",
    );
    let p = plan(
        &t,
        &o,
        json!([{"op": "update", "id": "FT-1", "expected_version": "v:1", "set": {"priority": 3}}]),
    );
    let r = &p.planned.replanned;
    assert_eq!(r.len(), 1, "{r:?}");
    assert_eq!((r[0].id, r[0].from, r[0].to), (id(1), 1, 2));
    assert_eq!(r[0].others_changed, vec!["planned".to_string()]);
    assert_eq!(
        r[0].to_json(),
        json!({"id": "FT-1", "from": "v:1", "to": "v:2", "others_changed": ["planned"]})
    );
    // the plan relies on the version it was made on
    assert_eq!(p.planned.reads[&id(1)], 2);
    let ok = apply(&t, &o, &p, "o-priority");
    assert_eq!(ok.committed.replanned.len(), 1);
    assert_eq!(ok.committed.replanned[0].to, 2);
    let f = fields(&t, 1);
    assert_eq!(
        (f["planned"].clone(), f["priority"].clone()),
        (json!("2026-12-08"), json!(3))
    );
}

#[test]
fn agent_sets_priority_and_the_owners_stale_priority_edit_is_a_conflict_naming_field_and_writer() {
    let (t, _) = mem();
    seed(&t);
    let o = owner(&t);
    run(
        &t,
        &agent(),
        json!([{"op": "update", "id": "FT-1", "expected_version": "v:1", "set": {"priority": 4}}]),
        "a-priority",
    );
    let r = refused(
        &t,
        &o,
        json!([{"op": "update", "id": "FT-1", "expected_version": "v:1", "set": {"priority": 0, "planned": "2027-01-01"}}]),
    );
    assert_eq!(r.lead, Some("conflict"));
    assert_eq!(r.problems[0].path, "/ops/0/expected_version");
    assert!(
        r.problems[0].message.contains("priority"),
        "{}",
        r.problems[0].message
    );
    let c = &r.conflicts[0];
    assert_eq!((c.expected, c.current), (1, 2));
    assert_eq!(c.overlap.len(), 1, "{:?}", c.overlap);
    assert_eq!(c.overlap[0]["field"], "priority");
    assert_eq!(c.overlap[0]["value"], 4);
    assert_eq!(c.overlap[0]["by"]["agent"], "claude");
    assert_eq!(c.overlap[0]["by"]["v"], "v:2");
    // nothing was written
    assert_eq!(fields(&t, 1)["priority"], 4);
    assert!(fields(&t, 1).get("planned").is_none());
}

#[test]
fn a_body_is_compared_whole() {
    let (t, _) = mem();
    seed(&t);
    run(
        &t,
        &agent(),
        json!([{"op": "update", "id": "FT-1", "expected_version": "v:1", "set": {"body": "mount, wire, test, label"}}]),
        "a-body",
    );
    // a different part of the same text is still the same field
    let r = refused(
        &t,
        &owner(&t),
        json!([{"op": "update", "id": "FT-1", "expected_version": "v:1", "set": {"body": "bolt, wire, test"}}]),
    );
    assert_eq!(r.conflicts[0].overlap[0]["field"], "body");
}

#[test]
fn a_kind_change_since_conflicts_with_every_op() {
    let (t, _) = mem();
    seed(&t);
    run(
        &t,
        &agent(),
        json!([{"op": "create", "kind": "task", "fields": {"title": "Parent"}}]),
        "parent",
    );
    run(
        &t,
        &agent(),
        json!([{"op": "update", "id": "FT-1", "expected_version": "v:1", "set": {"kind": "chore"}}]),
        "a-kind",
    );
    let o = owner(&t);
    for op in [
        json!({"op": "update", "id": "FT-1", "expected_version": "v:1", "set": {"planned": "x"}}),
        json!({"op": "close", "id": "FT-1", "expected_version": "v:1"}),
        json!({"op": "move", "id": "FT-1", "expected_version": "v:1", "parent": "FT-2"}),
        json!({"op": "void", "id": "FT-1", "expected_version": "v:1"}),
        json!({"op": "tag", "id": "FT-1", "expected_version": "v:1", "tags": ["x"]}),
    ] {
        let r = refused(&t, &o, json!([op.clone()]));
        assert_eq!(r.lead, Some("conflict"), "{op}");
        assert!(
            r.conflicts[0].changed.contains(&"/kind".to_string()),
            "{op}: {:?}",
            r.conflicts[0].changed
        );
    }
}

#[test]
fn setting_kind_on_a_stale_version_wants_every_field() {
    let (t, _) = mem();
    seed(&t);
    run(
        &t,
        &agent(),
        json!([{"op": "update", "id": "FT-1", "expected_version": "v:1", "set": {"planned": "soon"}}]),
        "a-planned",
    );
    let r = refused(
        &t,
        &owner(&t),
        json!([{"op": "update", "id": "FT-1", "expected_version": "v:1", "set": {"kind": "chore"}}]),
    );
    assert_eq!(r.lead, Some("conflict"));
    assert_eq!(r.conflicts[0].overlap[0]["field"], "planned");
    // and a void wants every field too
    let r = refused(
        &t,
        &owner(&t),
        json!([{"op": "void", "id": "FT-1", "expected_version": "v:1"}]),
    );
    assert_eq!(r.lead, Some("conflict"));
}

#[test]
fn a_close_wants_status_and_waiting_on() {
    let (t, _) = mem();
    seed(&t);
    run(
        &t,
        &agent(),
        json!([{"op": "update", "id": "FT-1", "expected_version": "v:1", "set": {"waiting_on": "a part"}}]),
        "a-wait",
    );
    let r = refused(
        &t,
        &owner(&t),
        json!([{"op": "close", "id": "FT-1", "expected_version": "v:1"}]),
    );
    assert_eq!(r.conflicts[0].overlap[0]["field"], "waiting_on");
    // a change elsewhere does not stop the close
    run(
        &t,
        &agent(),
        json!([{"op": "update", "id": "FT-1", "expected_version": "v:2", "set": {"planned": "later"}}]),
        "a-planned",
    );
    let p = plan(
        &t,
        &owner(&t),
        json!([{"op": "close", "id": "FT-1", "expected_version": "v:2", "resolution": "done"}]),
    );
    assert_eq!(
        p.planned.replanned[0].others_changed,
        vec!["planned".to_string()]
    );
    apply(&t, &owner(&t), &p, "o-close");
    assert!(closed(&t, 1));
}

#[test]
fn the_same_rule_runs_at_apply_under_the_writer_lock() {
    let (t, _) = mem();
    seed(&t);
    let o = owner(&t);
    // a fresh plan, then the agent writes another field before the apply
    let p = plan(
        &t,
        &o,
        json!([{"op": "update", "id": "FT-1", "expected_version": "v:1", "set": {"priority": 2}}]),
    );
    assert!(p.planned.replanned.is_empty());
    run(
        &t,
        &agent(),
        json!([{"op": "update", "id": "FT-1", "expected_version": "v:1", "set": {"planned": "monday"}}]),
        "a-planned",
    );
    let ok = apply(&t, &o, &p, "o-apply-1");
    assert_eq!(
        ok.committed.replanned[0].to_json(),
        json!({"id": "FT-1", "from": "v:1", "to": "v:2", "others_changed": ["planned"]})
    );
    assert_eq!(fields(&t, 1)["planned"], "monday");
    assert_eq!(fields(&t, 1)["priority"], 2);
    // a fresh plan, then the agent writes the same field: refused at apply
    let p = plan(
        &t,
        &o,
        json!([{"op": "update", "id": "FT-1", "expected_version": "v:3", "set": {"priority": 0}}]),
    );
    run(
        &t,
        &agent(),
        json!([{"op": "update", "id": "FT-1", "expected_version": "v:3", "set": {"priority": 4}, "reason": "urgent now"}]),
        "a-priority",
    );
    let f = apply_err(&t, &o, &p, "o-apply-2");
    assert_eq!(f.code, "conflict");
    assert_eq!(f.conflicts[0].overlap[0]["field"], "priority");
    assert_eq!(fields(&t, 1)["priority"], 4, "nothing was written");
}

#[test]
fn a_where_op_is_never_replanned() {
    let (t, _) = mem();
    seed(&t);
    let p = plan(
        &t,
        &owner(&t),
        json!([{"op": "update", "where": {"kinds": ["task"]}, "all": true, "set": {"priority": 2}}]),
    );
    run(
        &t,
        &agent(),
        json!([{"op": "update", "id": "FT-1", "expected_version": "v:1", "set": {"planned": "x"}}]),
        "a-planned",
    );
    assert_eq!(apply_err(&t, &owner(&t), &p, "o-where").code, "conflict");
}

#[test]
fn replanned_writes_replay_to_the_same_state() {
    let dir = std::env::temp_dir().join(format!("flynnos-tron-f021-replay-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("ledger.disc");
    let _ = std::fs::remove_file(&path);
    let file = || FileStore::open(&path, SyncPolicy::Always, Recovery::Refuse).unwrap();
    let before = {
        let (t, _) = boot(file());
        seed(&t);
        let o = owner(&t);
        let p = plan(
            &t,
            &o,
            json!([{"op": "update", "id": "FT-1", "expected_version": "v:1", "set": {"priority": 3}}]),
        );
        run(
            &t,
            &agent(),
            json!([{"op": "update", "id": "FT-1", "expected_version": "v:1", "set": {"planned": "x"}}]),
            "a",
        );
        apply(&t, &o, &p, "o");
        // a question asked and answered, and an owner release
        ask_and_answer_on_one(&t);
        let g = applied(t.claim(&agent(), &[id(1)], 60_000, None, "c").unwrap());
        applied(t.release(&o, g.claim, None, Some("mine now"), "r").unwrap());
        t.sync().unwrap();
        t.reader()
            .read(|v, _| (v.items.clone(), v.item_gen.clone()))
    };
    let (t, _) = boot(file());
    let after = t
        .reader()
        .read(|v, _| (v.items.clone(), v.item_gen.clone()));
    assert_eq!(before, after);
    let _ = std::fs::remove_dir_all(&dir);
}

// ------------------------------------------- #111 answer clears the wait

/// The agent asks FT-2 on FT-1 (doing); the owner answers. Returns the
/// answer's result.
fn ask_and_answer_on_one<S: disc::Store>(t: &Tron<S>) -> ApplyOk
where
    S::Error: std::fmt::Debug,
{
    let v = version(t, 1);
    let _ = v;
    run(
        t,
        &agent(),
        json!([{"op": "ask", "on": ["FT-1"], "title": "Which bracket?", "choices": ["steel", "alu"], "recommendation": "alu"}]),
        &format!("ask-{}", t.reader().read(|v, _| v.last_seq)),
    );
    let q = t.reader().read(|v, _| *v.items.keys().max().unwrap());
    let qn = flynnos_items::ids::display(q);
    let qv = t.reader().read(|v, _| v.items[&q].version);
    run(
        t,
        &owner(t),
        json!([{"op": "answer", "id": qn, "expected_version": format!("v:{qv}"), "answer": "alu, the black one"}]),
        &format!("answer-{}", t.reader().read(|v, _| v.last_seq)),
    )
}

#[test]
fn ask_sets_waiting_on_the_owner_and_answer_restores_it_in_one_batch() {
    let (t, _) = mem();
    seed(&t);
    let a = agent();
    let p = plan(
        &t,
        &a,
        json!([{"op": "ask", "on": ["FT-1"], "title": "Which bracket?", "choices": ["steel", "alu"], "recommendation": "alu"}]),
    );
    let row = p.planned.preview.iter().find(|r| r["op"] == "ask").unwrap();
    assert_eq!(row["waiting"][0]["text"], "FT-1 doing→waiting(owner)");
    apply(&t, &a, &p, "ask");
    let f = fields(&t, 1);
    assert_eq!(
        (f["status"].clone(), f["waiting_on"].clone()),
        (json!("waiting"), json!("owner"))
    );
    // the question blocks FT-1
    t.reader().read(|v, _| {
        assert_eq!(v.open_blockers(id(1)), vec![id(2)]);
        assert_eq!(v.items[&id(2)].fields["status"], "asked");
        assert_eq!(v.items[&id(2)].kind, "question");
    });
    // the owner answers: the preview lists every knock-on
    let o = owner(&t);
    let p = plan(
        &t,
        &o,
        json!([{"op": "answer", "id": "FT-2", "expected_version": "v:1", "answer": "alu, the black one"}]),
    );
    let row = p
        .planned
        .preview
        .iter()
        .find(|r| r["op"] == "answer")
        .unwrap();
    let texts: Vec<&str> = row["knock_ons"]
        .as_array()
        .unwrap()
        .iter()
        .map(|k| k["text"].as_str().unwrap())
        .collect();
    assert_eq!(
        texts,
        [
            "FT-2 asked→answered",
            "FT-1 waiting(owner)→doing",
            "FT-1 unblocked"
        ]
    );
    let ok = apply(&t, &o, &p, "answer");
    // one batch: the question and the ticket under one receipt
    assert_eq!(ok.committed.touched.len(), 2);
    let f = fields(&t, 1);
    assert_eq!(f["status"], "doing");
    assert!(f.get("waiting_on").is_none());
    assert!(closed(&t, 2));
    assert_eq!(fields(&t, 2)["answer"], "alu, the black one");
    assert_eq!(fields(&t, 2)["status"], "answered");
    t.reader().read(|v, _| {
        assert!(v.open_blockers(id(1)).is_empty());
        let rc = v.items[&id(1)].history.last().unwrap().meta.rc;
        assert_eq!(rc, v.items[&id(2)].history.last().unwrap().meta.rc);
    });
}

#[test]
fn a_ticket_another_open_question_blocks_stays_waiting() {
    let (t, _) = mem();
    seed(&t);
    let a = agent();
    run(
        &t,
        &a,
        json!([{"op": "ask", "on": ["FT-1"], "title": "Which bracket?"}]),
        "ask-1",
    );
    run(
        &t,
        &a,
        json!([{"op": "ask", "on": ["FT-1"], "title": "Which screws?"}]),
        "ask-2",
    );
    let o = owner(&t);
    let p = plan(
        &t,
        &o,
        json!([{"op": "answer", "id": "FT-2", "expected_version": "v:1", "answer": "alu"}]),
    );
    let row = p
        .planned
        .preview
        .iter()
        .find(|r| r["op"] == "answer")
        .unwrap();
    assert_eq!(row["still_waiting"][0]["id"], "FT-1");
    assert_eq!(row["still_waiting"][0]["because"], json!(["FT-3"]));
    apply(&t, &o, &p, "answer-1");
    assert_eq!(fields(&t, 1)["status"], "waiting");
    assert_eq!(fields(&t, 1)["waiting_on"], "owner");
    // the last answer ends the wait, back to the status before the first ask
    run(
        &t,
        &o,
        json!([{"op": "answer", "id": "FT-3", "expected_version": "v:1", "answer": "M6"}]),
        "answer-2",
    );
    assert_eq!(fields(&t, 1)["status"], "doing");
    assert!(fields(&t, 1).get("waiting_on").is_none());
}

#[test]
fn answering_both_questions_in_one_batch_ends_the_wait() {
    let (t, _) = mem();
    seed(&t);
    let a = agent();
    run(
        &t,
        &a,
        json!([{"op": "ask", "on": ["FT-1"], "title": "Q one"}]),
        "ask-1",
    );
    run(
        &t,
        &a,
        json!([{"op": "ask", "on": ["FT-1"], "title": "Q two"}]),
        "ask-2",
    );
    run(
        &t,
        &owner(&t),
        json!([
            {"op": "answer", "id": "FT-2", "expected_version": "v:1", "answer": "one"},
            {"op": "answer", "id": "FT-3", "expected_version": "v:1", "answer": "two"}
        ]),
        "answers",
    );
    assert_eq!(fields(&t, 1)["status"], "doing");
    assert!(fields(&t, 1).get("waiting_on").is_none());
}

#[test]
fn a_wait_on_the_owner_set_by_hand_is_not_touched() {
    let (t, _) = mem();
    seed(&t);
    let a = agent();
    run(
        &t,
        &a,
        json!([{"op": "create", "kind": "task", "fields": {"title": "Order parts", "status": "waiting", "waiting_on": "owner"}}]),
        "hand",
    );
    // a question on both: FT-2 already waits on the owner, by hand
    let p = plan(
        &t,
        &a,
        json!([{"op": "ask", "on": ["FT-1", "FT-2"], "title": "Go ahead?"}]),
    );
    let row = p.planned.preview.iter().find(|r| r["op"] == "ask").unwrap();
    assert_eq!(row["waiting"][1]["already_waiting"], "owner");
    apply(&t, &a, &p, "ask");
    assert_eq!(version(&t, 2), 1, "the ask wrote nothing on FT-2");
    let o = owner(&t);
    let p = plan(
        &t,
        &o,
        json!([{"op": "answer", "id": "FT-3", "expected_version": "v:1", "answer": "yes"}]),
    );
    let row = p
        .planned
        .preview
        .iter()
        .find(|r| r["op"] == "answer")
        .unwrap();
    assert_eq!(row["kept"][0]["id"], "FT-2");
    apply(&t, &o, &p, "answer");
    assert_eq!(fields(&t, 1)["status"], "doing");
    assert_eq!(fields(&t, 2)["status"], "waiting");
    assert_eq!(fields(&t, 2)["waiting_on"], "owner");
}

#[test]
fn with_no_status_before_the_ask_the_ticket_goes_to_its_first_todo_status() {
    let (t, _) = mem();
    let a = agent();
    run(
        &t,
        &a,
        json!([{"op": "create", "kind": "task", "fields": {"title": "No status yet"}}]),
        "seed",
    );
    run(
        &t,
        &a,
        json!([{"op": "ask", "on": ["FT-1"], "title": "Start?"}]),
        "ask",
    );
    assert_eq!(fields(&t, 1)["status"], "waiting");
    run(
        &t,
        &owner(&t),
        json!([{"op": "answer", "id": "FT-2", "expected_version": "v:1", "answer": "yes"}]),
        "answer",
    );
    assert_eq!(fields(&t, 1)["status"], "todo");
}

#[test]
fn only_the_owner_answers() {
    let (t, _) = mem();
    seed(&t);
    run(
        &t,
        &agent(),
        json!([{"op": "ask", "on": ["FT-1"], "title": "Q"}]),
        "ask",
    );
    let answer = json!([{"op": "answer", "id": "FT-2", "expected_version": "v:1", "answer": "x"}]);
    for who in [
        agent(),
        Principal::mcp("owner", "s"),
        Principal::cli("owner", "cli-9"),
        Principal::web("owner", "w"),
    ] {
        let r = refused(&t, &who, answer.clone());
        assert_eq!(r.problems[0].code, "not_permitted", "{who:?}");
        assert_eq!(r.problems[0].path, "/ops/0/op");
    }
    // a forged proof does not make the owner
    let cli = Principal::cli("x", "cli-2");
    let bad = OwnerProof {
        key_id: "owner-key".into(),
        signed: b"cli-1".to_vec(),
        signature: b"ok".to_vec(),
    };
    assert!(t.owner(&cli, &bad).is_none());
    // and answer is not an item kind's op: only questions
    let r = refused(
        &t,
        &owner(&t),
        json!([{"op": "answer", "id": "FT-1", "expected_version": "v:2", "answer": "x"}]),
    );
    assert_eq!(r.problems[0].code, "invalid_argument");
}

#[test]
fn answer_knock_ons_are_planned_again_at_apply_and_refused_if_they_differ() {
    let (t, _) = mem();
    seed(&t);
    let a = agent();
    run(
        &t,
        &a,
        json!([{"op": "ask", "on": ["FT-1"], "title": "Q one"}]),
        "ask-1",
    );
    let o = owner(&t);
    // the ticket changes elsewhere between plan and apply: the same knock-ons
    let p = plan(
        &t,
        &o,
        json!([{"op": "answer", "id": "FT-2", "expected_version": "v:1", "answer": "x"}]),
    );
    run(
        &t,
        &a,
        json!([{"op": "update", "id": "FT-1", "expected_version": "v:2", "set": {"planned": "fri"}}]),
        "a-planned",
    );
    let ok = apply(&t, &o, &p, "answer-1");
    assert!(
        ok.committed.replanned.iter().any(|r| r.id == id(1)),
        "{:?}",
        ok.committed.replanned
    );
    assert_eq!(fields(&t, 1)["status"], "doing");

    // a second question lands between plan and apply: the plan would now
    // leave the ticket waiting, so the apply is refused with the fresh plan
    run(
        &t,
        &a,
        json!([{"op": "ask", "on": ["FT-1"], "title": "Q two", "reason": "a new question since the answer"}]),
        "ask-2",
    );
    run(
        &t,
        &a,
        json!([{"op": "ask", "on": ["FT-1"], "title": "Q three", "reason": "a new question since the answer"}]),
        "ask-3",
    );
    let p = plan(
        &t,
        &o,
        json!([{"op": "answer", "id": "FT-3", "expected_version": "v:1", "answer": "y"}]),
    );
    let row = p
        .planned
        .preview
        .iter()
        .find(|r| r["op"] == "answer")
        .unwrap();
    assert_eq!(row["still_waiting"][0]["because"], json!(["FT-4"]));
    // FT-4 is answered first: the plan for FT-3 would now end the wait
    run(
        &t,
        &o,
        json!([{"op": "answer", "id": "FT-4", "expected_version": "v:1", "answer": "z"}]),
        "answer-4",
    );
    assert_eq!(fields(&t, 1)["status"], "waiting");
    let f = apply_err(&t, &o, &p, "answer-3");
    assert_eq!(f.code, "conflict");
    let fresh = &f.details["fresh_plan"]["preview"];
    let row = fresh
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["op"] == "answer")
        .unwrap();
    assert!(
        row["knock_ons"]
            .as_array()
            .unwrap()
            .iter()
            .any(|k| k["text"] == "FT-1 waiting(owner)→doing"),
        "{row}"
    );
    assert_eq!(fields(&t, 1)["status"], "waiting");
    assert!(!closed(&t, 3), "nothing was written");
}

#[test]
fn an_agents_claim_does_not_stop_the_owners_answer() {
    let (t, _) = mem();
    seed(&t);
    let a = agent();
    let g = applied(t.claim(&a, &[id(1)], 60_000, None, "claim").unwrap());
    let mine = Presented {
        claim: g.claim,
        token: g.token.clone(),
    };
    let p = t
        .plan(
            &a,
            &json!([{"op": "ask", "on": ["FT-1"], "title": "Q"}]),
            Some(mine),
        )
        .unwrap();
    apply(&t, &a, &p, "ask");
    // anyone else is locked out of the ticket
    let r = refused(
        &t,
        &Principal::mcp("other", "s"),
        json!([{"op": "update", "id": "FT-1", "expected_version": "v:2", "set": {"priority": 4}}]),
    );
    assert_eq!(r.problems[0].code, "locked");
    run(
        &t,
        &owner(&t),
        json!([{"op": "answer", "id": "FT-2", "expected_version": "v:1", "answer": "go"}]),
        "answer",
    );
    assert_eq!(fields(&t, 1)["status"], "doing");
}

#[test]
fn ask_problems_point_at_the_op() {
    let (t, _) = mem();
    seed(&t);
    let a = agent();
    let r = refused(
        &t,
        &a,
        json!([{"op": "ask", "on": ["FT-1", "FT-9"], "title": "Q"}]),
    );
    assert_eq!(r.problems[0].code, "not_found");
    assert_eq!(r.problems[0].path, "/ops/0/on/1");
    let r = refused(
        &t,
        &a,
        json!([{"op": "ask", "on": ["FT-1"], "title": "Q", "status": "open"}]),
    );
    assert_eq!(r.problems[0].path, "/ops/0/status");
    let r = refused(
        &t,
        &a,
        json!([{"op": "ask", "on": ["FT-1"], "title": "Q", "nope": 1}]),
    );
    assert_eq!(r.problems[0].path, "/ops/0/nope");
}

// ------------------------------------------- #112 owner release

#[test]
fn the_owner_releases_any_claim_without_its_token_and_the_holder_goes_stale() {
    let (t, _) = mem();
    seed(&t);
    let a = agent();
    let g = applied(t.claim(&a, &[id(1)], 60_000, None, "claim").unwrap());
    let mine = Presented {
        claim: g.claim,
        token: g.token.clone(),
    };
    // the holder plans a write with its claim ...
    let held = t
        .plan(
            &a,
            &json!([{"op": "update", "id": "FT-1", "expected_version": "v:1", "set": {"priority": 2}}]),
            Some(mine.clone()),
        )
        .unwrap();
    // ... the owner releases the claim, no token, with a reason ...
    let o = owner(&t);
    applied(
        t.release(&o, g.claim, None, Some("I'll take this one"), "o-rel")
            .unwrap(),
    );
    // ... and the holder's apply is stale_generation, nothing written
    let f = apply_err(&t, &a, &held, "a-apply");
    assert_eq!(f.code, "stale_generation", "{f:?}");
    assert_eq!(fields(&t, 1)["priority"], 1);
    // a new plan with the old claim too
    let r = t
        .plan(
            &a,
            &json!([{"op": "update", "id": "FT-1", "expected_version": "v:1", "set": {"priority": 2}}]),
            Some(mine),
        )
        .unwrap_err();
    assert_eq!(r.problems[0].code, "stale_generation");
    // renewing it is refused
    let f = t
        .renew(&a, g.claim, &g.token, 60_000, None, "a-renew")
        .unwrap_err();
    assert_eq!(f.code, "claim_expired");
    // the item is free: the owner (or anyone) writes without a claim
    run(
        &t,
        &o,
        json!([{"op": "update", "id": "FT-1", "expected_version": "v:1", "set": {"priority": 0}}]),
        "o-write",
    );
    // history shows the release: by the owner, the holder and the reason
    t.reader().read(|v, _| {
        let it = &v.items[&id(1)];
        let h = it
            .history
            .iter()
            .find(|h| matches!(h.ev, Event::ClaimReleased { .. }))
            .expect("the release is in the item's history");
        match &h.ev {
            Event::ClaimReleased {
                claim,
                owner,
                reason,
            } => {
                assert_eq!(*claim, g.claim);
                assert!(*owner);
                assert_eq!(reason.as_deref(), Some("I'll take this one"));
            }
            _ => unreachable!(),
        }
        assert_eq!(h.meta.agent, "owner-cli");
        assert_eq!(v.claims[&g.claim].holder.agent, "claude");
        // the release changes no version: it is not a field change
        assert_eq!(h.version, 1);
        let j = &v.journal[&h.meta.rc];
        assert_eq!(j.blob["role"], "owner");
    });
}

#[test]
fn without_the_token_a_non_owner_is_not_permitted_even_the_holder() {
    let (t, _) = mem();
    seed(&t);
    let a = agent();
    let g = applied(t.claim(&a, &[id(1)], 60_000, None, "claim").unwrap());
    for who in [
        a.clone(),
        Principal::mcp("other", "s"),
        // a name is not a proof
        Principal::mcp("owner", "s"),
        Principal::cli("owner", "cli-9"),
        Principal::web("owner", "w"),
    ] {
        let f = t
            .release(&who, g.claim, None, None, &format!("rel-{}", who.agent()))
            .unwrap_err();
        assert_eq!(f.code, "not_permitted", "{who:?}");
    }
    let f = t
        .release_many(
            &Principal::mcp("other", "s"),
            &[(g.claim, None)],
            None,
            "rel-many",
        )
        .unwrap_err();
    assert_eq!(f.problems[0].code, "not_permitted");
    // still held
    assert!(t.reader().read(|v, now| v.live_claim(id(1), now).is_some()));
    // with the token the holder releases; that is not an owner release
    applied(
        t.release(&a, g.claim, Some(&g.token), None, "rel-tok")
            .unwrap(),
    );
    t.reader().read(|v, _| {
        assert!(
            !v.items[&id(1)]
                .history
                .iter()
                .any(|h| matches!(h.ev, Event::ClaimReleased { .. }))
        );
        assert_eq!(v.item_gen[&id(1)], g.items[&id(1)]);
    });
}

#[test]
fn owner_release_many_and_twice() {
    let (t, _) = mem();
    seed(&t);
    run(
        &t,
        &agent(),
        json!([{"op": "create", "kind": "task", "fields": {"title": "Two"}}]),
        "two",
    );
    let g1 = applied(t.claim(&agent(), &[id(1)], 60_000, None, "c1").unwrap());
    let g2 = applied(
        t.claim(&Principal::mcp("bot", "s"), &[id(2)], 60_000, None, "c2")
            .unwrap(),
    );
    let o = owner(&t);
    applied(
        t.release_many(
            &o,
            &[(g1.claim, None), (g2.claim, None)],
            Some("stop"),
            "o-many",
        )
        .unwrap(),
    );
    t.reader().read(|v, now| {
        assert!(v.live_claim(id(1), now).is_none() && v.live_claim(id(2), now).is_none());
        assert_eq!(v.item_gen[&id(1)], g1.items[&id(1)] + 1);
        assert_eq!(v.item_gen[&id(2)], g2.items[&id(2)] + 1);
    });
    // released already
    let f = t.release(&o, g1.claim, None, None, "o-again").unwrap_err();
    assert_eq!(f.code, "illegal_state");
    // a blank reason is refused
    let g3 = applied(t.claim(&agent(), &[id(1)], 60_000, None, "c3").unwrap());
    let f = t
        .release(&o, g3.claim, None, Some("  "), "o-blank")
        .unwrap_err();
    assert_eq!(f.code, "invalid_argument");
    // the next claim after an owner release gets a newer generation
    assert!(g3.items[&id(1)] > g1.items[&id(1)] + 1);
}

#[test]
fn an_owner_release_and_a_holder_write_race_one_way_or_the_other() {
    // whichever lands first under the writer lock wins; never both halves
    for release_first in [true, false] {
        let (t, _) = mem();
        seed(&t);
        let a = agent();
        let g = applied(t.claim(&a, &[id(1)], 60_000, None, "claim").unwrap());
        let mine = Presented {
            claim: g.claim,
            token: g.token.clone(),
        };
        let held = t
            .plan(
                &a,
                &json!([{"op": "update", "id": "FT-1", "expected_version": "v:1", "set": {"priority": 2}}]),
                Some(mine),
            )
            .unwrap();
        let o = owner(&t);
        if release_first {
            applied(t.release(&o, g.claim, None, None, "o-rel").unwrap());
            assert_eq!(apply_err(&t, &a, &held, "a").code, "stale_generation");
            assert_eq!(fields(&t, 1)["priority"], 1);
        } else {
            apply(&t, &a, &held, "a");
            applied(t.release(&o, g.claim, None, None, "o-rel").unwrap());
            assert_eq!(fields(&t, 1)["priority"], 2);
        }
        assert!(t.reader().read(|v, now| v.live_claim(id(1), now).is_none()));
    }
}

#[test]
fn many_owner_releases_and_holder_writes_from_threads_stay_consistent() {
    // real threads: the owner releases while holders write with their
    // claims; every holder write either lands before the release or is
    // refused stale_generation (replay is covered by
    // replanned_writes_replay_to_the_same_state)
    let (t, _) = mem();
    let a = agent();
    let ops: Vec<Value> = (0..8)
        .map(|i| json!({"op": "create", "kind": "task", "fields": {"title": format!("t{i}"), "priority": 0}}))
        .collect();
    run(&t, &a, Value::Array(ops), "seed-8");
    let grants: Vec<_> = (1..=8)
        .map(|n| {
            applied(
                t.claim(&a, &[id(n)], 60_000, None, &format!("c{n}"))
                    .unwrap(),
            )
        })
        .collect();
    let o = owner(&t);
    let shared = Arc::new(t);
    std::thread::scope(|s| {
        for (k, g) in grants.iter().enumerate() {
            let t = shared.clone();
            let a = a.clone();
            s.spawn(move || {
                let n = k as u64 + 1;
                let mine = Presented {
                    claim: g.claim,
                    token: g.token.clone(),
                };
                let ops = json!([{"op": "update", "id": format!("FT-{n}"), "expected_version": "v:1", "set": {"priority": 3}}]);
                match t.plan(&a, &ops, Some(mine)) {
                    Ok(p) => match t.apply(&a, p.n, &format!("w{n}")) {
                        Ok(_) => {}
                        Err(ApplyErr::Failed { failure, .. }) => {
                            assert_eq!(failure.code, "stale_generation")
                        }
                        Err(e) => panic!("{e:?}"),
                    },
                    Err(r) => assert_eq!(r.problems[0].code, "stale_generation"),
                }
            });
            let t = shared.clone();
            let o = o.clone();
            let c = g.claim;
            s.spawn(move || {
                applied(t.release(&o, c, None, None, &format!("r{c}")).unwrap());
            });
        }
    });
    shared.reader().read(|v, now| {
        for (k, g) in grants.iter().enumerate() {
            let item = id(k as u64 + 1);
            assert!(v.live_claim(item, now).is_none());
            assert_eq!(v.item_gen[&item], g.items[&item] + 1);
            let it = &v.items[&item];
            // a write that landed came before the release in the ledger
            let rel = it
                .history
                .iter()
                .position(|h| matches!(h.ev, Event::ClaimReleased { .. }))
                .unwrap();
            for (i, h) in it.history.iter().enumerate() {
                if matches!(h.ev, Event::Patched { .. }) {
                    assert!(i < rel, "a holder write landed after the owner release");
                }
            }
        }
    });
}

// ----------------------------------------- review fixes and F-025

#[test]
fn a_for_each_template_cannot_smuggle_an_answer() {
    let (t, _) = mem();
    seed(&t);
    run(
        &t,
        &agent(),
        json!([{"op": "ask", "on": ["FT-1"], "title": "Q"}]),
        "ask",
    );
    for who in [agent(), Principal::cli("owner", "cli-9")] {
        let r = refused(
            &t,
            &who,
            json!([{"op": "for_each", "values": ["yes"], "template": {"op": "answer", "id": "FT-2", "expected_version": "v:1", "answer": "{value}"}}]),
        );
        assert!(
            r.problems.iter().any(|p| p.code == "not_permitted"),
            "{:?}",
            r.problems
        );
    }
    assert!(!closed(&t, 2));
    assert_eq!(fields(&t, 1)["waiting_on"], "owner");
    // the owner may use a template like any other op
    run(
        &t,
        &owner(&t),
        json!([{"op": "for_each", "values": ["yes"], "template": {"op": "answer", "id": "FT-2", "expected_version": "v:1", "answer": "{value}"}}]),
        "o-each",
    );
    assert_eq!(fields(&t, 2)["answer"], "yes");
    assert_eq!(fields(&t, 1)["status"], "doing");
}

#[test]
fn a_parts_wait_survives_the_answer() {
    let (t, _) = mem();
    let a = agent();
    run(
        &t,
        &a,
        json!([{"op": "create", "kind": "task", "fields": {"title": "Fit", "status": "waiting", "waiting_on": "parts"}}]),
        "seed",
    );
    run(
        &t,
        &a,
        json!([{"op": "ask", "on": ["FT-1"], "title": "Which part?"}]),
        "ask",
    );
    assert_eq!(fields(&t, 1)["waiting_on"], "owner");
    let p = plan(
        &t,
        &owner(&t),
        json!([{"op": "answer", "id": "FT-2", "expected_version": "v:1", "answer": "the 40 A one"}]),
    );
    let row = p
        .planned
        .preview
        .iter()
        .find(|r| r["op"] == "answer")
        .unwrap();
    assert_eq!(
        row["knock_ons"][1]["text"],
        "FT-1 waiting(owner)→waiting(parts)"
    );
    apply(&t, &owner(&t), &p, "answer");
    let f = fields(&t, 1);
    assert_eq!(
        (f["status"].clone(), f["waiting_on"].clone()),
        (json!("waiting"), json!("parts"))
    );
}

#[test]
fn a_status_changed_since_the_ask_is_kept_and_only_the_wait_is_cleared() {
    let (t, _) = mem();
    seed(&t);
    let a = agent();
    run(
        &t,
        &a,
        json!([{"op": "ask", "on": ["FT-1"], "title": "Q"}]),
        "ask",
    );
    run(
        &t,
        &a,
        json!([{"op": "update", "id": "FT-1", "expected_version": "v:2", "set": {"status": "backlog"}}]),
        "a-status",
    );
    run(
        &t,
        &owner(&t),
        json!([{"op": "answer", "id": "FT-2", "expected_version": "v:1", "answer": "x"}]),
        "answer",
    );
    let f = fields(&t, 1);
    assert_eq!(f["status"], "backlog");
    assert!(f.get("waiting_on").is_none());
}

#[test]
fn an_answer_clears_its_wait_after_the_blocks_link_was_removed() {
    let (t, _) = mem();
    seed(&t);
    let a = agent();
    run(
        &t,
        &a,
        json!([{"op": "ask", "on": ["FT-1"], "title": "Q"}]),
        "ask",
    );
    run(
        &t,
        &a,
        json!([{"op": "unlink", "id": "FT-2", "type": "blocks", "to": "FT-1"}]),
        "unlink",
    );
    t.reader()
        .read(|v, _| assert!(v.open_blockers(id(1)).is_empty()));
    let p = plan(
        &t,
        &owner(&t),
        json!([{"op": "answer", "id": "FT-2", "expected_version": "v:1", "answer": "x"}]),
    );
    let row = p
        .planned
        .preview
        .iter()
        .find(|r| r["op"] == "answer")
        .unwrap();
    let texts: Vec<&str> = row["knock_ons"]
        .as_array()
        .unwrap()
        .iter()
        .map(|k| k["text"].as_str().unwrap())
        .collect();
    assert_eq!(texts, ["FT-2 asked→answered", "FT-1 waiting(owner)→doing"]);
    apply(&t, &owner(&t), &p, "answer");
    assert_eq!(fields(&t, 1)["status"], "doing");
    assert!(fields(&t, 1).get("waiting_on").is_none());
}

#[test]
fn a_concurrent_change_since_is_named_link_and_releases_are_not_writers() {
    let (t, _) = mem();
    seed(&t);
    run(
        &t,
        &agent(),
        json!([{"op": "create", "kind": "task", "fields": {"title": "Other"}}]),
        "other",
    );
    run(
        &t,
        &agent(),
        json!([{"op": "update", "id": "FT-1", "expected_version": "v:1", "set": {"priority": 4}}]),
        "a-priority",
    );
    let g = applied(
        t.claim(&Principal::mcp("bot", "s"), &[id(1)], 60_000, None, "c")
            .unwrap(),
    );
    applied(t.release(&owner(&t), g.claim, None, None, "o-rel").unwrap());
    // the last writer is the agent's edit, not the owner's release
    let r = refused(
        &t,
        &owner(&t),
        json!([{"op": "update", "id": "FT-1", "expected_version": "v:1", "set": {"priority": 0}}]),
    );
    assert_eq!(r.conflicts[0].changed_by["agent"], "claude");
}

/// An owner-made question with an answer already (FT-2), and FT-1.
fn answered_question<S: disc::Store>(t: &Tron<S>)
where
    S::Error: std::fmt::Debug,
{
    seed(t);
    run(
        t,
        &owner(t),
        json!([{"op": "create", "kind": "question", "fields": {"title": "Colour?", "status": "open", "answer": "black"}}]),
        "o-q",
    );
}

/// The refusal is `not_permitted` at exactly `at`: the key the caller sent
/// (FT-359), so the path is pinned per case, never "either of two".
fn not_permitted_answer(r: &Refused, at: &str) {
    assert!(
        r.problems
            .iter()
            .any(|p| p.code == "not_permitted" && p.path == at),
        "expected not_permitted at {at}: {:?}",
        r.problems
    );
}

/// FT-359: the refusal points at the key the caller sent.
#[test]
fn ft359_update_set_answer_path_is_under_set() {
    let (t, _) = mem();
    answered_question(&t);
    let r = refused(
        &t,
        &agent(),
        json!([{"op": "update", "id": "FT-2", "expected_version": "v:1", "set": {"answer": "white"}, "reason": "the owner said so in chat"}]),
    );
    assert!(
        r.problems
            .iter()
            .any(|p| p.code == "not_permitted" && p.path == "/ops/0/set/answer"),
        "{:?}",
        r.problems
    );
}

#[test]
fn f025_only_the_owner_writes_an_answer_by_any_path() {
    let (t, _) = mem();
    answered_question(&t);
    let a = agent();
    let why = "the owner said so in chat";
    // update set and unset
    not_permitted_answer(
        &refused(
            &t,
            &a,
            json!([{"op": "update", "id": "FT-2", "expected_version": "v:1", "set": {"answer": "white"}, "reason": why}]),
        ),
        "/ops/0/set/answer",
    );
    not_permitted_answer(
        &refused(
            &t,
            &a,
            json!([{"op": "update", "id": "FT-2", "expected_version": "v:1", "unset": ["answer"], "reason": why}]),
        ),
        "/ops/0/unset",
    );
    // a create of a question with an answer
    not_permitted_answer(
        &refused(
            &t,
            &a,
            json!([{"op": "create", "kind": "question", "fields": {"title": "Q", "answer": "made up"}}]),
        ),
        "/ops/0/fields/answer",
    );
    // a kind change out of a question moves the answer away
    not_permitted_answer(
        &refused(
            &t,
            &a,
            json!([{"op": "update", "id": "FT-2", "expected_version": "v:1", "set": {"kind": "task"}, "reason": why}]),
        ),
        "/ops/0/unset",
    );
    // a for_each template
    not_permitted_answer(
        &refused(
            &t,
            &a,
            json!([{"op": "for_each", "values": ["white"], "template": {"op": "update", "id": "FT-2", "expected_version": "v:1", "set": {"answer": "{value}"}}, "reason": why}]),
        ),
        "/ops/0/values/0/set/answer",
    );
    // a bulk where
    not_permitted_answer(
        &refused(
            &t,
            &a,
            json!([{"op": "update", "where": {"kinds": ["question"]}, "all": true, "set": {"answer": "white"}, "reason": why}]),
        ),
        // the matched item's index, as for_each names its value's index
        "/ops/0/where/0/set/answer",
    );
    // a kind change into a question that brings an answer back from extra
    run(
        &t,
        &owner(&t),
        json!([{"op": "update", "id": "FT-2", "expected_version": "v:1", "set": {"kind": "task"}}]),
        "o-kind",
    );
    not_permitted_answer(
        &refused(
            &t,
            &a,
            json!([{"op": "update", "id": "FT-2", "expected_version": "v:2", "set": {"kind": "question"}, "reason": why}]),
        ),
        "/ops/0/set/answer",
    );
    // other fields stay open, with a reason
    run(
        &t,
        &owner(&t),
        json!([{"op": "update", "id": "FT-2", "expected_version": "v:2", "set": {"kind": "question"}}]),
        "o-back",
    );
    assert_eq!(fields(&t, 2)["answer"], "black");
    run(
        &t,
        &a,
        json!([{"op": "update", "id": "FT-2", "expected_version": "v:3", "set": {"title": "Which colour?"}, "reason": why}]),
        "a-title",
    );
    // and the owner writes the answer by update too
    run(
        &t,
        &owner(&t),
        json!([{"op": "update", "id": "FT-2", "expected_version": "v:4", "set": {"answer": "white"}}]),
        "o-answer",
    );
    assert_eq!(fields(&t, 2)["answer"], "white");
}

// ------------------------------- FT-1262: a passkey step-up answers a question

/// A passkey short id (`Passkey.id`), not a credential id.
const CRED: &str = "pk-0001";

fn step_up() -> Principal {
    Principal::web_owner("flynn", "portal:s-1", CRED)
}

/// FT-1 a task, FT-2 a question asked on it with two choices, FT-3 a task.
fn seed_question<S: disc::Store>(t: &Tron<S>)
where
    S::Error: std::fmt::Debug,
{
    seed(t);
    run(
        t,
        &agent(),
        json!([{"op": "ask", "on": ["FT-1"], "title": "Approve?", "choices": ["approve", "not now"]}]),
        "ask-q",
    );
    run(
        t,
        &agent(),
        json!([{"op": "create", "kind": "task", "fields": {"title": "Other", "status": "todo"}}]),
        "other",
    );
}

fn answer_op(n: u64, v: u32, a: &str) -> Value {
    json!([{"op": "answer", "id": format!("FT-{n}"), "expected_version": format!("v:{v}"), "answer": a}])
}

#[test]
fn a_step_up_answers_a_question_with_one_of_its_choices_as_the_owner_on_the_web() {
    let (t, _) = mem();
    seed_question(&t);
    let v = version(&t, 2);
    let ok = run(&t, &step_up(), answer_op(2, v, "approve"), "su-answer");
    assert_eq!(fields(&t, 2)["answer"], "approve");
    assert_eq!(fields(&t, 2)["status"], "answered");
    assert!(closed(&t, 2));
    let blob = t
        .reader()
        .read(|v, _| v.journal[&ok.committed.no].blob.clone());
    assert_eq!(blob["role"], "owner");
    assert_eq!(blob["channel"], "web");
    assert_eq!(blob["passkey"], CRED);
    // the wait it was asked on is cleared by the same answer
    assert!(
        fields(&t, 1).get("waiting_on").is_none(),
        "{}",
        fields(&t, 1)
    );
}

#[test]
fn a_step_up_refuses_a_blank_answer_and_one_past_the_cap() {
    let (t, _) = mem();
    seed_question(&t);
    let v = version(&t, 2);
    for a in ["", "   ", "\n\t"] {
        let r = refused(&t, &step_up(), answer_op(2, v, a));
        assert_eq!(r.problems[0].code, "not_permitted", "{a:?}");
        assert_eq!(r.problems[0].path, "/ops/0/answer", "{a:?}");
    }
    refused(&t, &step_up(), answer_op(2, v, &"x".repeat(8 * 1024 + 1)));
    assert!(fields(&t, 2).get("answer").is_none(), "nothing was written");
}

#[test]
fn a_step_up_answers_in_the_owners_own_words_and_nobody_else_does() {
    let (t, _) = mem();
    seed_question(&t);
    let v = version(&t, 2);
    let words = "Neither: wait a week.\nThen ask me again ";
    let r = refused(&t, &agent(), answer_op(2, v, words));
    assert_eq!(r.problems[0].code, "not_permitted");
    // a version that was not the one shown
    let r = refused(&t, &step_up(), answer_op(2, v + 1, words));
    assert_eq!(r.problems[0].code, "conflict");
    let named =
        |a: &str| flynnos_tron::step_up::action_digest("portal:s-1", 1, &answer_op(2, v, a), "p");
    assert_ne!(
        named(words),
        named(words.trim()),
        "the exact text is signed"
    );
    run(&t, &step_up(), answer_op(2, v, words), "su-words");
    assert_eq!(fields(&t, 2)["answer"], words);
    assert_eq!(fields(&t, 2)["status"], "answered");
}

#[test]
fn an_answer_at_a_version_older_than_an_unrelated_edit_is_refused() {
    let (t, _) = mem();
    seed_question(&t);
    let shown = version(&t, 2);
    run(
        &t,
        &agent(),
        json!([{"op": "update", "id": "FT-2", "expected_version": format!("v:{shown}"), "set": {"priority": "high"}}]),
        "su-edit",
    );
    let r = refused(&t, &step_up(), answer_op(2, shown, "approve"));
    assert_eq!(r.problems[0].code, "conflict");
    assert!(fields(&t, 2).get("answer").is_none());
}

#[test]
fn a_person_on_the_portal_drops_a_question_with_a_reason() {
    let (t, _) = mem();
    seed_question(&t);
    let me = Principal::web_human("flynn", "portal:s-1");
    let v = format!("v:{}", version(&t, 2));
    run(
        &t,
        &me,
        json!([{"op": "close", "id": "FT-2", "expected_version": v, "status": "dropped", "reason": "no longer needed"}]),
        "su-drop",
    );
    assert_eq!(fields(&t, 2)["status"], "dropped");
    assert!(closed(&t, 2));
}

#[test]
fn a_step_up_answers_only_an_open_or_asked_question() {
    let (t, _) = mem();
    seed_question(&t);
    // a task is not a question
    let r = refused(&t, &step_up(), answer_op(1, version(&t, 1), "approve"));
    assert_eq!(r.problems[0].code, "not_permitted");
    assert_eq!(r.problems[0].path, "/ops/0/id");
    // an answered question is not answered again
    run(
        &t,
        &step_up(),
        answer_op(2, version(&t, 2), "not now"),
        "su-first",
    );
    let r = refused(&t, &step_up(), answer_op(2, version(&t, 2), "approve"));
    assert_eq!(r.problems[0].code, "not_permitted");
    assert_eq!(fields(&t, 2)["answer"], "not now");
    // one that is not there
    let r = refused(&t, &step_up(), answer_op(9, 1, "approve"));
    assert_eq!(r.problems[0].code, "not_permitted");
}

#[test]
fn the_answer_digest_binds_the_item_the_choice_and_the_version() {
    let (t, _) = mem();
    seed_question(&t);
    // a second question, with the same choices
    run(
        &t,
        &agent(),
        json!([{"op": "ask", "on": ["FT-3"], "title": "Again?", "choices": ["approve", "not now"]}]),
        "ask-q2",
    );
    let digest = |n: u64, v: u32, a: &str| {
        let p = plan(&t, &step_up(), answer_op(n, v, a));
        t.step_up_action(&step_up(), p.n).expect("held")
    };
    let base = digest(2, version(&t, 2), "approve");
    // each plan has its own id, so compare the named ops directly
    let named = |n: u64, v: u32, a: &str| {
        flynnos_tron::step_up::action_digest(
            "portal:s-1",
            1,
            &answer_op(n, v, a),
            "same-plan-digest",
        )
    };
    let d = named(2, 2, "approve");
    assert_ne!(d, named(2, 2, "not now"), "another choice");
    assert_ne!(d, named(4, 2, "approve"), "another item");
    assert_ne!(d, named(2, 3, "approve"), "another version");
    assert_eq!(base.len(), 64);
}

#[test]
fn an_answer_on_a_version_that_changed_its_status_is_a_conflict() {
    let (t, _) = mem();
    seed_question(&t);
    let old = version(&t, 2);
    // the question moves on (its status) after the page showed it
    run(
        &t,
        &agent(),
        json!([{"op": "update", "id": "FT-2", "expected_version": format!("v:{old}"), "set": {"status": "open"}}]),
        "a-change",
    );
    let r = refused(&t, &step_up(), answer_op(2, old, "approve"));
    assert_eq!(r.lead, Some("conflict"), "{:?}", r.problems);
    assert!(fields(&t, 2).get("answer").is_none());
}

#[test]
fn a_plain_portal_person_cannot_answer_and_stays_human() {
    let (t, _) = mem();
    seed_question(&t);
    let me = Principal::web_human("flynn", "portal:s-1");
    assert_eq!(me.role(), flynnos_tron::Role::Human);
    let r = refused(&t, &me, answer_op(2, version(&t, 2), "approve"));
    assert_eq!(r.problems[0].code, "not_permitted");
    assert!(fields(&t, 2).get("answer").is_none());
    // a step-up still runs only one op: an answer beside another is refused
    let two = json!([
        {"op": "answer", "id": "FT-2", "expected_version": format!("v:{}", version(&t, 2)), "answer": "approve"},
        {"op": "tag", "id": "FT-1", "tags": ["x"]}
    ]);
    assert_eq!(
        refused(&t, &step_up(), two).problems[0].code,
        "not_permitted"
    );
}

/// FT-1503: the notes of a bulk close are records too, so they count when the
/// plan is made, not only at apply.
#[test]
fn notes_count_against_the_size_of_a_plan() {
    let (t, _) = mem();
    let a = agent();
    for n in 0..3 {
        let ops: Vec<Value> = (0..50)
            .map(|_| json!({"op":"create","kind":"chore","fields":{"title":"bulk"}}))
            .collect();
        run(&t, &a, Value::Array(ops), &format!("k-bulk-{n}"));
    }
    let close = |n: usize| {
        let ids: Vec<String> = (1..=n).map(|i| format!("FT-{i}")).collect();
        json!([{"op":"for_each","values":ids,"template":
            {"op":"close","id":"{value}","expected_version":"v:1","note":"checked"}}])
    };
    let r = refused(&t, &a, close(128));
    let p = r.problems[0].to_json();
    assert_eq!(p["code"], "too_many", "{p}");
    assert_eq!((&p["got"], &p["limit"]), (&json!(256), &json!(254)));
    assert_eq!(p["ops_per_plan"], 127);
    run(&t, &a, close(127), "k-bulk-close");
    assert!(closed(&t, 127) && !closed(&t, 128));
}

// -------------------------------------------- FT-1666 tags and links merge

/// Two open tasks, FT-1 and FT-2.
fn two_tasks<S: disc::Store>(t: &Tron<S>)
where
    S::Error: std::fmt::Debug,
{
    seed(t);
    run(
        t,
        &agent(),
        json!([{"op": "create", "kind": "task", "fields": {"title": "Order the cable"}}]),
        "second",
    );
}

#[test]
fn a_planned_tag_and_link_merge_with_what_another_writer_did_first() {
    let (t, _) = mem();
    two_tasks(&t);
    let a = agent();
    let b = Principal::mcp("claude", "s2");
    let p = plan(
        &t,
        &a,
        json!([
            {"op": "tag", "id": "FT-1", "tags": ["audit", "roof"]},
            {"op": "tag", "id": "FT-2", "tags": ["audit"]},
            {"op": "link", "from": "FT-1", "type": "relates", "to": "FT-2"}
        ]),
    );
    run(
        &t,
        &b,
        json!([
            {"op": "tag", "id": "FT-1", "tags": ["audit"]},
            {"op": "tag", "id": "FT-2", "tags": ["audit"]},
            {"op": "link", "from": "FT-2", "type": "relates", "to": "FT-1"}
        ]),
        "other",
    );
    apply(&t, &a, &p, "merge");
    assert_eq!(fields(&t, 1)["tags"], json!(["audit", "roof"]));
    assert_eq!(fields(&t, 2)["tags"], json!(["audit"]));
}

#[test]
fn a_stale_update_beside_a_merged_tag_still_conflicts() {
    let (t, _) = mem();
    two_tasks(&t);
    let a = agent();
    let b = Principal::mcp("claude", "s2");
    let p = plan(
        &t,
        &a,
        json!([
            {"op": "tag", "id": "FT-2", "tags": ["audit"]},
            {"op": "update", "id": "FT-1", "expected_version": "v:1", "set": {"priority": 3}}
        ]),
    );
    run(
        &t,
        &b,
        json!([
            {"op": "tag", "id": "FT-2", "tags": ["audit"]},
            {"op": "update", "id": "FT-1", "expected_version": "v:1", "set": {"priority": 2}}
        ]),
        "other",
    );
    let f = apply_err(&t, &a, &p, "stale");
    assert_eq!(f.code, "conflict");
    assert_eq!(fields(&t, 1)["priority"], 2);
}
