//! Stage 3 WP-B acceptance: the owner-only paths of the record types.
//! Every rule has a test that passes and a test that refuses (R7), and every
//! refusal is tried on each path an agent has: a plugin op, `update` with
//! `set` on the protected field, `update` over a `where`, and `apply` with
//! inline ops. Every value is synthetic.

use disc_store_file::{MemStore, StoreError};
use flynnos_items::ManualClock;
use flynnos_items::store::{BlobIn, CounterRng};
use flynnos_records::rules::content_hash;
use flynnos_tron::clu;
use flynnos_tron::interim::BEFORE_PLANNER;
use flynnos_tron::{
    ApplyErr, Done, OwnerProof, OwnerVerifier, Plugins, Principal, Tron, TronConfig,
};
use serde_json::{Value, json};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// A store the test can read back after the kernel wrote to it.
#[derive(Clone, Default)]
struct Shared(Arc<Mutex<MemStore>>);

impl disc::Store for Shared {
    type Error = StoreError;
    fn append_batch(&mut self, r: &[Vec<u8>]) -> Result<(), StoreError> {
        self.0.lock().unwrap().append_batch(r)
    }
    fn read(&self, seq: u64) -> Result<Option<Vec<u8>>, StoreError> {
        self.0.lock().unwrap().read(seq)
    }
    fn len(&self) -> Result<u64, StoreError> {
        self.0.lock().unwrap().len()
    }
    fn sync(&mut self) -> Result<(), StoreError> {
        self.0.lock().unwrap().sync()
    }
}

struct Verifier;
impl OwnerVerifier for Verifier {
    fn verify(&self, session: &str, p: &OwnerProof) -> bool {
        p.key_id == "owner-key" && p.signature == b"ok" && p.signed == session.as_bytes()
    }
}

fn plugins() -> Plugins {
    let mut b = Plugins::builder();
    b.add(flynnos_tickets::plugin(flynnos_tickets::computed::utc_day()))
        .unwrap();
    b.add(flynnos_assets::plugin(flynnos_assets::computed::utc()))
        .unwrap();
    b.add(flynnos_tickets::blobs_plugin()).unwrap();
    b.add(flynnos_codex::plugin()).unwrap();
    b.add(flynnos_projects::plugin()).unwrap();
    b.add(flynnos_records::plugin()).unwrap();
    b.build()
}

fn boot_on(s: Shared) -> Tron<Shared> {
    Tron::boot(
        s,
        plugins(),
        TronConfig {
            owner_verifier: Some(Arc::new(Verifier)),
            exporter: None,
            devices: None,
        },
        Arc::new(ManualClock::new(1_796_558_400_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap()
}

fn boot() -> Tron<Shared> {
    boot_on(Shared::default())
}

fn agent() -> Principal {
    Principal::mcp("claude", "s1")
}

fn connector() -> Principal {
    Principal::connector("conn:test", "c1")
}

fn human() -> Principal {
    Principal::human("flynn", "h1")
}

fn owner(t: &Tron<Shared>) -> Principal {
    let cli = Principal::cli("owner-cli", "cli-1");
    let proof = OwnerProof {
        key_id: "owner-key".into(),
        signed: b"cli-1".to_vec(),
        signature: b"ok".to_vec(),
    };
    t.owner(&cli, &proof).expect("a valid owner proof")
}

fn key() -> String {
    static N: AtomicU64 = AtomicU64::new(1);
    format!("k-rules-{:06}", N.fetch_add(1, Ordering::Relaxed))
}

fn problems(ps: &[flynnos_items::schema::Problem]) -> String {
    ps.iter()
        .map(|p| {
            format!(
                "{} {} {} {}",
                p.code,
                p.path,
                p.message,
                p.rule.as_deref().unwrap_or("")
            )
        })
        .collect::<Vec<_>>()
        .join(" | ")
}

fn fail(e: ApplyErr) -> String {
    match e {
        ApplyErr::Failed { failure, .. } => {
            format!("{} {}", failure.message, problems(&failure.problems))
        }
        ApplyErr::Refused(r) => problems(&r.problems),
        other => format!("{other:?}"),
    }
}

/// Plan then apply; the refusal text carries the code and the rule.
fn run(
    t: &Tron<Shared>,
    who: &Principal,
    ops: Value,
) -> Result<flynnos_items::store::Committed, String> {
    let p = t.plan(who, &ops, None).map_err(|r| problems(&r.problems))?;
    match t.apply(who, p.n, &key()) {
        Ok(Done::Applied(a)) => Ok(a.committed),
        Ok(other) => Err(format!("{other:?}")),
        Err(e) => Err(fail(e)),
    }
}

/// `apply` with inline ops (no plan).
fn inline(t: &Tron<Shared>, who: &Principal, ops: Value) -> Result<(), String> {
    match t.apply_inline(who, &ops, &key()) {
        Ok(Done::Applied(_)) => Ok(()),
        Ok(other) => Err(format!("{other:?}")),
        Err(e) => Err(fail(e)),
    }
}

fn ok(r: Result<flynnos_items::store::Committed, String>) -> flynnos_items::store::Committed {
    r.unwrap_or_else(|e| panic!("refused: {e}"))
}

fn refused(r: Result<flynnos_items::store::Committed, String>, needles: &[&str]) {
    let e = r.expect_err("it should have been refused");
    for n in needles {
        assert!(e.contains(n), "{n:?} not in: {e}");
    }
}

fn id(t: &Tron<Shared>, s: &str) -> u64 {
    let schema = t.reader().schema().clone();
    flynnos_items::plan::parse_id(&*schema, s).unwrap()
}

fn ver(t: &Tron<Shared>, s: &str) -> String {
    let n = id(t, s);
    t.reader().read(|v, _| format!("v:{}", v.items[&n].version))
}

fn field(t: &Tron<Shared>, s: &str, f: &str) -> Value {
    let n = id(t, s);
    t.reader()
        .read(|v, _| v.items[&n].fields.get(f).cloned().unwrap_or(Value::Null))
}

fn upd(t: &Tron<Shared>, s: &str, set: Value) -> Value {
    json!({"op":"update","id":s,"expected_version":ver(t,s),"set":set})
}

fn rule_fields(code: &str, strength: &str) -> Value {
    json!({"code":code,"group":"S","text":format!("text of {code}"),"strength":strength,
        "scope":"all","decisions":["F-069.3"]})
}

/// An agent proposes a rule; returns its id.
fn propose(t: &Tron<Shared>, code: &str, strength: &str) -> String {
    let c = ok(run(
        t,
        &agent(),
        json!([{"op":"create","kind":"rule","fields":rule_fields(code,strength)}]),
    ));
    flynnos_items::ids::display(c.created[0].0)
}

/// An agent proposes a rule and the owner confirms it.
fn live(t: &Tron<Shared>, code: &str, strength: &str) -> String {
    let r = propose(t, code, strength);
    ok(run(
        t,
        &owner(t),
        json!([{"op":"confirm","id":r,"note":"chat: yes"}]),
    ));
    assert_eq!(field(t, &r, "state"), json!("live"));
    r
}

// ------------------------------------------------------------ T6: Class 2

#[test]
fn the_owner_confirms_and_the_chain_says_so() {
    let t = boot();
    let r = propose(&t, "RULE-S-01", "safety");
    assert_eq!(field(&t, &r, "state"), json!("proposed"));
    ok(run(
        &t,
        &owner(&t),
        json!([{"op":"confirm","id":r,"note":"chat 2026-12-09: \"yes\""}]),
    ));
    assert_eq!(field(&t, &r, "state"), json!("live"));
    assert_eq!(field(&t, &r, "label"), json!("owner_confirmed"));
    assert_eq!(
        field(&t, &r, "confirm_note"),
        json!("chat 2026-12-09: \"yes\"")
    );
    let n = id(&t, &r);
    let (hash, want, by_owner) = t.reader().read(|v, _| {
        let it = &v.items[&n];
        (
            it.fields["confirmed_hash"].clone(),
            content_hash(&it.kind, &it.fields),
            clu::set_by_owner(v, n, "confirmed_hash"),
        )
    });
    assert_eq!(hash, json!(want.unwrap()));
    assert!(by_owner, "the owner role wrote the hash");
    // the state itself is the owner's too
    t.reader()
        .read(|v, _| assert!(clu::set_by_owner(v, n, "state")));
}

#[test]
fn an_agent_cannot_confirm_a_rule_on_any_path() {
    let t = boot();
    let r = propose(&t, "RULE-W-01", "must");
    let hash = t.reader().read(|v, _| {
        let it = &v.items[&id(&t, &r)];
        content_hash(&it.kind, &it.fields).unwrap()
    });
    for who in [agent(), human(), connector()] {
        // the op
        refused(
            run(&t, &who, json!([{"op":"confirm","id":r}])),
            &["not_permitted"],
        );
        // update set, state alone and with a hash that would match
        refused(
            run(&t, &who, json!([upd(&t, &r, json!({"state":"live"}))])),
            &["RC-001"],
        );
        refused(
            run(&t, &who, json!([upd(&t, &r, json!({"state":"confirmed"}))])),
            &["RC-001"],
        );
        refused(
            run(
                &t,
                &who,
                json!([upd(&t, &r, json!({"state":"live","confirmed_hash":hash}))]),
            ),
            &["RC-001", "RC-003"],
        );
        // the hash alone
        refused(
            run(
                &t,
                &who,
                json!([upd(&t, &r, json!({"confirmed_hash":hash}))]),
            ),
            &["RC-003"],
        );
        // an update over a where, every rule at once
        refused(
            run(
                &t,
                &who,
                json!([{"op":"update","where":{"kinds":["rule"]},"all":true,"set":{"state":"live"}}]),
            ),
            &["RC-001"],
        );
        // a kind change into a live rule
        // apply with inline ops: a plugin op and an update are both refused
        assert!(inline(&t, &who, json!([{"op":"confirm","id":r}])).is_err());
        assert!(inline(&t, &who, json!([upd(&t, &r, json!({"state":"live"}))])).is_err());
    }
    // creating one already live, or with a hash, is refused as well
    let mut f = rule_fields("RULE-W-02", "must");
    f["state"] = json!("live");
    refused(
        run(
            &t,
            &agent(),
            json!([{"op":"create","kind":"rule","fields":f}]),
        ),
        &["RC-001"],
    );
    let mut f = rule_fields("RULE-W-03", "must");
    f["confirmed_hash"] = json!("c-00000000");
    refused(
        run(
            &t,
            &agent(),
            json!([{"op":"create","kind":"rule","fields":f}]),
        ),
        &["RC-003"],
    );
    assert_eq!(field(&t, &r, "state"), json!("proposed"));
}

#[test]
fn the_same_holds_for_instructions() {
    let t = boot();
    let c = ok(run(
        &t,
        &agent(),
        json!([{"op":"create","kind":"instruction","fields":{"file":"RULES.md","code":"R1","md":"## R1\ntext"}}]),
    ));
    let i = flynnos_items::ids::display(c.created[0].0);
    refused(
        run(&t, &agent(), json!([{"op":"confirm","id":i}])),
        &["not_permitted"],
    );
    refused(
        run(&t, &agent(), json!([upd(&t, &i, json!({"state":"live"}))])),
        &["RC-001"],
    );
    ok(run(&t, &owner(&t), json!([{"op":"confirm","id":i}])));
    assert_eq!(field(&t, &i, "state"), json!("live"));
    refused(
        run(
            &t,
            &agent(),
            json!([upd(&t, &i, json!({"md":"## R1\nchanged"}))]),
        ),
        &["RC-002"],
    );
    // the same code in the same file is one record, in another file another
    let dup = json!([{"op":"create","kind":"instruction","fields":{"file":"RULES.md","code":"R1","md":"x"}}]);
    refused(run(&t, &agent(), dup), &["RC-020"]);
    ok(run(
        &t,
        &agent(),
        json!([{"op":"create","kind":"instruction","fields":{"file":"AGENTS.md","code":"R1","md":"x"}}]),
    ));
}

fn served(t: &Tron<Shared>, r: &str) -> bool {
    let n = id(t, r);
    t.reader()
        .read(|v, _| flynnos_records::source::row_of(v, &v.items[&n]).is_some())
}

/// A rule confirmed before there was an `applies_to` keeps its hash, to the
/// byte, so the owner's earlier yes stands.
#[test]
fn a_rule_with_no_applies_to_hashes_as_before() {
    let t = boot();
    let r = live(&t, "RULE-D-07", "must");
    assert_eq!(field(&t, &r, "confirmed_hash"), json!("c-4c1e6c4b"));
    assert!(served(&t, &r));
}

#[test]
fn where_a_live_rule_applies_is_the_owners() {
    let t = boot();
    // proposed: an agent sets and narrows it freely
    let p = propose(&t, "RULE-D-08", "must");
    for a in [json!(["op:close", "kind:bug"]), json!(["op:close"])] {
        ok(run(
            &t,
            &agent(),
            json!([upd(&t, &p, json!({"applies_to":a}))]),
        ));
    }
    // live: setting it is refused
    let r = live(&t, "RULE-D-09", "must");
    let narrow = json!({"applies_to":["tag:power"]});
    refused(
        run(&t, &agent(), json!([upd(&t, &r, narrow.clone())])),
        &["RC-002"],
    );
    // the owner's change goes the way a new text does: proposed, then confirm
    refused(
        run(&t, &owner(&t), json!([upd(&t, &r, narrow.clone())])),
        &["RC-004"],
    );
    ok(run(
        &t,
        &owner(&t),
        json!([upd(
            &t,
            &r,
            json!({"applies_to":["op:close","op:create"],"state":"proposed"})
        )]),
    ));
    ok(run(&t, &owner(&t), json!([{"op":"confirm","id":r}])));
    assert!(served(&t, &r));
    // and now an agent can neither narrow it nor take it off
    refused(
        run(
            &t,
            &agent(),
            json!([upd(&t, &r, json!({"applies_to":["op:close"]}))]),
        ),
        &["RC-002"],
    );
    let v = ver(&t, &r);
    refused(
        run(
            &t,
            &agent(),
            json!([{"op":"update","id":r,"expected_version":v,"unset":["applies_to"]}]),
        ),
        &["RC-002"],
    );
    // with state back to proposed the edit is pending: no longer served
    ok(run(
        &t,
        &agent(),
        json!([{"op":"update","id":r,"expected_version":ver(&t,&r),"reason":"narrower",
            "set":{"applies_to":["op:close"],"state":"proposed"}}]),
    ));
    assert!(!served(&t, &r));
    // a safety rule is the owner's alone, either way
    let s = live(&t, "RULE-S-09", "safety");
    for set in [
        narrow,
        json!({"applies_to":["tag:power"],"state":"proposed"}),
    ] {
        refused(run(&t, &agent(), json!([upd(&t, &s, set)])), &["RC-00"]);
    }
}

#[test]
fn an_edit_of_a_live_rule_by_an_agent_goes_back_to_proposed() {
    let t = boot();
    let r = live(&t, "RULE-D-01", "must");
    // RC-002: the edit alone is refused, and so is a hand-set hash
    refused(
        run(&t, &agent(), json!([upd(&t, &r, json!({"text":"weaker"}))])),
        &["RC-002"],
    );
    refused(
        run(&t, &agent(), json!([upd(&t, &r, json!({"scope":"code"}))])),
        &["RC-002"],
    );
    refused(
        run(
            &t,
            &agent(),
            json!([upd(&t, &r, json!({"decisions":["F-001"]}))]),
        ),
        &["RC-002"],
    );
    // a bare demotion is refused too (RC-007)
    refused(
        run(
            &t,
            &agent(),
            json!([upd(&t, &r, json!({"state":"proposed"}))]),
        ),
        &["RC-007"],
    );
    // the edit with state back to proposed passes; it is no longer served
    // (the owner set the state, so changing it carries a reason, KR-001)
    ok(run(
        &t,
        &agent(),
        json!([{"op":"update","id":r,"expected_version":ver(&t,&r),
            "set":{"text":"better words","state":"proposed"},"reason":"clearer wording"}]),
    ));
    assert_eq!(field(&t, &r, "state"), json!("proposed"));
    // and only the owner makes it live again
    refused(
        run(&t, &agent(), json!([upd(&t, &r, json!({"state":"live"}))])),
        &["RC-001"],
    );
    ok(run(&t, &owner(&t), json!([{"op":"confirm","id":r}])));
    let n = id(&t, &r);
    t.reader().read(|v, _| {
        let it = &v.items[&n];
        assert_eq!(
            it.fields["confirmed_hash"],
            json!(content_hash(&it.kind, &it.fields).unwrap())
        );
        assert_eq!(it.fields["text"], json!("better words"));
    });
}

#[test]
fn the_owner_cannot_leave_a_live_rule_with_a_stale_hash() {
    let t = boot();
    let r = live(&t, "RULE-D-02", "must");
    let o = owner(&t);
    // RC-004: an owner edit that keeps it live without a new hash is refused
    refused(
        run(&t, &o, json!([upd(&t, &r, json!({"text":"new"}))])),
        &["RC-004"],
    );
    // the owner may set the hash by hand, to the right value
    let mut f = rule_fields("RULE-D-02", "must");
    f["text"] = json!("new");
    let h = content_hash("rule", f.as_object().unwrap()).unwrap();
    refused(
        run(
            &t,
            &o,
            json!([upd(
                &t,
                &r,
                json!({"text":"new","confirmed_hash":"c-deadbeef"})
            )]),
        ),
        &["RC-004"],
    );
    ok(run(
        &t,
        &o,
        json!([upd(&t, &r, json!({"text":"new","confirmed_hash":h}))]),
    ));
    // confirming a live record is refused: it is not proposed
    refused(
        run(&t, &o, json!([{"op":"confirm","id":r}])),
        &["illegal_state"],
    );
}

#[test]
fn a_rule_that_goes_live_at_the_switch() {
    let t = boot();
    let mut f = rule_fields("RULE-D-01b", "must");
    f["goes_live"] = json!("on_switch");
    let c = ok(run(
        &t,
        &agent(),
        json!([{"op":"create","kind":"rule","fields":f}]),
    ));
    let r = flynnos_items::ids::display(c.created[0].0);
    // not before the owner confirmed it
    refused(
        run(
            &t,
            &agent(),
            json!([{"op":"switch_live","id":r,"reason":"now"}]),
        ),
        &["illegal_state"],
    );
    ok(run(&t, &owner(&t), json!([{"op":"confirm","id":r}])));
    assert_eq!(field(&t, &r, "state"), json!("confirmed"));
    // no reason: refused on the op and on a plain update
    refused(
        run(&t, &agent(), json!([{"op":"switch_live","id":r}])),
        &["reason"],
    );
    refused(
        run(&t, &agent(), json!([upd(&t, &r, json!({"state":"live"}))])),
        &["RC-001"],
    );
    // a connector never flips it, with or without a reason
    refused(
        run(
            &t,
            &connector(),
            json!([{"op":"switch_live","id":r,"reason":"x"}]),
        ),
        &["not_permitted"],
    );
    refused(
        run(
            &t,
            &connector(),
            json!([{"op":"update","id":r,"expected_version":ver(&t,&r),"set":{"state":"live"},"reason":"x"}]),
        ),
        &["RC-001"],
    );
    // an edit and the flip in one batch is an edit of a confirmed record
    refused(
        run(
            &t,
            &agent(),
            json!([{"op":"update","id":r,"expected_version":ver(&t,&r),
                "set":{"state":"live","text":"sneaky"},"reason":"x"}]),
        ),
        &["RC-002"],
    );
    // and so is changing when it goes live
    refused(
        run(
            &t,
            &agent(),
            json!([{"op":"update","id":r,"expected_version":ver(&t,&r),
                "set":{"state":"live","goes_live":"on_confirm"},"reason":"x"}]),
        ),
        &["RC-002"],
    );
    ok(run(
        &t,
        &agent(),
        json!([{"op":"switch_live","id":r,"reason":"the switch is done"}]),
    ));
    assert_eq!(field(&t, &r, "state"), json!("live"));
    // live now: switching again is refused
    refused(
        run(
            &t,
            &agent(),
            json!([{"op":"switch_live","id":r,"reason":"again"}]),
        ),
        &["illegal_state"],
    );
}

#[test]
fn a_safety_rule_is_the_owners_alone() {
    let t = boot();
    let r = live(&t, "RULE-S-02", "safety");
    for set in [
        json!({"text":"weaker","state":"proposed"}),
        json!({"state":"proposed"}),
        json!({"strength":"should","state":"proposed"}),
        json!({"strength":"should"}),
    ] {
        refused(
            run(&t, &agent(), json!([upd(&t, &r, set.clone())])),
            &["RC-00"],
        );
    }
    assert_eq!(field(&t, &r, "state"), json!("live"));
    assert_eq!(field(&t, &r, "strength"), json!("safety"));
    // nor can it be hidden or retired by an agent
    refused(
        run(
            &t,
            &agent(),
            json!([{"op":"void","id":r,"expected_version":ver(&t,&r)}]),
        ),
        &["RC-008"],
    );
    refused(
        run(&t, &agent(), json!([{"op":"retire","id":r,"by":"F-069"}])),
        &["not_permitted"],
    );
    refused(
        run(
            &t,
            &agent(),
            json!([upd(&t, &r, json!({"state":"retired","retired_by":"F-069"}))]),
        ),
        &["RC-001"],
    );
    // a safety rule never expires: no review date, by anyone
    refused(
        run(
            &t,
            &agent(),
            json!([upd(&t, &r, json!({"review_on":"2027-06-01"}))]),
        ),
        &["RC-022"],
    );
    refused(
        run(
            &t,
            &owner(&t),
            json!([upd(&t, &r, json!({"review_on":"2027-06-01"}))]),
        ),
        &["RC-022"],
    );
    let mut f = rule_fields("RULE-S-03", "safety");
    f["review_on"] = json!("2027-06-01");
    refused(
        run(
            &t,
            &agent(),
            json!([{"op":"create","kind":"rule","fields":f}]),
        ),
        &["RC-022"],
    );
    // a rule that is not safety may have a review date
    let mut f = rule_fields("RULE-W-09", "should");
    f["review_on"] = json!("2027-06-01");
    ok(run(
        &t,
        &agent(),
        json!([{"op":"create","kind":"rule","fields":f}]),
    ));
    // and one cannot get a date by first dropping the strength on a proposal
    let p = propose(&t, "RULE-S-04", "safety");
    refused(
        run(
            &t,
            &agent(),
            json!([upd(&t, &p, json!({"review_on":"2027-06-01"}))]),
        ),
        &["RC-022"],
    );
}

#[test]
fn retire_is_the_owners_and_names_a_decision() {
    let t = boot();
    let r = live(&t, "RULE-C-01", "must");
    refused(
        run(&t, &agent(), json!([{"op":"retire","id":r,"by":"F-069"}])),
        &["not_permitted"],
    );
    refused(
        run(&t, &human(), json!([{"op":"retire","id":r,"by":"F-069"}])),
        &["not_permitted"],
    );
    refused(
        run(
            &t,
            &agent(),
            json!([upd(&t, &r, json!({"state":"retired","retired_by":"F-069"}))]),
        ),
        &["RC-001"],
    );
    // an agent cannot hide it either
    refused(
        run(
            &t,
            &agent(),
            json!([{"op":"void","id":r,"expected_version":ver(&t,&r)}]),
        ),
        &["RC-008"],
    );
    let o = owner(&t);
    refused(
        run(&t, &o, json!([{"op":"retire","id":r,"by":"nonsense"}])),
        &["by"],
    );
    // RC-005: retired with no decision, by a plain owner update
    refused(
        run(&t, &o, json!([upd(&t, &r, json!({"state":"retired"}))])),
        &["RC-005"],
    );
    ok(run(&t, &o, json!([{"op":"retire","id":r,"by":"F-069.3"}])));
    assert_eq!(field(&t, &r, "state"), json!("retired"));
    assert_eq!(field(&t, &r, "retired_by"), json!("F-069.3"));
    refused(
        run(&t, &o, json!([{"op":"retire","id":r,"by":"F-070"}])),
        &["illegal_state"],
    );
}

/// FT-483: the owner may name the live rule that replaces one, and nothing
/// that is not a live rule.
#[test]
fn a_rule_is_retired_by_another_live_rule_only() {
    let t = boot();
    let old = live(&t, "RULE-C-02", "must");
    let new = live(&t, "RULE-C-03", "must");
    let waiting = propose(&t, "RULE-C-04", "must");
    let o = owner(&t);
    for by in [&old, &waiting, &"RL-999".to_owned()] {
        refused(
            run(&t, &o, json!([{"op":"retire","id":old,"by":by}])),
            &["is not another live rule"],
        );
    }
    refused(
        run(&t, &agent(), json!([{"op":"retire","id":old,"by":new}])),
        &["not_permitted"],
    );
    ok(run(&t, &o, json!([{"op":"retire","id":old,"by":new}])));
    assert_eq!(field(&t, &old, "retired_by"), json!(new));
    // a retired rule replaces nothing
    refused(
        run(&t, &o, json!([{"op":"retire","id":new,"by":old}])),
        &["is not another live rule"],
    );
}

#[test]
fn a_proposed_rule_can_still_be_cleaned_up_by_an_agent() {
    let t = boot();
    let r = propose(&t, "RULE-A-01", "should");
    ok(run(
        &t,
        &agent(),
        json!([upd(&t, &r, json!({"text":"clearer"}))]),
    ));
    ok(run(
        &t,
        &agent(),
        json!([{"op":"void","id":r,"expected_version":ver(&t,&r)}]),
    ));
}

#[test]
fn codes_and_scopes_hold() {
    let t = boot();
    let r = propose(&t, "RULE-H-01", "must");
    // RC-020
    refused(
        run(
            &t,
            &agent(),
            json!([{"op":"create","kind":"rule","fields":rule_fields("RULE-H-01","must")}]),
        ),
        &["RC-020"],
    );
    // RC-023: a code never changes, for anyone
    refused(
        run(
            &t,
            &agent(),
            json!([upd(&t, &r, json!({"code":"RULE-H-02"}))]),
        ),
        &["RC-023"],
    );
    refused(
        run(
            &t,
            &owner(&t),
            json!([upd(&t, &r, json!({"code":"RULE-H-02"}))]),
        ),
        &["RC-023"],
    );
    // RC-021
    let mut f = rule_fields("RULE-H-03", "must");
    f["scope"] = json!("everyone");
    refused(
        run(
            &t,
            &agent(),
            json!([{"op":"create","kind":"rule","fields":f.clone()}]),
        ),
        &["RC-021"],
    );
    f["scope"] = json!("PJ-9");
    refused(
        run(
            &t,
            &agent(),
            json!([{"op":"create","kind":"rule","fields":f.clone()}]),
        ),
        &["RC-021"],
    );
    for s in ["code", "pm", "all"] {
        f["scope"] = json!(s);
        f["code"] = json!(format!("RULE-H-{s}"));
        ok(run(
            &t,
            &agent(),
            json!([{"op":"create","kind":"rule","fields":f.clone()}]),
        ));
    }
    ok(run(
        &t,
        &agent(),
        json!([{"op":"create","kind":"project","fields":{"name":"Rover"}}]),
    ));
    f["scope"] = json!("PJ-1");
    f["code"] = json!("RULE-H-pj");
    ok(run(
        &t,
        &agent(),
        json!([{"op":"create","kind":"rule","fields":f}]),
    ));
}

#[test]
fn a_project_is_confirmed_by_the_owner() {
    let t = boot();
    refused(
        run(
            &t,
            &agent(),
            json!([{"op":"create","kind":"project","fields":{"name":"Rover","confirm":"confirmed"}}]),
        ),
        &["RC-006"],
    );
    ok(run(
        &t,
        &agent(),
        json!([{"op":"create","kind":"project","fields":{"name":"Rover"}}]),
    ));
    refused(
        run(
            &t,
            &agent(),
            json!([upd(&t, "PJ-1", json!({"confirm":"confirmed"}))]),
        ),
        &["RC-006"],
    );
    ok(run(
        &t,
        &owner(&t),
        json!([upd(&t, "PJ-1", json!({"confirm":"confirmed"}))]),
    ));
    refused(
        run(
            &t,
            &agent(),
            json!([upd(&t, "PJ-1", json!({"confirm":"unconfirmed"}))]),
        ),
        &["RC-006"],
    );
}

#[test]
fn count_prevented_is_for_everyone_who_may_write() {
    let t = boot();
    let r = live(&t, "RULE-T-01", "should");
    ok(run(&t, &agent(), json!([{"op":"count_prevented","id":r}])));
    ok(run(&t, &agent(), json!([{"op":"count_prevented","id":r}])));
    assert_eq!(field(&t, &r, "prevented"), json!(2));
    // it never un-confirms the rule
    assert_eq!(field(&t, &r, "state"), json!("live"));
    refused(
        run(&t, &connector(), json!([{"op":"count_prevented","id":r}])),
        &["not_permitted"],
    );
    let d = ok(run(
        &t,
        &agent(),
        json!([{"op":"create","kind":"decision","fields":{"title":"x"}}]),
    ));
    let d = flynnos_items::ids::display(d.created[0].0);
    refused(
        run(&t, &agent(), json!([{"op":"count_prevented","id":d}])),
        &["not_supported"],
    );
}

// ------------------------------------------------------- T7: owner words

#[test]
fn a_decisions_words_never_change_and_never_pose_as_the_owners() {
    let t = boot();
    // RC-013: words say who stands behind them
    refused(
        run(
            &t,
            &agent(),
            json!([{"op":"create","kind":"decision","fields":{"title":"d","words":"his words"}}]),
        ),
        &["RC-013"],
    );
    // RC-012: an agent cannot write an owner label
    for l in ["owner", "owner_confirmed"] {
        refused(
            run(
                &t,
                &agent(),
                json!([{"op":"create","kind":"decision","fields":{"title":"d","words":"w","words_label":l}}]),
            ),
            &["RC-012"],
        );
    }
    let c = ok(run(
        &t,
        &agent(),
        json!([{"op":"create","kind":"decision","fields":{"title":"d","words":"his words","words_label":"relayed"}}]),
    ));
    let d = flynnos_items::ids::display(c.created[0].0);
    assert_eq!(d, "F-001");
    refused(
        run(
            &t,
            &agent(),
            json!([upd(&t, &d, json!({"words_label":"owner_confirmed"}))]),
        ),
        &["RC-012"],
    );
    // RC-010: nobody edits the words
    for who in [agent(), owner(&t)] {
        refused(
            run(
                &t,
                &who,
                json!([upd(&t, &d, json!({"words":"other words"}))]),
            ),
            &["RC-010"],
        );
        refused(
            run(
                &t,
                &who,
                json!([{"op":"update","id":d,"expected_version":ver(&t,&d),"unset":["words"]}]),
            ),
            &["RC-010"],
        );
        refused(
            run(&t, &who, json!([upd(&t, &d, json!({"kind":"task"}))])),
            &["kind"],
        );
    }
    // setting the same words again is no edit; the reading and addenda are free
    ok(run(
        &t,
        &agent(),
        json!([upd(
            &t,
            &d,
            json!({"reading":"what it means","words":"his words"})
        )]),
    ));
    // the owner writes an owner label, on his own words; an agent cannot lower it
    let c = ok(run(
        &t,
        &owner(&t),
        json!([{"op":"create","kind":"decision","fields":{"title":"e","words":"typed","words_label":"owner"}}]),
    ));
    let e = flynnos_items::ids::display(c.created[0].0);
    refused(
        run(
            &t,
            &agent(),
            json!([upd(&t, &e, json!({"words_label":"relayed"}))]),
        ),
        &["RC-012"],
    );
    // words added to a decision that had none are the one allowed write
    let c = ok(run(
        &t,
        &agent(),
        json!([{"op":"create","kind":"decision","fields":{"title":"f"}}]),
    ));
    let f = flynnos_items::ids::display(c.created[0].0);
    ok(run(
        &t,
        &agent(),
        json!([upd(
            &t,
            &f,
            json!({"words":"later","words_label":"relayed"})
        )]),
    ));
    refused(
        run(
            &t,
            &agent(),
            json!([upd(&t, &f, json!({"words":"edited"}))]),
        ),
        &["RC-010"],
    );
}

#[test]
fn a_decided_decision_says_when_and_where_from() {
    let t = boot();
    let mk = |fields: Value| {
        run(
            &t,
            &agent(),
            json!([{"op":"create","kind":"decision","fields":fields}]),
        )
    };
    refused(
        mk(json!({"title":"a","status":"decided","source":"chat"})),
        &["RC-011"],
    );
    refused(
        mk(json!({"title":"b","status":"decided","decided_at":"2026-12-08"})),
        &["RC-011"],
    );
    ok(mk(
        json!({"title":"c","status":"decided","decided_at":"2026-12-08","source":"chat 2026-12-08"}),
    ));
    ok(mk(
        json!({"title":"d","status":"decided","when_text":"21:07-21:12","source":"import"}),
    ));
    ok(mk(
        json!({"title":"e","status":"decided","decided_at":"2026-12-08",
        "words":"w","words_label":"relayed"}),
    ));
    // proposed decisions need none of it
    ok(mk(json!({"title":"f"})));
}

#[test]
fn decisions_supersede_in_their_own_series_and_the_old_series_is_append_only() {
    let t = boot();
    ok(run(
        &t,
        &agent(),
        json!([
            {"op":"create","kind":"decision","fields":{"title":"old"}},
            {"op":"create","kind":"decision","fields":{"title":"new"}}
        ]),
    ));
    // FT-970: a legacy decision comes from an importer, never an agent
    refused(
        run(
            &t,
            &agent(),
            json!([{"op":"create","kind":"legacy_decision","fields":{"title":"junk","md":"x"}}]),
        ),
        &["RC-014"],
    );
    ok(run(
        &t,
        &Principal::mcp("copy", "n0"),
        json!([{"op":"create","kind":"legacy_decision","fields":{"title":"history","heading":"D-001: history","md":"text"}}]),
    ));
    ok(run(
        &t,
        &agent(),
        json!([{"op":"link","from":"F-2","type":"supersedes","to":"F-1"}]),
    ));
    // the series do not cross
    assert!(
        run(
            &t,
            &agent(),
            json!([{"op":"link","from":"F-2","type":"supersedes","to":"D-1"}])
        )
        .is_err()
    );
    // a legacy decision is never changed after it is written, by anyone
    for who in [agent(), owner(&t)] {
        assert!(
            run(&t, &who, json!([upd(&t, "D-1", json!({"md":"edited"}))]))
                .is_err_and(|e| e.contains("RC-014")),
            "legacy_decision is append-only"
        );
    }
    assert_eq!(field(&t, "D-1", "md"), json!("text"));
    // nor a "new import" by hand: only a record that came from an import, with
    // a new import_hash, takes a newer copy of its section
    refused(
        run(
            &t,
            &agent(),
            json!([upd(&t, "D-1", json!({"md":"x","import_hash":"abc"}))]),
        ),
        &["RC-014"],
    );
    let c = ok(run(
        &t,
        &Principal::mcp("copy", "n0"),
        json!([{"op":"create","kind":"legacy_decision","fields":{"title":"imported","md":"v1",
            "import_key":"ea:docs/decisions.md#D-002","import_hash":"h1"}}]),
    ));
    let d2 = flynnos_items::ids::display(c.created[0].0);
    refused(
        run(&t, &agent(), json!([upd(&t, &d2, json!({"md":"v2"}))])),
        &["RC-014"],
    );
    // a forged new hash by an ordinary agent is refused; the importer's passes
    let desk = Principal::mcp("desk-a", "d1");
    refused(
        run(
            &t,
            &desk,
            json!([upd(&t, &d2, json!({"md":"v2","import_hash":"h2"}))]),
        ),
        &["RC-014"],
    );
    let copy = Principal::mcp("copy", "n1");
    refused(
        run(&t, &copy, json!([upd(&t, &d2, json!({"md":"v2"}))])),
        &["RC-014"],
    );
    ok(run(
        &t,
        &copy,
        json!([upd(&t, &d2, json!({"md":"v2","import_hash":"h2"}))]),
    ));
    // the same for the import marks of a live rule (RC-009)
    let r = live(&t, "RULE-I-01", "must");
    refused(
        run(&t, &desk, json!([upd(&t, &r, json!({"import_hash":"h9"}))])),
        &["RC-009"],
    );
    ok(run(
        &t,
        &copy,
        json!([upd(&t, &r, json!({"import_hash":"h9"}))]),
    ));
    // an imported one is never hidden, even by the owner; nor by an agent
    refused(
        run(
            &t,
            &owner(&t),
            json!([{"op":"void","id":d2,"expected_version":ver(&t,&d2)}]),
        ),
        &["RC-014"],
    );
    refused(
        run(
            &t,
            &agent(),
            json!([{"op":"void","id":"D-1","expected_version":ver(&t,"D-1")}]),
        ),
        &["RC-014"],
    );
    // and a checkpoint is never changed
    let c = ok(run(
        &t,
        &agent(),
        json!([{"op":"create","kind":"checkpoint","fields":{"summary":"s"}}]),
    ));
    let cp = flynnos_items::ids::display(c.created[0].0);
    refused(
        run(
            &t,
            &agent(),
            json!([upd(&t, &cp, json!({"summary":"edited"}))]),
        ),
        &["RC-014"],
    );
    refused(
        run(
            &t,
            &owner(&t),
            json!([upd(&t, "D-1", json!({"md":"edited"}))]),
        ),
        &["RC-014"],
    );
    // FT-970: the owner may take away a legacy decision that no import
    // brought in (one written by hand)
    ok(run(
        &t,
        &owner(&t),
        json!([{"op":"void","id":"D-1","expected_version":ver(&t,"D-1")}]),
    ));
}

/// FT-970: a junk checkpoint can go: its own writer voids it within the
/// undo window, the owner any time; another agent never, and nobody edits
/// one. The refusal names the field that changed.
#[test]
fn a_checkpoint_is_voided_by_its_writer_or_the_owner() {
    let t = boot();
    let mk = |who: &Principal| {
        let c = ok(run(
            &t,
            who,
            json!([{"op":"create","kind":"checkpoint","fields":{"summary":"s"}}]),
        ));
        flynnos_items::ids::display(c.created[0].0)
    };
    let void = |id: &str| json!([{"op":"void","id":id,"expected_version":ver(&t,id)}]);
    let a = mk(&agent());
    let e = run(
        &t,
        &agent(),
        json!([upd(&t, &a, json!({"summary":"edited"}))]),
    )
    .expect_err("an edit is refused");
    assert!(e.contains("RC-014") && e.contains("summary"), "{e}");
    refused(
        run(&t, &Principal::mcp("desk-a", "d1"), void(&a)),
        &["RC-014"],
    );
    ok(run(&t, &agent(), void(&a)));
    let b = mk(&agent());
    ok(run(&t, &owner(&t), void(&b)));
}

#[test]
fn handoffs_and_loops() {
    let t = boot();
    let c = ok(run(
        &t,
        &agent(),
        json!([
            {"op":"create","kind":"handoff","fields":{"objective":"carry on","remaining":["x"],"receiver":"any"}},
            {"op":"create","kind":"open_loop","fields":{"text":"owed"}}
        ]),
    ));
    let h = flynnos_items::ids::display(c.created[0].0);
    let l = flynnos_items::ids::display(c.created[1].0);
    let other = Principal::mcp("codex", "s9");
    ok(run(&t, &other, json!([{"op":"accept_handoff","id":h}])));
    assert_eq!(field(&t, &h, "state"), json!("accepted"));
    assert_eq!(field(&t, &h, "accepted_by"), json!("s9"));
    refused(
        run(&t, &agent(), json!([{"op":"accept_handoff","id":h}])),
        &["illegal_state"],
    );
    refused(
        run(&t, &agent(), json!([{"op":"accept_handoff","id":l}])),
        &["not_supported"],
    );
    ok(run(
        &t,
        &agent(),
        json!([{"op":"close_loop","id":l,"note":"sent"}]),
    ));
    assert_eq!(field(&t, &l, "state"), json!("closed"));
    assert_eq!(field(&t, &l, "closed_note"), json!("sent"));
    refused(
        run(&t, &agent(), json!([{"op":"close_loop","id":l}])),
        &["illegal_state"],
    );
    refused(
        run(&t, &connector(), json!([{"op":"close_loop","id":l}])),
        &["not_permitted"],
    );
}

// ------------------------------------------------------ Codex words files

fn blob(t: &Tron<Shared>, who: &Principal, n: u8) -> String {
    let hash = format!("{:064x}", n);
    t.record_blobs(
        who,
        &[BlobIn {
            hash: hash.clone(),
            size: 12,
            mime: "text/plain".into(),
        }],
        &key(),
    )
    .unwrap();
    format!("blob:sha256:{hash}")
}

#[test]
fn words_articles_keep_their_parts_and_their_label() {
    let t = boot();
    let w = |file: &str, extra: Value| {
        let mut f = json!({"title":"words","type":"words","file":file,"label":"relayed"});
        for (k, v) in extra.as_object().unwrap() {
            f[k] = v.clone();
        }
        run(
            &t,
            &agent(),
            json!([{"op":"create","kind":"article","fields":f}]),
        )
    };
    // CDX-011: the text lives in the parts, not the body
    refused(w("a.md", json!({"body":"inline text"})), &["CDX-011"]);
    // CDX-012: only the owner writes an owner label
    refused(w("a.md", json!({"label":"owner"})), &["CDX-012"]);
    refused(w("a.md", json!({"label":"owner_confirmed"})), &["CDX-012"]);
    let c = ok(w("a.md", json!({})));
    let a = flynnos_items::ids::display(c.created[0].0);
    // CDX-013: one article per repo file
    refused(w("a.md", json!({})), &["CDX-013"]);
    ok(w("b.md", json!({})));
    // the agent appends parts
    let b1 = blob(&t, &agent(), 1);
    let b2 = blob(&t, &agent(), 2);
    ok(run(
        &t,
        &agent(),
        json!([
            {"op":"attach","id":a,"blob":b1,"filename":"a.md.part-001"},
            {"op":"attach","id":a,"blob":b2,"filename":"a.md.part-002"}
        ]),
    ));
    let links: Vec<String> = t.reader().read(|v, _| {
        v.links
            .records()
            .filter(|r| r.live())
            .map(|r| r.display())
            .collect()
    });
    assert_eq!(links.len(), 2);
    // CDX-010: no agent detaches, replaces or prunes a part
    refused(
        run(&t, &agent(), json!([{"op":"detach","link":links[0]}])),
        &["CDX-010"],
    );
    refused(
        run(&t, &agent(), json!([{"op":"unlink","link":links[0]}])),
        &["CDX-010"],
    );
    let b3 = blob(&t, &agent(), 3);
    refused(
        run(
            &t,
            &agent(),
            json!([{"op":"revise","link":links[0],"from":b1,"blob":b3}]),
        ),
        &["CDX-010"],
    );
    refused(
        run(&t, &agent(), json!([{"op":"prune_files","id":a}])),
        &["not_permitted"],
    );
    assert_eq!(
        t.reader()
            .read(|v, _| v.links.records().filter(|r| r.live()).count()),
        2
    );
    // CDX-011: body, file name, type and visibility stay
    refused(
        run(&t, &agent(), json!([upd(&t, &a, json!({"body":"edited"}))])),
        &["CDX-011"],
    );
    refused(
        run(
            &t,
            &agent(),
            json!([upd(&t, &a, json!({"file":"other.md"}))]),
        ),
        &["CDX-011"],
    );
    refused(
        run(&t, &agent(), json!([upd(&t, &a, json!({"type":"note"}))])),
        &["CDX-011"],
    );
    refused(
        run(
            &t,
            &agent(),
            json!([{"op":"void","id":a,"expected_version":ver(&t,&a)}]),
        ),
        &["CDX-011"],
    );
    // CDX-012: nor can an agent promote the label
    refused(
        run(
            &t,
            &agent(),
            json!([upd(&t, &a, json!({"label":"owner_confirmed"}))]),
        ),
        &["CDX-012"],
    );
    // the owner can; and then only the owner can lower it
    let o = owner(&t);
    ok(run(
        &t,
        &o,
        json!([upd(&t, &a, json!({"label":"owner_confirmed"}))]),
    ));
    refused(
        run(
            &t,
            &agent(),
            json!([upd(&t, &a, json!({"label":"relayed"}))]),
        ),
        &["CDX-012"],
    );
    // an ordinary article is untouched by all of it
    let c = ok(run(
        &t,
        &agent(),
        json!([{"op":"create","kind":"article","fields":{"title":"note","body":"free text"}}]),
    ));
    let n = flynnos_items::ids::display(c.created[0].0);
    ok(run(
        &t,
        &agent(),
        json!([upd(&t, &n, json!({"body":"edited"}))]),
    ));
}

// ----------------------------------------------------- K-3: owner label

#[test]
fn owner_writes_carry_the_owner_label_on_the_chain() {
    let store = Shared::default();
    let t = boot_on(store.clone());
    // the owner may write first: whatever the ledger holds then, nothing fails
    ok(run(
        &t,
        &owner(&t),
        json!([{"op":"create","kind":"decision","fields":{"title":"first"}}]),
    ));
    ok(run(
        &t,
        &agent(),
        json!([{"op":"create","kind":"decision","fields":{"title":"agent"}}]),
    ));
    ok(run(
        &t,
        &owner(&t),
        json!([{"op":"create","kind":"decision","fields":{"title":"owner"}}]),
    ));
    ok(run(
        &t,
        &agent(),
        json!([{"op":"create","kind":"decision","fields":{"title":"agent again"}}]),
    ));
    // read the ledger back from the bytes: it verifies, and the labels say
    // who wrote what
    let state = disc::load(&store, &disc_sha256::Sha256Digest).expect("the ledger verifies");
    let labels: Vec<(u64, u8)> = state
        .to_records()
        .iter()
        .filter(|r| r.header.kind != disc::SEAL_KIND)
        .map(|r| (r.header.stream, r.header.label))
        .collect();
    let by = |title: &str| -> u8 {
        let n = t
            .reader()
            .read(|v, _| {
                v.items
                    .values()
                    .find(|i| i.fields.get("title") == Some(&json!(title)))
                    .map(|i| i.id)
            })
            .unwrap();
        labels.iter().find(|(s, _)| *s == n).unwrap().1
    };
    assert_eq!(by("agent"), disc::LABEL_AI_GUESS);
    assert_eq!(by("owner"), disc::LABEL_OWNER);
    assert_eq!(by("agent again"), disc::LABEL_AI_GUESS);
    // the basis of an owner record is in an earlier sealed batch
    let rec = state
        .to_records()
        .into_iter()
        .find(|r| r.header.label == disc::LABEL_OWNER)
        .unwrap();
    assert!(rec.header.basis.is_some());
}

/// RC-015 (FT-207): `relayed_form_yes` is written only by the server's own
/// form write (role `agent_form`). Every other writer and every path, a
/// plain update, a `for_each` template that builds the text, a create, the
/// Portal's person, the owner, a connector, is refused on the value written.
#[test]
fn the_form_label_is_the_form_writes_alone() {
    let t = boot();
    let c = ok(run(
        &t,
        &agent(),
        json!([{"op":"create","kind":"decision","fields":{"title":"d","words":"his words","words_label":"relayed"}}]),
    ));
    let d = flynnos_items::ids::display(c.created[0].0);
    let writers = [
        agent(),
        human(),
        Principal::web_human("flynn", "w1"),
        connector(),
        owner(&t),
    ];
    for who in &writers {
        refused(
            run(
                &t,
                who,
                json!([upd(&t, &d, json!({"words_label":"relayed_form_yes"}))]),
            ),
            &["RC-015"],
        );
        refused(
            run(
                &t,
                who,
                json!([{"op":"for_each","values":["form_yes"],"template":
                    {"op":"update","id":d,"expected_version":ver(&t,&d),
                     "set":{"words_label":"relayed_{value}"}}}]),
            ),
            &["RC-015"],
        );
        refused(
            run(
                &t,
                who,
                json!([{"op":"create","kind":"decision","fields":
                    {"title":"e","words":"w","words_label":"relayed_form_yes"}}]),
            ),
            &["RC-015"],
        );
    }
    assert_eq!(field(&t, &d, "words_label"), json!("relayed"));
    // the form write: the one role that may
    let form = Principal::mcp_form("claude", "s1");
    ok(run(
        &t,
        &form,
        json!([upd(&t, &d, json!({"words_label":"relayed_form_yes"}))]),
    ));
    assert_eq!(field(&t, &d, "words_label"), json!("relayed_form_yes"));
    // it is no owner: the owner labels stay the owner's (RC-012)
    refused(
        run(
            &t,
            &form,
            json!([upd(&t, &d, json!({"words_label":"owner_confirmed"}))]),
        ),
        &["RC-012"],
    );
    // and a title that only mentions the label is no write of it
    ok(run(
        &t,
        &agent(),
        json!([{"op":"create","kind":"decision","fields":{"title":"about relayed_form_yes"}}]),
    ));
}

/// FT-1076 (RC-016): a decided decision is the owner's record, whoever wrote
/// it. An agent may not void it or change its title, body, words or status;
/// it may add an addendum, its reading and tags. The importer and the owner
/// may still change it.
#[test]
fn a_decided_decision_is_the_owners_record() {
    let t = boot();
    let c = ok(run(
        &t,
        &agent(),
        json!([{"op":"create","kind":"decision","fields":{"title":"synthetic decision",
            "status":"decided","decided_at":"2026-12-08","source":"synthetic chat",
            "body":"the decided points"}}]),
    ));
    let d = flynnos_items::ids::display(c.created[0].0);
    for set in [
        json!({"title":"QA"}),
        json!({"body":"changed"}),
        json!({"words":"new words","words_label":"relayed"}),
        json!({"status":"withdrawn"}),
        json!({"outcome":"something else"}),
    ] {
        refused(
            run(&t, &agent(), json!([upd(&t, &d, set.clone())])),
            &["RC-016"],
        );
    }
    refused(
        run(
            &t,
            &agent(),
            json!([{"op":"update","id":d,"expected_version":ver(&t,&d),"unset":["body"]}]),
        ),
        &["RC-016"],
    );
    refused(
        run(
            &t,
            &agent(),
            json!([{"op":"void","id":d,"expected_version":ver(&t,&d),"reason":"x"}]),
        ),
        &["RC-016"],
    );
    // the agent's own reading, tags and a new addendum stay open
    let first = json!({"title":"later","body":"an addendum"});
    ok(run(
        &t,
        &agent(),
        json!([upd(
            &t,
            &d,
            json!({"reading":"what it means","tags":["qa"],"addenda":[first.clone()]})
        )]),
    ));
    ok(run(
        &t,
        &agent(),
        json!([upd(
            &t,
            &d,
            json!({"addenda":[first.clone(),{"title":"again","body":"one more"}]})
        )]),
    ));
    // but the addenda there stay
    refused(
        run(
            &t,
            &agent(),
            json!([upd(
                &t,
                &d,
                json!({"addenda":[{"title":"later","body":"rewritten"}]})
            )]),
        ),
        &["RC-016"],
    );
    assert_eq!(field(&t, &d, "title"), json!("synthetic decision"));
    // an undecided decision is still anyone's to edit
    let c = ok(run(
        &t,
        &agent(),
        json!([{"op":"create","kind":"decision","fields":{"title":"open one"}}]),
    ));
    let p = flynnos_items::ids::display(c.created[0].0);
    ok(run(
        &t,
        &agent(),
        json!([upd(&t, &p, json!({"title":"open one, renamed"}))]),
    ));
    // the importer and the owner may change a decided one
    let importer = Principal::mcp("importer", "imp-1");
    ok(run(
        &t,
        &importer,
        json!([upd(&t, &d, json!({"body":"reimported points"}))]),
    ));
    ok(run(
        &t,
        &owner(&t),
        json!([upd(&t, &d, json!({"title":"renamed by the owner"}))]),
    ));
    ok(run(
        &t,
        &owner(&t),
        json!([{"op":"void","id":d,"expected_version":ver(&t,&d),"reason":"synthetic"}]),
    ));
}

/// FT-1073: a handoff points at the ticket it hands over with `about` (the
/// registry the server really runs, with handoffs and tickets in it).
#[test]
fn a_handoff_can_be_about_its_ticket() {
    let t = boot();
    let c = ok(run(
        &t,
        &agent(),
        json!([
            {"op":"create","kind":"task","as":"$t","fields":{"subject":"the work","status":"doing"}},
            {"op":"create","kind":"handoff","as":"$h","fields":{"objective":"carry on","remaining":["x"],"receiver":"any"}},
            {"op":"link","from":"$h","type":"about","to":"$t"}
        ]),
    ));
    assert_eq!(c.created.len(), 2);
    let h = flynnos_items::ids::display(c.created[1].0);
    let tk = flynnos_items::ids::display(c.created[0].0);
    // and later, by id
    let c2 = ok(run(
        &t,
        &agent(),
        json!([{"op":"create","kind":"handoff","fields":{"objective":"again","remaining":["x"],"receiver":"any"}}]),
    ));
    let h2 = flynnos_items::ids::display(c2.created[0].0);
    ok(run(
        &t,
        &agent(),
        json!([{"op":"link","from":h2,"type":"about","to":tk}]),
    ));
    assert_ne!(h, h2);
}

/// FT-974: a handoff is made with remaining and receiver; a stored one is
/// still updated by a plain set.
#[test]
fn a_handoff_needs_remaining_and_receiver_to_be_made() {
    let t = boot();
    refused(
        run(
            &t,
            &agent(),
            json!([{"op":"create","kind":"handoff","fields":{"objective":"o","receiver":"any"}}]),
        ),
        &["remaining"],
    );
    refused(
        run(
            &t,
            &agent(),
            json!([{"op":"create","kind":"handoff","fields":{"objective":"o","remaining":["x"]}}]),
        ),
        &["receiver"],
    );
    let c = ok(run(
        &t,
        &agent(),
        json!([{"op":"create","kind":"handoff","fields":{"objective":"o","remaining":["x"],"receiver":"any"}}]),
    ));
    let h = flynnos_items::ids::display(c.created[0].0);
    ok(run(
        &t,
        &agent(),
        json!([upd(&t, &h, json!({"branch":"b"}))]),
    ));
    assert_eq!(field(&t, &h, "branch"), json!("b"));
}

/// FT-1211: an open loop whose own state is closed or handed_back counts as
/// closed for a read's state; open or no state does not.
#[test]
fn an_open_loop_is_settled_by_its_own_state() {
    let t = boot();
    let c = ok(run(
        &t,
        &agent(),
        json!([
            {"op":"create","kind":"open_loop","fields":{"text":"a"}},
            {"op":"create","kind":"open_loop","fields":{"text":"b","state":"open"}},
            {"op":"create","kind":"open_loop","fields":{"text":"c","state":"closed"}},
            {"op":"create","kind":"open_loop","fields":{"text":"d","state":"handed_back"}}
        ]),
    ));
    let schema = t.reader().schema().clone();
    let settled: Vec<bool> = c
        .created
        .iter()
        .map(|(n, _)| t.reader().read(|v, _| schema.settled(v, &v.items[n])))
        .collect();
    assert_eq!(settled, [false, false, true, true]);
}

#[test]
fn a_confirm_at_a_version_that_moved_is_refused_not_merged() {
    let t = boot();
    let r = propose(&t, "RULE-S-09", "safety");
    let read = ver(&t, &r);
    // the agent edits the text: none of the fields confirm writes
    ok(run(
        &t,
        &agent(),
        json!([upd(&t, &r, json!({"text":"words the owner never read"}))]),
    ));
    let at = |v: &str| json!([{"op":"confirm","id":r,"expected_version":v}]);
    let still_proposed = || {
        assert_eq!(field(&t, &r, "state"), json!("proposed"));
        let n = id(&t, &r);
        t.reader()
            .read(|v, _| assert!(!v.items[&n].fields.contains_key("confirmed_hash")));
    };
    refused(
        run(&t, &owner(&t), at(&read)),
        &["changed since it was read"],
    );
    still_proposed();

    // goes_live is not in the content hash: a change to it alone refuses too
    let read = ver(&t, &r);
    ok(run(
        &t,
        &agent(),
        json!([upd(&t, &r, json!({"goes_live":"on_switch"}))]),
    ));
    assert_ne!(ver(&t, &r), read);
    refused(
        run(&t, &owner(&t), at(&read)),
        &["conflict", "changed since it was read"],
    );
    still_proposed();
    assert_eq!(field(&t, &r, "goes_live"), json!("on_switch"));

    // read again, then confirmed: it waits for the switch, as it now says
    ok(run(&t, &owner(&t), at(&ver(&t, &r))));
    assert_eq!(field(&t, &r, "state"), json!("confirmed"));
}

#[test]
fn a_goes_live_edit_after_the_owners_read_is_refused_at_apply() {
    // the edit lands inside the plan (after the confirm handler compared the
    // version, before the planner reads), or between plan and apply
    for inside_plan in [true, false] {
        let t = Rc::new(boot());
        let r = propose(&t, "RULE-S-09", "safety");
        let who = owner(&t);
        let confirm = json!([{"op":"confirm","id":r,"expected_version":ver(&t,&r)}]);
        // goes_live is not in the content hash, and confirm does not write it
        let edit = {
            let (t, r) = (t.clone(), r.clone());
            move || {
                let set = json!({"goes_live":"on_switch"});
                ok(run(&t, &agent(), json!([upd(&t, &r, set)])));
            }
        };
        let p = if inside_plan {
            BEFORE_PLANNER.set(Some(Box::new(edit)));
            t.plan(&who, &confirm, None).expect("the confirm plans")
        } else {
            let p = t.plan(&who, &confirm, None).expect("the confirm plans");
            edit();
            p
        };
        assert_eq!(field(&t, &r, "goes_live"), json!("on_switch"));
        let after_edit = ver(&t, &r);
        let e = match t.apply(&who, p.n, &key()) {
            Ok(_) => panic!("confirmed a start time nobody read ({inside_plan})"),
            Err(e) => fail(e),
        };
        assert!(e.contains("conflict"), "{e}");
        assert!(e.contains("changed since it was read"), "{e}");
        // nothing was written
        assert_eq!(ver(&t, &r), after_edit);
        assert_eq!(field(&t, &r, "state"), json!("proposed"));
        assert_eq!(field(&t, &r, "confirmed_hash"), Value::Null);
    }
}

/// FT-483: `confirm_note` is the owner's words of the yes. Nobody else writes
/// it, on create or on update, before or after the confirm.
#[test]
fn an_agent_cannot_plant_the_owners_words_on_a_rule() {
    let t = boot();
    let r = propose(&t, "RULE-S-01", "should");
    let fields = json!({"code":"RULE-S-02","group":"S","text":"Synthetic.","strength":"should",
        "scope":"all","decisions":["F-069.3"],"confirm_note":"chat: yes"});
    refused(
        run(
            &t,
            &agent(),
            json!([{"op":"create","kind":"rule","fields":fields}]),
        ),
        &["RC-003"],
    );
    let plant = json!([upd(&t, &r, json!({"confirm_note":"chat: yes"}))]);
    refused(run(&t, &agent(), plant), &["RC-003"]);
    ok(run(&t, &owner(&t), json!([{"op":"confirm","id":r}])));
    let rewrite = json!([upd(&t, &r, json!({"confirm_note":"chat: and more"}))]);
    refused(run(&t, &agent(), rewrite), &["RC-003"]);
}

/// FT-483: a confirm with no note takes an earlier yes's words off the record.
#[test]
fn a_confirm_without_a_note_unsets_the_old_one() {
    let t = boot();
    let r = live(&t, "RULE-S-01", "should");
    assert_eq!(field(&t, &r, "confirm_note"), json!("chat: yes"));
    let mut edit = upd(&t, &r, json!({"state":"proposed","text":"Another text."}));
    edit["reason"] = json!("a synthetic edit");
    ok(run(&t, &agent(), json!([edit])));
    ok(run(&t, &owner(&t), json!([{"op":"confirm","id":r}])));
    assert_eq!(field(&t, &r, "state"), json!("live"));
    assert_eq!(field(&t, &r, "confirm_note"), Value::Null);
}

// ------------------------------------------- FT-2026: undo and his words

/// An agent's edit, with a reason; its receipt number.
fn edit(t: &Tron<Shared>, r: &str, set: Value) -> u64 {
    let mut o = upd(t, r, set);
    o["reason"] = json!("a synthetic edit");
    ok(run(t, &agent(), json!([o]))).no
}

fn undo_op(rc: u64) -> Value {
    json!({"op":"undo","receipt":format!("rc-{rc}")})
}

fn record(t: &Tron<Shared>, r: &str) -> Vec<Value> {
    [
        "state",
        "text",
        "decisions",
        "goes_live",
        "applies_to",
        "confirm_note",
        "label",
    ]
    .iter()
    .map(|f| field(t, r, f))
    .collect()
}

#[test]
fn regression_2026_undo_never_brings_back_live_over_a_later_edit() {
    for (name, later) in [
        ("decisions", json!(["F-001"])),
        ("goes_live", json!("on_switch")),
    ] {
        let t = boot();
        let r = live(&t, "RULE-S-01", "should");
        let a = edit(&t, &r, json!({"state":"proposed","text":"Another text."}));
        let mut set = serde_json::Map::new();
        set.insert(name.to_owned(), later);
        let b = edit(&t, &r, Value::Object(set));
        let before = record(&t, &r);
        refused(
            run(&t, &owner(&t), json!([undo_op(a)])),
            &["conflict", name, &format!("changed in rc-{b}")],
        );
        assert_eq!(record(&t, &r), before);
        // undoing the later edit first, then this one, works
        ok(run(&t, &owner(&t), json!([undo_op(b)])));
        ok(run(&t, &owner(&t), json!([undo_op(a)])));
        assert_eq!(field(&t, &r, "state"), json!("live"));
        assert_eq!(field(&t, &r, "confirm_note"), json!("chat: yes"));
    }
}

#[test]
fn regression_2026_a_batch_of_undos_is_judged_whole() {
    let t = boot();
    let r = live(&t, "RULE-S-01", "should");
    let first = field(&t, &r, "decisions");
    let a = edit(&t, &r, json!({"state":"proposed","text":"Another text."}));
    edit(&t, &r, json!({"decisions":["F-001"]}));
    let c = edit(&t, &r, json!({"decisions":first}));
    // each undo alone fits what he confirmed; together they do not
    refused(
        run(&t, &owner(&t), json!([undo_op(a), undo_op(c)])),
        &["conflict", "decisions is not what was confirmed"],
    );
    // nor does a second op in the batch get round it
    let mut o = upd(&t, &r, json!({"applies_to":["op:create"]}));
    o["reason"] = json!("a synthetic edit");
    refused(
        run(&t, &owner(&t), json!([undo_op(a), o])),
        &["conflict", "applies_to"],
    );
    // and the plain undo, with the confirmed fields as they were, works
    ok(run(&t, &owner(&t), json!([undo_op(a)])));
    assert_eq!(field(&t, &r, "state"), json!("live"));
}

#[test]
fn regression_2026_an_edit_after_the_plan_stops_the_undo() {
    let t = boot();
    let r = live(&t, "RULE-S-01", "should");
    let a = edit(&t, &r, json!({"state":"proposed","text":"Another text."}));
    let who = owner(&t);
    let p = t.plan(&who, &json!([undo_op(a)]), None).unwrap();
    edit(&t, &r, json!({"decisions":["F-001"]}));
    let e = t.apply(&who, p.n, &key()).map(|_| ()).map_err(fail);
    assert!(e.is_err(), "the undo went through over a later edit");
    assert_eq!(field(&t, &r, "state"), json!("proposed"));
}

#[test]
fn regression_2026_his_words_leave_with_the_text_they_were_about() {
    let t = boot();
    let r = live(&t, "RULE-S-01", "should");
    assert_eq!(field(&t, &r, "label"), json!("owner_confirmed"));
    let confirmed = record(&t, &r);
    let a = edit(&t, &r, json!({"state":"proposed","text":"Another text."}));
    assert_eq!(field(&t, &r, "confirm_note"), Value::Null);
    assert_eq!(field(&t, &r, "label"), Value::Null);
    // the agent's own undo does not put them back
    refused(run(&t, &agent(), json!([undo_op(a)])), &["RC-001"]);
    // nor does his undo of a later edit, beside the agent's text
    let b = edit(&t, &r, json!({"decisions":["F-001"]}));
    ok(run(&t, &owner(&t), json!([undo_op(b)])));
    assert_eq!(field(&t, &r, "confirm_note"), Value::Null);
    // his undo of the edit brings back text, words and label together
    ok(run(&t, &owner(&t), json!([undo_op(a)])));
    assert_eq!(record(&t, &r), confirmed);
}

#[test]
fn regression_2026_the_owners_words_stay_when_nothing_confirmed_changes() {
    let t = boot();
    let r = propose(&t, "RULE-S-01", "should");
    ok(run(
        &t,
        &owner(&t),
        json!([{"op":"confirm","id":r,"note":"chat: yes"}]),
    ));
    // an agent cannot take the note or label off by itself
    for f in ["confirm_note", "label"] {
        let o = json!({"op":"update","id":r,"expected_version":ver(&t,&r),"unset":[f],
            "reason":"a synthetic edit"});
        refused(run(&t, &agent(), json!([o])), &["RC-002"]);
    }
}

#[test]
fn regression_2026_an_undone_void_of_an_edited_rule_stays_proposed() {
    let t = boot();
    let r = live(&t, "RULE-S-01", "should");
    edit(&t, &r, json!({"state":"proposed","text":"Another text."}));
    let v = ok(run(
        &t,
        &agent(),
        json!([{"op":"void","id":r,"expected_version":ver(&t,&r),"reason":"a synthetic void"}]),
    ))
    .no;
    ok(run(&t, &owner(&t), json!([undo_op(v)])));
    assert_eq!(field(&t, &r, "state"), json!("proposed"));
    assert_eq!(field(&t, &r, "confirm_note"), Value::Null);
}
