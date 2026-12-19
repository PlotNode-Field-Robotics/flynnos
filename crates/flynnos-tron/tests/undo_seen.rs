//! #109 interim undo (spec §8.2.3) and #114 the seen marker (spec §11.4).
//! Every id and value is synthetic.

use disc_store_file::{FileStore, MemStore, Recovery, SyncPolicy};
use flynnos_items::store::CounterRng;
use flynnos_items::{ManualClock, TestSchema};
use flynnos_tron::{
    ApplyErr, Done, OwnerProof, OwnerVerifier, Plugin, Plugins, Principal, RulePack, Tron,
    TronConfig, UNDO_WINDOW_MS,
};
use serde_json::{Value, json};
use std::sync::Arc;

struct TestVerifier;
impl OwnerVerifier for TestVerifier {
    fn verify(&self, session: &str, p: &OwnerProof) -> bool {
        p.key_id == "owner-key" && p.signature == b"ok" && p.signed == session.as_bytes()
    }
}

fn plugins() -> Plugins {
    let mut b = Plugins::builder();
    b.add(Plugin {
        schema: Arc::new(TestSchema::default()),
        ops: vec![],
        rules: RulePack::default(),
    })
    .unwrap();
    b.build()
}

fn boot_on<S: disc::Store>(s: S, clock: Arc<ManualClock>) -> Tron<S>
where
    S::Error: std::fmt::Debug,
{
    Tron::boot(
        s,
        plugins(),
        TronConfig {
            owner_verifier: Some(Arc::new(TestVerifier)),
            exporter: None,
            devices: None,
        },
        clock,
        Arc::new(CounterRng::default()),
    )
    .unwrap()
}

fn boot() -> (Tron<MemStore>, Arc<ManualClock>) {
    let clock = Arc::new(ManualClock::new(1_000_000));
    (boot_on(MemStore::new(), clock.clone()), clock)
}

fn agent() -> Principal {
    Principal::mcp("claude", "s1")
}

fn other() -> Principal {
    Principal::mcp("helper", "s9")
}

fn owner<S: disc::Store>(t: &Tron<S>) -> Principal
where
    S::Error: std::fmt::Debug,
{
    let cli = Principal::cli("flynn", "cli-1");
    let proof = OwnerProof {
        key_id: "owner-key".into(),
        signed: b"cli-1".to_vec(),
        signature: b"ok".to_vec(),
    };
    t.owner(&cli, &proof).expect("a valid proof")
}

/// Plan and apply; the receipt number.
fn run<S: disc::Store>(t: &Tron<S>, who: &Principal, ops: Value) -> u64
where
    S::Error: std::fmt::Debug,
{
    let p = t.plan(who, &ops, None).unwrap_or_else(|r| panic!("{r:?}"));
    let key = format!("k-{}", p.n);
    match t.apply(who, p.n, &key).unwrap() {
        Done::Applied(ok) => ok.committed.no,
        other => panic!("{other:?}"),
    }
}

fn undo<S: disc::Store>(t: &Tron<S>, who: &Principal, rc: u64) -> u64
where
    S::Error: std::fmt::Debug,
{
    run(
        t,
        who,
        json!([{"op": "undo", "receipt": format!("rc-{rc}")}]),
    )
}

fn id<S: disc::Store>(t: &Tron<S>, s: &str) -> u64
where
    S::Error: std::fmt::Debug,
{
    flynnos_items::plan::parse_id(&**t.reader().schema(), s).unwrap()
}

fn ver<S: disc::Store>(t: &Tron<S>, s: &str) -> String
where
    S::Error: std::fmt::Debug,
{
    let n = id(t, s);
    format!("v:{}", t.reader().read(|v, _| v.items[&n].version))
}

fn field<S: disc::Store>(t: &Tron<S>, s: &str, f: &str) -> Option<Value>
where
    S::Error: std::fmt::Debug,
{
    let n = id(t, s);
    t.reader().read(|v, _| v.items[&n].fields.get(f).cloned())
}

fn closed<S: disc::Store>(t: &Tron<S>, s: &str) -> Option<Option<String>>
where
    S::Error: std::fmt::Debug,
{
    let n = id(t, s);
    t.reader()
        .read(|v, _| v.items[&n].closed.as_ref().map(|c| c.resolution.clone()))
}

/// FT-1 (todo, tag a) and FT-2, by the agent.
fn seed<S: disc::Store>(t: &Tron<S>)
where
    S::Error: std::fmt::Debug,
{
    run(
        t,
        &agent(),
        json!([
            {"op": "create", "kind": "task", "fields": {"title": "One", "status": "todo", "tags": ["a"]}},
            {"op": "create", "kind": "task", "fields": {"title": "Two"}}
        ]),
    );
}

fn refusal<S: disc::Store>(t: &Tron<S>, who: &Principal, rc: u64) -> flynnos_items::Refused
where
    S::Error: std::fmt::Debug,
{
    t.plan(
        who,
        &json!([{"op": "undo", "receipt": format!("rc-{rc}")}]),
        None,
    )
    .unwrap_err()
}

// ------------------------------------------------------------------ undo

#[test]
fn undo_of_a_status_update_restores_it_and_an_unset_field_comes_back_unset() {
    let (t, _) = boot();
    seed(&t);
    let v = ver(&t, "FT-1");
    let rc = run(
        &t,
        &agent(),
        json!([{"op": "update", "id": "FT-1", "expected_version": v, "set": {"status": "doing", "priority": 2}, "unset": ["tags"]}]),
    );
    assert_eq!(field(&t, "FT-1", "status"), Some(json!("doing")));
    let p = t
        .plan(
            &agent(),
            &json!([{"op": "undo", "receipt": format!("rc-{rc}")}]),
            None,
        )
        .unwrap();
    // the preview has the undo's own row with its inverse ops
    let row = p
        .planned
        .preview
        .iter()
        .find(|r| r["op"] == "undo")
        .expect("an undo row");
    assert_eq!(row["receipt"], json!(format!("rc-{rc}")));
    assert_eq!(row["at"], json!("/ops/0"));
    assert_eq!(row["inverse"][0]["op"], json!("update"));
    // the inverse ops point back into the request
    assert!(
        p.planned
            .ops
            .iter()
            .all(|o| o.src.starts_with("/ops/0/undo/"))
    );
    let key = format!("k-{}", p.n);
    let un = match t.apply(&agent(), p.n, &key).unwrap() {
        Done::Applied(ok) => ok.committed.no,
        other => panic!("{other:?}"),
    };
    assert_eq!(field(&t, "FT-1", "status"), Some(json!("todo")));
    assert_eq!(field(&t, "FT-1", "priority"), None);
    assert_eq!(field(&t, "FT-1", "tags"), Some(json!(["a"])));
    // the undo's engine record names what it undid
    let blob = t.reader().read(|v, _| v.journal[&un].blob.clone());
    assert_eq!(blob["undoes"], json!([format!("rc-{rc}")]));
    // undo of the undo redoes
    undo(&t, &agent(), un);
    assert_eq!(field(&t, "FT-1", "status"), Some(json!("doing")));
    assert_eq!(field(&t, "FT-1", "priority"), Some(json!(2)));
    assert_eq!(field(&t, "FT-1", "tags"), None);
}

#[test]
fn undo_after_another_writer_changed_the_same_field_is_refused_naming_it() {
    let (t, _) = boot();
    seed(&t);
    let rc = run(
        &t,
        &agent(),
        json!([{"op": "update", "id": "FT-1", "expected_version": ver(&t, "FT-1"), "set": {"status": "doing", "title": "Uno"}}]),
    );
    run(
        &t,
        &other(),
        json!([{"op": "update", "id": "FT-1", "expected_version": ver(&t, "FT-1"), "set": {"status": "done"}}]),
    );
    let before = t.reader().head();
    let r = refusal(&t, &agent(), rc);
    assert_eq!(r.lead, Some("conflict"));
    assert_eq!(r.problems.len(), 1, "{r:?}");
    let p = &r.problems[0];
    assert_eq!(p.code, "conflict");
    assert_eq!(p.path, "/ops/0/receipt");
    assert!(p.message.contains("status"), "{}", p.message);
    assert!(p.message.contains("helper"), "{}", p.message);
    assert_eq!(r.conflicts[0].wanted, vec!["/fields/status".to_owned()]);
    // never a partial undo: the title, which nobody touched, stays too
    assert_eq!(field(&t, "FT-1", "title"), Some(json!("Uno")));
    assert_eq!(t.reader().head(), before);
}

#[test]
fn a_write_between_the_undo_plan_and_its_apply_refuses_the_apply() {
    let (t, _) = boot();
    seed(&t);
    let rc = run(
        &t,
        &agent(),
        json!([{"op": "update", "id": "FT-1", "expected_version": ver(&t, "FT-1"), "set": {"status": "doing"}}]),
    );
    let p = t
        .plan(
            &agent(),
            &json!([{"op": "undo", "receipt": format!("rc-{rc}")}]),
            None,
        )
        .unwrap();
    run(
        &t,
        &other(),
        json!([{"op": "update", "id": "FT-1", "expected_version": ver(&t, "FT-1"), "set": {"status": "done"}}]),
    );
    match t.apply(&agent(), p.n, "k-late") {
        Err(ApplyErr::Failed { failure, .. }) => assert_eq!(failure.code, "conflict"),
        other => panic!("{other:?}"),
    }
    assert_eq!(field(&t, "FT-1", "status"), Some(json!("done")));
}

#[test]
fn the_window_is_fifteen_minutes() {
    let (t, clock) = boot();
    seed(&t);
    let rc = run(
        &t,
        &agent(),
        json!([{"op": "update", "id": "FT-1", "expected_version": ver(&t, "FT-1"), "set": {"status": "doing"}}]),
    );
    clock.advance(UNDO_WINDOW_MS);
    // exactly at the limit it still works (plan only)
    assert!(
        t.plan(
            &agent(),
            &json!([{"op": "undo", "receipt": format!("rc-{rc}")}]),
            None
        )
        .is_ok()
    );
    clock.advance(1);
    let r = refusal(&t, &agent(), rc);
    assert_eq!(r.problems[0].code, "illegal_state");
    assert!(r.problems[0].message.contains("15 minutes"), "{r:?}");
}

#[test]
fn only_the_writer_or_the_owner_may_undo() {
    let (t, _) = boot();
    seed(&t);
    let rc = run(
        &t,
        &agent(),
        json!([{"op": "update", "id": "FT-1", "expected_version": ver(&t, "FT-1"), "set": {"status": "doing"}}]),
    );
    let r = refusal(&t, &other(), rc);
    assert_eq!(r.problems[0].code, "not_permitted");
    assert!(r.problems[0].message.contains("claude"), "{r:?}");
    // the same agent in a new session may
    assert!(
        t.plan(
            &Principal::mcp("claude", "s2"),
            &json!([{"op": "undo", "receipt": format!("rc-{rc}")}]),
            None
        )
        .is_ok()
    );
    // the owner may undo anyone's write
    let o = owner(&t);
    undo(&t, &o, rc);
    assert_eq!(field(&t, "FT-1", "status"), Some(json!("todo")));
}

#[test]
fn an_agent_undo_of_an_owner_set_field_needs_a_reason() {
    let (t, _) = boot();
    seed(&t);
    let o = owner(&t);
    let rc = run(
        &t,
        &agent(),
        json!([{"op": "update", "id": "FT-1", "expected_version": ver(&t, "FT-1"), "set": {"status": "doing"}}]),
    );
    // the owner sets it away and back: it holds what the receipt wrote, but
    // the owner set it last
    for s in ["todo", "doing"] {
        run(
            &t,
            &o,
            json!([{"op": "update", "id": "FT-1", "expected_version": ver(&t, "FT-1"), "set": {"status": s}}]),
        );
    }
    let r = refusal(&t, &agent(), rc);
    assert_eq!(r.problems[0].code, "not_permitted", "{r:?}");
    assert!(r.problems[0].rule.as_deref() == Some("KR-001"), "{r:?}");
    assert!(r.problems[0].path.starts_with("/ops/0/undo/0"), "{r:?}");
    let un = run(
        &t,
        &agent(),
        json!([{"op": "undo", "receipt": format!("rc-{rc}"), "reason": "set by mistake"}]),
    );
    assert_eq!(field(&t, "FT-1", "status"), Some(json!("todo")));
    let blob = t.reader().read(|v, _| v.journal[&un].blob.clone());
    assert_eq!(blob["reasons"]["0"], json!("set by mistake"));
    // the owner's own undo of an agent write needs no reason
    let rc = run(
        &t,
        &agent(),
        json!([{"op": "close", "id": "FT-2", "expected_version": ver(&t, "FT-2"), "resolution": "done"}]),
    );
    undo(&t, &o, rc);
    assert_eq!(closed(&t, "FT-2"), None);
}

#[test]
fn undo_of_a_close_with_a_comment_reopens_and_keeps_the_comment() {
    let (t, _) = boot();
    seed(&t);
    let v1 = ver(&t, "FT-1");
    let rc = run(
        &t,
        &agent(),
        json!([
            {"op": "update", "id": "FT-1", "expected_version": v1, "set": {"status": "done"}},
            {"op": "close", "id": "FT-1", "expected_version": v1, "resolution": "done"}
        ]),
    );
    let fid = id(&t, "FT-1");
    let c = match t.comment(&agent(), fid, "closing note", "k-note").unwrap() {
        Done::Applied(c) => c.no,
        other => panic!("{other:?}"),
    };
    // a comment alone cannot be undone
    let r = refusal(&t, &agent(), c);
    assert_eq!(r.problems[0].code, "not_supported");
    assert!(r.problems[0].message.contains("comments"), "{r:?}");
    undo(&t, &agent(), rc);
    assert_eq!(closed(&t, "FT-1"), None);
    assert_eq!(field(&t, "FT-1", "status"), Some(json!("todo")));
    assert_eq!(
        t.reader()
            .read(|v, _| v.comments.get(&fid).map_or(0, Vec::len)),
        1
    );
}

#[test]
fn a_receipt_of_comments_only_is_not_undoable() {
    // Comments are written by the fused comment writer, never inside a plan,
    // so on the interim engine a receipt holds either comments or changes.
    // (A receipt with both lists its comments under `kept` in the preview.)
    let (t, _) = boot();
    seed(&t);
    let fid = id(&t, "FT-1");
    let c = match t
        .comment_many(
            &agent(),
            &[(fid, "one".into()), (fid, "two".into())],
            "k-many",
        )
        .unwrap()
    {
        Done::Applied(c) => c.no,
        other => panic!("{other:?}"),
    };
    let r = refusal(&t, &agent(), c);
    assert_eq!(r.problems[0].code, "not_supported");
    assert!(
        r.problems[0].message.contains("only added comments"),
        "{r:?}"
    );
}

#[test]
fn undo_of_a_reopen_closes_with_the_resolution_before() {
    let (t, _) = boot();
    seed(&t);
    run(
        &t,
        &agent(),
        json!([{"op": "close", "id": "FT-2", "expected_version": ver(&t, "FT-2"), "resolution": "wont_do"}]),
    );
    let rc = run(
        &t,
        &agent(),
        json!([{"op": "reopen", "id": "FT-2", "expected_version": ver(&t, "FT-2")}]),
    );
    undo(&t, &agent(), rc);
    assert_eq!(closed(&t, "FT-2"), Some(Some("wont_do".into())));
}

#[test]
fn undo_of_a_close_after_a_reopen_is_refused() {
    let (t, _) = boot();
    seed(&t);
    let rc = run(
        &t,
        &agent(),
        json!([{"op": "close", "id": "FT-2", "expected_version": ver(&t, "FT-2"), "resolution": "done"}]),
    );
    run(
        &t,
        &other(),
        json!([{"op": "reopen", "id": "FT-2", "expected_version": ver(&t, "FT-2")}]),
    );
    let r = refusal(&t, &agent(), rc);
    assert_eq!(r.problems[0].code, "conflict");
    assert!(r.problems[0].message.contains("open now"), "{r:?}");
}

#[test]
fn undo_of_tag_and_untag_touches_only_the_tags_it_changed() {
    let (t, _) = boot();
    seed(&t);
    // "a" is already there: only "b" is really added
    let rc = run(
        &t,
        &agent(),
        json!([{"op": "tag", "id": "FT-1", "tags": ["a", "b"]}]),
    );
    undo(&t, &agent(), rc);
    assert_eq!(field(&t, "FT-1", "tags"), Some(json!(["a"])));
    let rc = run(
        &t,
        &agent(),
        json!([{"op": "untag", "id": "FT-1", "tags": ["a"]}]),
    );
    undo(&t, &agent(), rc);
    assert_eq!(field(&t, "FT-1", "tags"), Some(json!(["a"])));
    // changed again since: refused
    let rc = run(
        &t,
        &agent(),
        json!([{"op": "tag", "id": "FT-1", "tags": ["c"]}]),
    );
    run(
        &t,
        &other(),
        json!([{"op": "untag", "id": "FT-1", "tags": ["c"]}]),
    );
    run(
        &t,
        &other(),
        json!([{"op": "tag", "id": "FT-1", "tags": ["c"]}]),
    );
    let r = refusal(&t, &agent(), rc);
    assert_eq!(r.problems[0].code, "conflict");
    assert!(r.problems[0].message.contains("tag c"), "{r:?}");
}

#[test]
fn undo_of_a_link_removes_that_link_and_undo_of_an_unlink_relinks_as_a_new_record() {
    let (t, _) = boot();
    seed(&t);
    let rc = run(
        &t,
        &agent(),
        json!([{"op": "link", "from": "FT-1", "type": "blocks", "to": "FT-2", "note": "first"}]),
    );
    let live = |t: &Tron<MemStore>| -> Vec<(u64, Option<String>)> {
        t.reader()
            .read(|v, _| v.links.live().map(|r| (r.no, r.note.clone())).collect())
    };
    assert_eq!(live(&t), vec![(1, Some("first".into()))]);
    let un = undo(&t, &agent(), rc);
    assert!(live(&t).is_empty());
    // undo of that undo (an unlink) relinks by its ends: a new LK-n
    let re = undo(&t, &agent(), un);
    assert_eq!(live(&t), vec![(2, Some("first".into()))]);
    // and undo of the relink removes LK-2
    undo(&t, &agent(), re);
    assert!(live(&t).is_empty());
    // an unlink by number, undone
    let rc = run(
        &t,
        &agent(),
        json!([{"op": "link", "from": "FT-2", "type": "relates", "to": "FT-1"}]),
    );
    let _ = rc;
    let lk = live(&t)[0].0;
    let rc = run(
        &t,
        &agent(),
        json!([{"op": "unlink", "link": format!("LK-{lk}")}]),
    );
    undo(&t, &agent(), rc);
    assert_eq!(live(&t).len(), 1);
    assert!(live(&t)[0].0 > lk, "numbers are never reused");
}

#[test]
fn undo_of_a_link_already_removed_or_an_unlink_relinked_is_refused() {
    let (t, _) = boot();
    seed(&t);
    let rc = run(
        &t,
        &agent(),
        json!([{"op": "link", "from": "FT-1", "type": "blocks", "to": "FT-2"}]),
    );
    run(&t, &other(), json!([{"op": "unlink", "link": "LK-1"}]));
    // FT-1004: nothing left to undo, and it says which link was gone
    let r = refusal(&t, &agent(), rc);
    assert_eq!(r.problems[0].code, "illegal_state");
    assert!(r.problems[0].message.contains("already removed"), "{r:?}");
    // an unlink whose link was made again by someone else
    run(
        &t,
        &agent(),
        json!([{"op": "link", "from": "FT-1", "type": "relates", "to": "FT-2"}]),
    );
    let lk = t.reader().read(|v, _| v.links.live().next().unwrap().no);
    let rc = run(
        &t,
        &agent(),
        json!([{"op": "unlink", "link": format!("LK-{lk}")}]),
    );
    run(
        &t,
        &other(),
        json!([{"op": "link", "from": "FT-1", "type": "relates", "to": "FT-2"}]),
    );
    // FT-1004: it is the only thing in the receipt, so there is nothing left
    // to undo, and the refusal says the link is live again
    let r = refusal(&t, &agent(), rc);
    assert_eq!(r.problems[0].code, "illegal_state");
    assert!(r.problems[0].message.contains("live again"), "{r:?}");
}

#[test]
fn relinking_that_would_break_a_link_rule_is_refused() {
    let (t, _) = boot();
    seed(&t);
    run(
        &t,
        &agent(),
        json!([{"op": "link", "from": "FT-1", "type": "blocks", "to": "FT-2"}]),
    );
    let rc = run(&t, &agent(), json!([{"op": "unlink", "link": "LK-1"}]));
    // FT-2 blocks FT-1 now: re-adding FT-1 blocks FT-2 would make a loop
    run(
        &t,
        &agent(),
        json!([{"op": "link", "from": "FT-2", "type": "blocks", "to": "FT-1"}]),
    );
    let r = refusal(&t, &agent(), rc);
    assert_eq!(r.problems[0].code, "cycle", "{r:?}");
    assert!(r.problems[0].path.starts_with("/ops/0/undo/0"), "{r:?}");
}

#[test]
fn other_ops_are_not_supported_and_name_the_op() {
    let (t, _) = boot();
    seed(&t);
    let rc = run(
        &t,
        &agent(),
        json!([{"op": "update", "id": "FT-2", "expected_version": ver(&t, "FT-2"), "set": {"kind": "epic"}}]),
    );
    let r = refusal(&t, &agent(), rc);
    assert_eq!(r.problems[0].code, "not_supported");
    assert!(r.problems[0].message.contains("kind"), "{r:?}");
    run(
        &t,
        &agent(),
        json!([{"op": "create", "kind": "task", "fields": {"title": "x"}}]),
    );
    let rc = run(
        &t,
        &agent(),
        json!([{"op": "void", "id": "FT-3", "expected_version": ver(&t, "FT-3")}]),
    );
    // FT-1003: undo covers a void now: the item comes back
    let n = id(&t, "FT-3");
    assert!(t.reader().read(|v, _| v.items[&n].voided));
    undo(&t, &agent(), rc);
    assert!(!t.reader().read(|v, _| v.items[&n].voided));
    // a claim's receipt
    let g = match t
        .claim(&agent(), &[id(&t, "FT-1")], 60_000, None, "k-claim")
        .unwrap()
    {
        Done::Applied(g) => g.committed.no,
        other => panic!("{other:?}"),
    };
    let r = refusal(&t, &agent(), g);
    assert_eq!(r.problems[0].code, "not_supported");
    assert!(r.problems[0].message.contains("claim"), "{r:?}");
    // nonsense
    let r = t
        .plan(&agent(), &json!([{"op": "undo", "receipt": "12"}]), None)
        .unwrap_err();
    assert_eq!(r.problems[0].code, "invalid_argument");
    let r = t
        .plan(
            &agent(),
            &json!([{"op": "undo", "receipt": "rc-999"}]),
            None,
        )
        .unwrap_err();
    assert_eq!(r.problems[0].code, "not_found");
    let r = t
        .plan(
            &agent(),
            &json!([{"op": "undo", "receipt": "rc-1", "id": "FT-1"}]),
            None,
        )
        .unwrap_err();
    assert_eq!(r.problems[0].path, "/ops/0/id");
}

#[test]
fn an_undo_mixed_with_other_ops_keeps_their_paths() {
    let (t, _) = boot();
    seed(&t);
    let rc = run(
        &t,
        &agent(),
        json!([{"op": "tag", "id": "FT-1", "tags": ["x", "y"]}]),
    );
    // the op after the undo has a bad field: its path is still /ops/1
    let r = t
        .plan(
            &agent(),
            &json!([
                {"op": "undo", "receipt": format!("rc-{rc}")},
                {"op": "update", "id": "FT-2", "expected_version": ver(&t, "FT-2"), "set": {"nope": 1}}
            ]),
            None,
        )
        .unwrap_err();
    assert!(
        r.problems.iter().all(|p| p.path.starts_with("/ops/1")),
        "{r:?}"
    );
}

#[test]
fn plugins_cannot_register_an_op_named_undo() {
    use flynnos_tron::{OpCtx, OpSpec, Role};
    fn h(_: &OpCtx<'_>, op: &Value) -> Result<Value, Vec<flynnos_items::schema::Problem>> {
        Ok(op.clone())
    }
    let mut b = Plugins::builder();
    let e = b
        .add(Plugin {
            schema: Arc::new(TestSchema::default()),
            ops: vec![OpSpec {
                op: "undo",
                kinds: &["task"],
                roles: &[Role::Owner],
                handler: h,
            }],
            rules: RulePack::default(),
        })
        .err();
    assert!(e.is_some());
}

// ------------------------------------------------------------ seen marker

#[test]
fn marking_seen_leaves_the_ticket_alone_and_a_later_write_shows_what_changed() {
    let (t, _) = boot();
    seed(&t);
    let o = owner(&t);
    let f1 = id(&t, "FT-1");
    let before = (
        ver(&t, "FT-1"),
        t.reader().read(|v, _| v.items[&f1].history.len()),
    );
    let rows = t.since_seen("flynn", &[f1]);
    assert_eq!(rows[0].seen, None);
    assert!(rows[0].unseen, "never looked at");
    let out = t.mark_seen(&o, &[(f1, None)]).unwrap();
    assert_eq!(out.moved, 1);
    assert!(out.receipt.is_some());
    // no version bump, no history entry
    assert_eq!(
        (
            ver(&t, "FT-1"),
            t.reader().read(|v, _| v.items[&f1].history.len())
        ),
        before
    );
    let rows = t.since_seen("flynn", &[f1]);
    assert_eq!(rows[0].seen, Some(rows[0].version));
    assert!(!rows[0].unseen);
    assert!(rows[0].changes.is_empty());
    // marking again moves nothing and writes nothing
    let head = t.reader().head();
    let again = t.mark_seen(&o, &[(f1, None)]).unwrap();
    assert_eq!((again.moved, again.receipt), (0, None));
    assert_eq!(t.reader().head(), head);
    // an agent write with a reason
    run(
        &t,
        &agent(),
        json!([{"op": "update", "id": "FT-1", "expected_version": ver(&t, "FT-1"), "set": {"status": "doing"}, "reason": "started on it"}]),
    );
    let rows = t.since_seen("flynn", &[f1]);
    let r = &rows[0];
    assert!(r.unseen);
    assert_eq!(r.fields(), vec!["/fields/status".to_owned()]);
    assert_eq!(r.changes[0].agent, "claude");
    assert_eq!(r.changes[0].reasons, vec!["started on it".to_owned()]);
    assert_eq!(r.changes[0].role.as_deref(), Some("agent"));
    assert!(!r.changes[0].mine);
    // the owner's own write after the marker does not make it unseen
    t.mark_seen(&o, &[(f1, None)]).unwrap();
    run(
        &t,
        &o,
        json!([{"op": "update", "id": "FT-1", "expected_version": ver(&t, "FT-1"), "set": {"priority": 1}}]),
    );
    let rows = t.since_seen("flynn", &[f1]);
    assert!(!rows[0].unseen);
    assert!(rows[0].changes[0].mine);
}

#[test]
fn marks_are_per_user_merge_forward_and_never_conflict() {
    let (t, _) = boot();
    seed(&t);
    let o = owner(&t);
    let f1 = id(&t, "FT-1");
    run(
        &t,
        &agent(),
        json!([{"op": "update", "id": "FT-1", "expected_version": ver(&t, "FT-1"), "set": {"status": "doing"}}]),
    );
    // seen at v:2 (current), then a stale client says v:1: stays at v:2
    t.mark_seen(&o, &[(f1, None)]).unwrap();
    let out = t.mark_seen(&o, &[(f1, Some(1))]).unwrap();
    assert_eq!(out.moved, 0);
    assert_eq!(t.seen("flynn")[&f1], 2);
    // another user has its own markers
    assert!(t.seen("claude").is_empty());
    // a version that does not exist yet, and an item that does not
    assert_eq!(
        t.mark_seen(&o, &[(f1, Some(9))]).unwrap_err().code,
        "invalid_argument"
    );
    assert_eq!(
        t.mark_seen(&o, &[(999, None)]).unwrap_err().code,
        "not_found"
    );
    // marking seen while someone holds a claim on the item is fine
    t.claim(&agent(), &[f1], 60_000, None, "k-cl").unwrap();
    t.mark_seen(&agent(), &[(f1, None)]).unwrap();
    // and a plan that read FT-1 before the mark still applies
    let p = t
        .plan(
            &other(),
            &json!([{"op": "tag", "id": "FT-2", "tags": ["z"]}]),
            None,
        )
        .unwrap();
    t.mark_seen(&o, &[(id(&t, "FT-2"), None)]).unwrap();
    assert!(matches!(
        t.apply(&other(), p.n, "k-tag").unwrap(),
        Done::Applied(_)
    ));
    // a seen write cannot be undone
    let rc = t
        .reader()
        .read(|v, _| *v.journal.keys().next_back().unwrap());
    let _ = rc;
    let o2 = t.mark_seen(&agent(), &[(id(&t, "FT-2"), None)]).unwrap();
    let r = refusal(&t, &agent(), o2.receipt.unwrap());
    assert_eq!(r.problems[0].code, "not_supported");
}

#[test]
fn mark_all_seen_marks_every_item() {
    let (t, _) = boot();
    seed(&t);
    let o = owner(&t);
    let out = t.mark_all_seen(&o).unwrap();
    assert_eq!(out.moved, 2);
    let rows = t.since_seen("flynn", &[id(&t, "FT-1"), id(&t, "FT-2")]);
    assert!(rows.iter().all(|r| !r.unseen));
}

#[test]
fn seen_markers_survive_a_rebuild_from_the_ledger() {
    let dir = std::env::temp_dir().join(format!("flynnos-tron-seen-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("ledger.disc");
    let _ = std::fs::remove_file(&path);
    let file = || FileStore::open(&path, SyncPolicy::Always, Recovery::Refuse).unwrap();
    let clock = Arc::new(ManualClock::new(1_000_000));
    let f1;
    {
        let t = boot_on(file(), clock.clone());
        seed(&t);
        f1 = id(&t, "FT-1");
        let o = owner(&t);
        t.mark_seen(&o, &[(f1, None)]).unwrap();
        t.sync().unwrap();
    }
    let t = boot_on(file(), clock);
    assert_eq!(t.seen("flynn").get(&f1), Some(&1));
    assert!(!t.since_seen("flynn", &[f1])[0].unseen);
    drop(t);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn mark_seen_applies_inline_with_a_key_that_survives_a_restart() {
    let (t, _) = boot();
    seed(&t);
    let o = owner(&t);
    let f1 = id(&t, "FT-1");
    let ops = json!([{"op": "mark_seen", "ids": ["FT-1"]}, {"op": "mark_seen", "items": {"FT-2": "v:1"}}]);
    let rc = match t.mark_seen_inline(&o, &ops, "k-inline-1").unwrap() {
        Done::Applied(out) => {
            assert_eq!(out.moved, 2);
            out.receipt.unwrap()
        }
        other => panic!("{other:?}"),
    };
    assert_eq!(t.seen("flynn")[&f1], 1);
    match t.mark_seen_inline(&o, &ops, "k-inline-1").unwrap() {
        Done::Replay { rc: r, .. } => assert_eq!(r, rc),
        other => panic!("{other:?}"),
    }
    assert!(matches!(
        t.mark_seen_inline(&o, &json!([{"op": "mark_seen", "all": true}]), "k-inline-1")
            .unwrap(),
        Done::Reused { .. }
    ));
    t.forget_memory();
    assert!(t.key_known_after_restart("flynn", "k-inline-1"));
    // only merge-safe ops go inline
    let e = t
        .mark_seen_inline(&o, &json!([{"op": "update", "id": "FT-1"}]), "k-inline-2")
        .unwrap_err();
    assert_eq!(e.code, "not_supported");
    let e = t
        .mark_seen_inline(
            &o,
            &json!([{"op": "mark_seen", "ids": ["FT-1"], "all": true}]),
            "k-inline-3",
        )
        .unwrap_err();
    assert_eq!(e.code, "invalid_argument");
    // and mark_seen is not a plan op
    let r = t
        .plan(&o, &json!([{"op": "mark_seen", "ids": ["FT-1"]}]), None)
        .unwrap_err();
    assert_eq!(r.problems[0].code, "not_supported");
}

/// What a page may rely on when the answer to an apply was lost (FT-694):
/// the same plan under the same key is the first write again, past the plan's
/// life and after a restart; one that wrote nothing is gone, never made late.
#[test]
fn an_apply_sent_again_is_the_first_write_past_its_plans_life_and_a_restart() {
    let (t, clock) = boot();
    seed(&t);
    let me = Principal::web_human("flynn", "portal:s-1");
    let ops = json!([{"op": "create", "kind": "task", "fields": {"title": "Synthetic"}}]);
    let plan = || t.plan(&me, &ops, None).unwrap().n;
    let n = plan();
    let rc = match t.apply(&me, n, "k-again-01").unwrap() {
        Done::Applied(a) => a.committed.no,
        other => panic!("{other:?}"),
    };
    let head = t.reader().head();
    let again = || match t.apply(&me, n, "k-again-01").unwrap() {
        Done::Replay { rc: r, .. } => assert_eq!(r, rc),
        other => panic!("{other:?}"),
    };
    again();
    clock.advance(flynnos_tron::PLAN_TTL_MS + 1);
    again();
    t.forget_memory();
    again();
    // never applied: expired, then used up; and gone after a restart
    let late = plan();
    clock.advance(flynnos_tron::PLAN_TTL_MS + 1);
    let r = t.apply(&me, late, "k-again-02");
    assert!(matches!(r, Err(flynnos_tron::ApplyErr::Expired)));
    let r = t.apply(&me, late, "k-again-02");
    assert!(matches!(r, Err(flynnos_tron::ApplyErr::NotFound)));
    let held = plan();
    t.forget_memory();
    let r = t.apply(&me, held, "k-again-03");
    assert!(matches!(r, Err(flynnos_tron::ApplyErr::NotFound)));
    assert_eq!(t.reader().head(), head, "nothing more was written");
}

// ------------------------------------------------------- review fixes

#[test]
fn a_name_alone_never_undoes_the_owners_write() {
    let (t, _) = boot();
    seed(&t);
    let o = owner(&t);
    let rc = run(
        &t,
        &o,
        json!([{"op": "update", "id": "FT-1", "expected_version": ver(&t, "FT-1"), "set": {"status": "doing"}}]),
    );
    // an MCP caller asserting the owner's agent name, with a reason
    let evil = Principal::mcp("flynn", "evil");
    let r = t
        .plan(
            &evil,
            &json!([{"op": "undo", "receipt": format!("rc-{rc}"), "reason": "trust me"}]),
            None,
        )
        .unwrap_err();
    assert_eq!(r.problems[0].code, "not_permitted", "{r:?}");
    assert!(r.problems[0].message.contains("owner"), "{r:?}");
    // and an agent's write is undone only by that agent in the same role
    let rc = run(
        &t,
        &agent(),
        json!([{"op": "update", "id": "FT-1", "expected_version": ver(&t, "FT-1"), "set": {"priority": 2}}]),
    );
    let as_connector = Principal::connector("claude", "c-2");
    let r = refusal(&t, &as_connector, rc);
    assert_eq!(r.problems[0].code, "not_permitted", "{r:?}");
}

#[test]
fn an_undo_restores_the_setter_too_so_kr_001_still_guards_the_owners_value() {
    let (t, _) = boot();
    seed(&t);
    let o = owner(&t);
    run(
        &t,
        &o,
        json!([{"op": "update", "id": "FT-1", "expected_version": ver(&t, "FT-1"), "set": {"status": "doing"}}]),
    );
    let rc = run(
        &t,
        &agent(),
        json!([{"op": "update", "id": "FT-1", "expected_version": ver(&t, "FT-1"), "set": {"status": "done"}, "reason": "finished"}]),
    );
    // claude set it last, so its own undo needs no reason
    let un = undo(&t, &agent(), rc);
    assert_eq!(field(&t, "FT-1", "status"), Some(json!("doing")));
    let blob = t.reader().read(|v, _| v.journal[&un].blob.clone());
    assert_eq!(blob["restored"], json!([["FT-1", "/fields/status", rc]]));
    // the value is the owner's again: another agent needs a reason
    let r = t
        .plan(
            &other(),
            &json!([{"op": "update", "id": "FT-1", "expected_version": ver(&t, "FT-1"), "set": {"status": "todo"}}]),
            None,
        )
        .unwrap_err();
    assert_eq!(r.problems[0].code, "not_permitted", "{r:?}");
    assert!(r.problems[0].rule.as_deref() == Some("KR-001"), "{r:?}");
    // undo of the undo changes the owner's value again: it needs a reason,
    // and then claude is the setter of what it puts back
    let r = refusal(&t, &agent(), un);
    assert!(r.problems[0].rule.as_deref() == Some("KR-001"), "{r:?}");
    run(
        &t,
        &agent(),
        json!([{"op": "undo", "receipt": format!("rc-{un}"), "reason": "it was done after all"}]),
    );
    assert_eq!(field(&t, "FT-1", "status"), Some(json!("done")));
    run(
        &t,
        &other(),
        json!([{"op": "update", "id": "FT-1", "expected_version": ver(&t, "FT-1"), "set": {"status": "todo"}}]),
    );
}

#[test]
fn the_window_is_checked_again_at_apply() {
    let (t, clock) = boot();
    seed(&t);
    let rc = run(
        &t,
        &agent(),
        json!([{"op": "update", "id": "FT-1", "expected_version": ver(&t, "FT-1"), "set": {"status": "doing"}}]),
    );
    clock.advance(UNDO_WINDOW_MS - 60_000);
    let p = t
        .plan(
            &agent(),
            &json!([{"op": "undo", "receipt": format!("rc-{rc}")}]),
            None,
        )
        .unwrap();
    // the plan is still live (10 minutes), the window is not
    clock.advance(120_000);
    match t.apply(&agent(), p.n, "k-late-window") {
        Err(ApplyErr::Failed { failure, .. }) => {
            assert_eq!(failure.code, "illegal_state");
            assert!(failure.message.contains("window"), "{}", failure.message);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(field(&t, "FT-1", "status"), Some(json!("doing")));
}

#[test]
fn the_same_receipt_twice_in_one_batch_is_refused() {
    let (t, _) = boot();
    seed(&t);
    let rc = run(
        &t,
        &agent(),
        json!([{"op": "tag", "id": "FT-1", "tags": ["x"]}]),
    );
    let r = t
        .plan(
            &agent(),
            &json!([
                {"op": "undo", "receipt": format!("rc-{rc}")},
                {"op": "undo", "receipt": format!("rc-{rc}")}
            ]),
            None,
        )
        .unwrap_err();
    assert_eq!(r.problems.len(), 1, "{r:?}");
    assert_eq!(r.problems[0].path, "/ops/1/receipt");
}

#[test]
fn inline_mark_seen_of_many_items_is_one_batch_under_one_key() {
    let (t, _) = boot();
    for b in 0..21 {
        let ops: Vec<Value> = (0..50)
            .map(|i| json!({"op": "create", "kind": "task", "fields": {"title": format!("t{b}-{i}")}}))
            .collect();
        run(&t, &agent(), Value::Array(ops));
    }
    let o = owner(&t);
    let ops = json!([{"op": "mark_seen", "all": true}]);
    let out = match t.mark_seen_inline(&o, &ops, "k-all-1").unwrap() {
        Done::Applied(out) => out,
        other => panic!("{other:?}"),
    };
    assert_eq!(out.moved, 1050);
    assert_eq!(t.seen("flynn").len(), 1050);
    let rc = out.receipt.unwrap();
    match t.mark_seen_inline(&o, &ops, "k-all-1").unwrap() {
        Done::Replay { rc: r, .. } => {
            assert_eq!(r, rc);
            let again = t.mark_seen_replayed(&o, &ops, "k-all-1", r).unwrap();
            assert_eq!((again.moved, again.marks.len()), (1050, 1050));
        }
        other => panic!("{other:?}"),
    }
}

mod answers {
    use super::*;
    use flynnos_items::Schema;
    use flynnos_items::schema::{FieldSpec, FieldType, KindSpec, LinkType, Questions};

    struct Q(Vec<KindSpec>, bool);
    impl Schema for Q {
        fn name(&self) -> &str {
            "undo-questions-test/1"
        }
        fn kinds(&self) -> &[KindSpec] {
            &self.0
        }
        fn link_types(&self) -> &[LinkType] {
            &[]
        }
        fn summary_fields(&self) -> &[&str] {
            &["title", "status"]
        }
        fn questions(&self) -> Option<Questions> {
            self.1.then(|| Questions {
                kind: "question".into(),
                asked: "asked".into(),
                answered: "answered".into(),
            })
        }
    }

    fn boot_q() -> Tron<MemStore> {
        boot_q_on(MemStore::new(), true)
    }

    fn boot_q_on<S: disc::Store>(store: S, gate: bool) -> Tron<S>
    where
        S::Error: std::fmt::Debug,
    {
        let mut b = Plugins::builder();
        b.add(Plugin {
            schema: Arc::new(Q(
                vec![KindSpec {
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
                        FieldSpec::new("note", FieldType::Text { max: 200 }, false, ""),
                        FieldSpec::new("answer", FieldType::Text { max: 8000 }, false, ""),
                    ],
                }],
                gate,
            )),
            ops: vec![],
            rules: RulePack::default(),
        })
        .unwrap();
        Tron::boot(
            store,
            b.build(),
            TronConfig {
                owner_verifier: Some(Arc::new(TestVerifier)),
                exporter: None,
                devices: None,
            },
            Arc::new(ManualClock::new(1_000_000)),
            Arc::new(CounterRng::default()),
        )
        .unwrap()
    }

    #[test]
    fn an_agent_undo_can_never_revert_or_unset_the_owners_answer() {
        let t = boot_q();
        run(
            &t,
            &agent(),
            json!([{"op": "create", "kind": "question", "fields": {"title": "Which one?", "status": "open"}}]),
        );
        let o = owner(&t);
        let rc = run(
            &t,
            &o,
            json!([{"op": "answer", "id": "FT-1", "expected_version": ver(&t, "FT-1"), "answer": "the black one"}]),
        );
        assert_eq!(field(&t, "FT-1", "answer"), Some(json!("the black one")));
        // not the agent's write, whatever name or reason it sends
        for who in [agent(), Principal::mcp("flynn", "evil")] {
            let r = t
                .plan(
                    &who,
                    &json!([{"op": "undo", "receipt": format!("rc-{rc}"), "reason": "please"}]),
                    None,
                )
                .unwrap_err();
            assert_eq!(r.problems[0].code, "not_permitted", "{r:?}");
        }
        assert_eq!(field(&t, "FT-1", "answer"), Some(json!("the black one")));
        // the owner's own undo goes through the planner like any write
        undo(&t, &o, rc);
        assert_eq!(field(&t, "FT-1", "answer"), None);
    }

    #[test]
    fn the_planners_answer_gate_judges_an_undos_inverse_ops() {
        // An agent's write of `answer` cannot be made now (F-025). One made
        // before the gate existed (the same store opened without it) is
        // still the agent's to undo, and its undo would unset the answer:
        // the planner's gate refuses the inverse op like any other.
        let dir = std::env::temp_dir().join(format!("flynnos-undo-f025-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("ledger.disc");
        let _ = std::fs::remove_file(&path);
        let file = || FileStore::open(&path, SyncPolicy::Always, Recovery::Refuse).unwrap();
        let rc;
        {
            let t = boot_q_on(file(), false);
            run(
                &t,
                &agent(),
                json!([{"op": "create", "kind": "question", "fields": {"title": "Which one?", "status": "open"}}]),
            );
            rc = run(
                &t,
                &agent(),
                json!([{"op": "update", "id": "FT-1", "expected_version": "v:1", "set": {"answer": "a guess"}}]),
            );
            t.sync().unwrap();
        }
        let t = boot_q_on(file(), true);
        let r = t
            .plan(
                &agent(),
                &json!([{"op": "undo", "receipt": format!("rc-{rc}"), "reason": "wrong"}]),
                None,
            )
            .unwrap_err();
        assert_eq!(r.problems[0].code, "not_permitted", "{r:?}");
        // the undo would unset the answer, so the refusal points at its unset
        assert_eq!(r.problems[0].path, "/ops/0/undo/0/unset", "{r:?}");
        // the owner may
        undo(&t, &owner(&t), rc);
        assert_eq!(field(&t, "FT-1", "answer"), None);
        drop(t);
        let _ = std::fs::remove_file(&path);
    }
}

#[test]
fn a_link_an_undo_makes_again_is_still_the_owners() {
    let (t, _) = boot();
    seed(&t);
    let o = owner(&t);
    run(
        &t,
        &o,
        json!([{"op": "link", "from": "FT-1", "type": "relates", "to": "FT-2"}]),
    );
    let lk = t.reader().read(|v, _| v.links.live().next().unwrap().no);
    // removing the owner's link needs a reason
    let r = t
        .plan(
            &agent(),
            &json!([{"op": "unlink", "link": format!("LK-{lk}")}]),
            None,
        )
        .unwrap_err();
    assert!(r.problems[0].rule.as_deref() == Some("KR-001"), "{r:?}");
    let rc = run(
        &t,
        &agent(),
        json!([{"op": "unlink", "link": format!("LK-{lk}"), "reason": "wrong item"}]),
    );
    let un = undo(&t, &agent(), rc);
    let again = t.reader().read(|v, _| v.links.live().next().unwrap().no);
    assert!(again > lk, "a new record");
    let blob = t.reader().read(|v, _| v.journal[&un].blob.clone());
    assert_eq!(
        blob["restored"],
        json!([["link", "FT-1", "relates", "FT-2", rc]])
    );
    // the new record stands for the owner's link: another agent needs a reason
    let r = t
        .plan(
            &other(),
            &json!([{"op": "unlink", "link": format!("LK-{again}")}]),
            None,
        )
        .unwrap_err();
    assert_eq!(r.problems[0].code, "not_permitted", "{r:?}");
    assert!(r.problems[0].rule.as_deref() == Some("KR-001"), "{r:?}");
    run(
        &t,
        &other(),
        json!([{"op": "unlink", "link": format!("LK-{again}"), "reason": "really gone"}]),
    );
    // an agent's own link made again by its undo stays the agent's
    let mine = run(
        &t,
        &agent(),
        json!([{"op": "link", "from": "FT-2", "type": "blocks", "to": "FT-1"}]),
    );
    let _ = mine;
    let lk2 = t
        .reader()
        .read(|v, _| v.links.live().find(|r| r.ty == "blocks").unwrap().no);
    let rc = run(
        &t,
        &agent(),
        json!([{"op": "unlink", "link": format!("LK-{lk2}")}]),
    );
    undo(&t, &agent(), rc);
    let lk3 = t
        .reader()
        .read(|v, _| v.links.live().find(|r| r.ty == "blocks").unwrap().no);
    run(
        &t,
        &other(),
        json!([{"op": "unlink", "link": format!("LK-{lk3}")}]),
    );
}

#[test]
fn an_undo_restores_the_closer_of_open_or_closed() {
    let (t, _) = boot();
    seed(&t);
    let o = owner(&t);
    run(
        &t,
        &o,
        json!([{"op": "close", "id": "FT-1", "expected_version": ver(&t, "FT-1"), "resolution": "done"}]),
    );
    let rc = run(
        &t,
        &agent(),
        json!([{"op": "reopen", "id": "FT-1", "expected_version": ver(&t, "FT-1"), "reason": "not done"}]),
    );
    let un = undo(&t, &agent(), rc);
    assert_eq!(closed(&t, "FT-1"), Some(Some("done".into())));
    let blob = t.reader().read(|v, _| v.journal[&un].blob.clone());
    assert_eq!(blob["restored"], json!([["FT-1", "/closed", rc]]));
    // closed by the owner again, as far as KR-001 is concerned
    let r = t
        .plan(
            &other(),
            &json!([{"op": "reopen", "id": "FT-1", "expected_version": ver(&t, "FT-1")}]),
            None,
        )
        .unwrap_err();
    assert_eq!(r.problems[0].code, "not_permitted", "{r:?}");
    assert!(r.problems[0].rule.as_deref() == Some("KR-001"), "{r:?}");
}

#[test]
fn an_undo_restores_the_setter_of_the_tags() {
    let (t, _) = boot();
    seed(&t);
    let o = owner(&t);
    run(
        &t,
        &o,
        json!([{"op": "tag", "id": "FT-2", "tags": ["solar"]}]),
    );
    let r = t
        .plan(
            &agent(),
            &json!([{"op": "untag", "id": "FT-2", "tags": ["solar"]}]),
            None,
        )
        .unwrap_err();
    assert!(r.problems[0].rule.as_deref() == Some("KR-001"), "{r:?}");
    let rc = run(
        &t,
        &agent(),
        json!([{"op": "untag", "id": "FT-2", "tags": ["solar"], "reason": "not solar"}]),
    );
    let un = undo(&t, &agent(), rc);
    assert_eq!(field(&t, "FT-2", "tags"), Some(json!(["solar"])));
    let blob = t.reader().read(|v, _| v.journal[&un].blob.clone());
    assert_eq!(blob["restored"], json!([["FT-2", "/fields/tags", rc]]));
    let r = t
        .plan(
            &other(),
            &json!([{"op": "untag", "id": "FT-2", "tags": ["solar"]}]),
            None,
        )
        .unwrap_err();
    assert_eq!(r.problems[0].code, "not_permitted", "{r:?}");
    assert!(r.problems[0].rule.as_deref() == Some("KR-001"), "{r:?}");
}

#[test]
fn inline_mark_all_seen_skips_voided_items() {
    let (t, _) = boot();
    seed(&t);
    run(
        &t,
        &agent(),
        json!([{"op": "void", "id": "FT-2", "expected_version": ver(&t, "FT-2")}]),
    );
    let o = owner(&t);
    let out = match t
        .mark_seen_inline(&o, &json!([{"op": "mark_seen", "all": true}]), "k-all-void")
        .unwrap()
    {
        Done::Applied(out) => out,
        other => panic!("{other:?}"),
    };
    assert_eq!(out.moved, 1);
    assert!(!t.seen("flynn").contains_key(&id(&t, "FT-2")));
}

#[test]
fn ft612_undo_of_an_undone_receipt_says_so_once() {
    let (t, _) = boot();
    seed(&t);
    let rc = run(
        &t,
        &agent(),
        json!([{"op": "close", "id": "FT-2", "expected_version": ver(&t, "FT-2"), "resolution": "done"}]),
    );
    let un = undo(&t, &agent(), rc);
    let r = refusal(&t, &agent(), rc);
    assert_eq!(r.problems.len(), 1, "{r:?}");
    assert_eq!(r.problems[0].code, "illegal_state", "{r:?}");
    assert!(
        r.problems[0]
            .message
            .contains(&format!("already undone by rc-{un}")),
        "{r:?}"
    );
    assert!(r.conflicts.is_empty(), "{r:?}");
    // the Portal's yes/no reads the same answer
    let me = agent();
    let why = t
        .reader()
        .read(|v, now| flynnos_tron::undo::undo_refusal(v, now, &me, rc));
    assert_eq!(why.map(|w| w.0), Some("illegal_state".to_owned()));
    // once the undo is undone (a redo), the receipt may be undone again
    undo(&t, &agent(), un);
    assert_eq!(closed(&t, "FT-2"), Some(Some("done".into())));
    undo(&t, &agent(), rc);
    assert_eq!(closed(&t, "FT-2"), None);
}

#[test]
fn ft637_undo_of_a_move_moves_back_and_of_a_create_voids() {
    let (t, _) = boot();
    seed(&t);
    let n = |s: &str| id(&t, s);
    let parent = |s: &str| {
        let k = n(s);
        t.reader().read(|v, _| v.items[&k].parent)
    };
    let voided = |s: &str| {
        let k = n(s);
        t.reader().read(|v, _| v.items[&k].voided)
    };
    run(
        &t,
        &agent(),
        json!([{"op": "create", "kind": "epic", "fields": {"title": "E"}}]),
    );
    // a move under FT-3, undone: back to no parent
    let rc = run(
        &t,
        &agent(),
        json!([{"op": "move", "id": "FT-2", "expected_version": ver(&t, "FT-2"), "parent": "FT-3"}]),
    );
    assert_eq!(parent("FT-2"), Some(n("FT-3")));
    undo(&t, &agent(), rc);
    assert_eq!(parent("FT-2"), None);
    // a create of two (one under the other, linked), undone: both voided
    let rc = run(
        &t,
        &agent(),
        json!([
            {"op": "create", "kind": "epic", "fields": {"title": "P"}, "as": "$p"},
            {"op": "create", "kind": "task", "fields": {"title": "C"}, "parent": "$p"},
            {"op": "link", "from": "FT-1", "type": "relates", "to": "$p"}
        ]),
    );
    undo(&t, &agent(), rc);
    assert!(voided("FT-4") && voided("FT-5"));
    assert!(!voided("FT-1"));
    t.reader()
        .read(|v, _| assert_eq!(v.links.live().count(), 0));
    // a made item changed since is not voided by undo
    let rc = run(
        &t,
        &agent(),
        json!([{"op": "create", "kind": "task", "fields": {"title": "Q"}}]),
    );
    run(
        &t,
        &other(),
        json!([{"op": "update", "id": "FT-6", "expected_version": ver(&t, "FT-6"), "set": {"title": "Q2"}}]),
    );
    let r = refusal(&t, &agent(), rc);
    assert_eq!(r.problems[0].code, "conflict", "{r:?}");
    assert!(!voided("FT-6"));
    // FT-769: a made item with a child made under it since, or a comment on
    // it since, is not voided either
    let rc = run(
        &t,
        &agent(),
        json!([{"op": "create", "kind": "epic", "fields": {"title": "R"}}]),
    );
    run(
        &t,
        &other(),
        json!([{"op": "create", "kind": "task", "fields": {"title": "kid"}, "parent": "FT-7"}]),
    );
    let r = refusal(&t, &agent(), rc);
    assert_eq!(r.problems[0].code, "conflict", "{r:?}");
    assert!(
        r.problems[0].message.contains("FT-8 sits under it"),
        "{r:?}"
    );
    let rc = run(
        &t,
        &agent(),
        json!([{"op": "create", "kind": "task", "fields": {"title": "S"}}]),
    );
    match t.comment(&other(), n("FT-9"), "a note", "k-ft769").unwrap() {
        Done::Applied(_) => {}
        other => panic!("{other:?}"),
    }
    let r = refusal(&t, &agent(), rc);
    assert_eq!(r.problems[0].code, "conflict", "{r:?}");
    assert!(r.problems[0].message.contains("was added on it"), "{r:?}");
    assert!(!voided("FT-7") && !voided("FT-9"));
}

// -------------------------------------------------------------- unvoid

fn unvoid_plan<S: disc::Store>(
    t: &Tron<S>,
    who: &Principal,
    item: &str,
) -> Result<(), flynnos_items::Refused>
where
    S::Error: std::fmt::Debug,
{
    t.plan(
        who,
        &json!([{"op": "unvoid", "id": item, "expected_version": ver(t, item)}]),
        None,
    )
    .map(|_| ())
}

fn void_by<S: disc::Store>(t: &Tron<S>, who: &Principal, item: &str)
where
    S::Error: std::fmt::Debug,
{
    run(
        t,
        who,
        json!([{"op": "void", "id": item, "expected_version": ver(t, item)}]),
    );
}

/// RL-55: an agent that takes the owner's name, or a person's, cannot bring
/// back a void the owner or that person made: the role stamped on the void
/// must match, not only the name.
#[test]
fn a_name_alone_does_not_unvoid_the_owners_or_a_persons_void() {
    let (t, _) = boot();
    seed(&t);
    // the owner voids FT-1; an agent sending the owner's name is refused
    let own = owner(&t);
    void_by(&t, &own, "FT-1");
    let copycat = Principal::mcp(own.agent().to_owned(), "s7");
    let r = unvoid_plan(&t, &copycat, "FT-1").unwrap_err();
    assert_eq!(r.problems[0].code, "not_permitted", "{r:?}");
    // a person on the MCP door voids FT-2; an agent with that name is refused
    let person = Principal::human("alice", "s5");
    void_by(&t, &person, "FT-2");
    let copycat = Principal::mcp("alice", "s6");
    let r = unvoid_plan(&t, &copycat, "FT-2").unwrap_err();
    assert_eq!(r.problems[0].code, "not_permitted", "{r:?}");
    // the owner may still bring either back
    assert!(unvoid_plan(&t, &own, "FT-1").is_ok());
    assert!(unvoid_plan(&t, &own, "FT-2").is_ok());
}

/// The agent that voided an item takes it back inside the undo window, and
/// not after it; another agent never does.
#[test]
fn the_voiding_agent_unvoids_within_the_window_only() {
    let (t, clock) = boot();
    seed(&t);
    void_by(&t, &agent(), "FT-1");
    assert!(unvoid_plan(&t, &other(), "FT-1").is_err());
    assert!(unvoid_plan(&t, &agent(), "FT-1").is_ok());
    clock.advance(flynnos_tron::UNDO_WINDOW_MS + 1_000);
    let r = unvoid_plan(&t, &agent(), "FT-1").unwrap_err();
    assert_eq!(r.problems[0].code, "not_permitted", "{r:?}");
}
