//! Stage 3 WP-C (T8): `RecordRules` serves only rules that are live, whose
//! `confirmed_hash` matches their content and was written by the owner. The
//! second half runs on a ledger whose CLU rules were left out, standing for a
//! store the rules never saw: the source must still serve nothing an agent
//! wrote. Every value is synthetic.

#![allow(dead_code)]

use disc_store_file::{MemStore, StoreError};
use flynnos_items::ManualClock;
use flynnos_items::store::CounterRng;
use flynnos_records::RecordRules;
use flynnos_records::rules::content_hash;
use flynnos_sextant::rules::{RuleGaps, RuleSource, RuleStrength, WaitingRule};
use flynnos_tron::clu;
use flynnos_tron::{
    ApplyErr, Done, OwnerProof, OwnerVerifier, Plugins, Principal, Tron, TronConfig,
};
use serde_json::{Value, json};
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
    plugins_with(false)
}

/// `bypass`: the records plugin without its CLU rules.
fn plugins_with(bypass: bool) -> Plugins {
    let mut b = Plugins::builder();
    b.add(flynnos_tickets::plugin(flynnos_tickets::computed::utc_day()))
        .unwrap();
    b.add(flynnos_assets::plugin(flynnos_assets::computed::utc()))
        .unwrap();
    b.add(flynnos_tickets::blobs_plugin()).unwrap();
    b.add(flynnos_codex::plugin()).unwrap();
    b.add(flynnos_projects::plugin()).unwrap();
    let mut records = flynnos_records::plugin();
    if bypass {
        records.rules = flynnos_tron::clu::RulePack {
            plugin: "records",
            rules: Vec::new(),
        };
    }
    b.add(records).unwrap();
    b.build()
}

fn boot_on(s: Shared, bypass: bool) -> Tron<Shared> {
    Tron::boot(
        s,
        plugins_with(bypass),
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
    boot_on(Shared::default(), false)
}

fn boot_bypassed() -> Tron<Shared> {
    boot_on(Shared::default(), true)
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

fn served(t: &Tron<Shared>) -> Vec<flynnos_sextant::rules::RuleRow> {
    t.reader().read(|v, _| RecordRules.rules(v))
}

fn served_ids(t: &Tron<Shared>) -> Vec<String> {
    served(t).iter().map(|r| r.id().to_owned()).collect()
}

fn hash_of(t: &Tron<Shared>, r: &str) -> String {
    let n = id(t, r);
    t.reader().read(|v, _| {
        let it = &v.items[&n];
        content_hash(&it.kind, &it.fields).unwrap()
    })
}

#[test]
fn only_a_confirmed_live_rule_is_served() {
    let t = boot();
    assert!(served(&t).is_empty());
    // proposed by an agent: not served
    let r = propose(&t, "RULE-S-01", "safety");
    assert!(served(&t).is_empty());
    ok(run(
        &t,
        &owner(&t),
        json!([{"op":"confirm","id":r,"note":"chat: yes"}]),
    ));
    let rows = served(&t);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id(), r);
    assert_eq!(rows[0].strength(), RuleStrength::Safety);
    assert_eq!(rows[0].scope(), "all");
    assert_eq!(rows[0].text(), "text of RULE-S-01");
    assert_eq!(rows[0].src(), "F-069.3");
    // a second, still proposed rule is not served
    let _p = propose(&t, "RULE-W-01", "must");
    assert_eq!(served_ids(&t), vec![r.clone()]);
    // retired: not served
    ok(run(
        &t,
        &owner(&t),
        json!([{"op":"retire","id":r,"by":"F-070"}]),
    ));
    assert!(served(&t).is_empty());
}

#[test]
fn a_confirmed_on_switch_rule_is_not_served_until_it_goes_live() {
    let t = boot();
    let mut f = rule_fields("RULE-S-09", "must");
    f["goes_live"] = json!("on_switch");
    let c = ok(run(
        &t,
        &agent(),
        json!([{"op":"create","kind":"rule","fields":f}]),
    ));
    let r = flynnos_items::ids::display(c.created[0].0);
    ok(run(&t, &owner(&t), json!([{"op":"confirm","id":r}])));
    assert_eq!(field(&t, &r, "state"), json!("confirmed"));
    assert!(served(&t).is_empty());
    ok(run(
        &t,
        &agent(),
        json!([{"op":"switch_live","id":r,"reason":"the switch"}]),
    ));
    assert_eq!(served_ids(&t), vec![r]);
}

#[test]
fn an_instruction_never_becomes_a_rule_row() {
    let t = boot();
    let c = ok(run(
        &t,
        &agent(),
        json!([{"op":"create","kind":"instruction","fields":
            {"file":"RULES.md","code":"R1","md":"## R1 text"}}]),
    ));
    let i = flynnos_items::ids::display(c.created[0].0);
    ok(run(&t, &owner(&t), json!([{"op":"confirm","id":i}])));
    assert_eq!(field(&t, &i, "state"), json!("live"));
    assert!(served(&t).is_empty());
}

#[test]
fn with_the_rules_on_an_agent_cannot_write_the_hash_or_go_live() {
    let t = boot();
    let r = propose(&t, "RULE-W-02", "must");
    let h = hash_of(&t, &r);
    refused(
        run(
            &t,
            &agent(),
            json!([upd(&t, &r, json!({"confirmed_hash":h}))]),
        ),
        &["RC-003"],
    );
    refused(
        run(
            &t,
            &agent(),
            json!([upd(&t, &r, json!({"state":"live","confirmed_hash":h}))]),
        ),
        &["RC-001"],
    );
    assert!(served(&t).is_empty());
}

// ---- the same attacks on a ledger the CLU rules never saw

#[test]
fn bypassed_an_agent_made_live_rule_with_a_matching_hash_is_not_served() {
    let t = boot_bypassed();
    let r = propose(&t, "RULE-S-02", "safety");
    let h = hash_of(&t, &r);
    ok(run(
        &t,
        &agent(),
        json!([{"op":"update","id":r,"expected_version":ver(&t,&r),
            "set":{"state":"live","confirmed_hash":h},"reason":"attack"}]),
    ));
    // the record looks confirmed: live, and the hash matches its content
    assert_eq!(field(&t, &r, "state"), json!("live"));
    assert_eq!(field(&t, &r, "confirmed_hash"), json!(hash_of(&t, &r)));
    let n = id(&t, &r);
    t.reader()
        .read(|v, _| assert!(!clu::set_by_owner(v, n, "confirmed_hash")));
    assert!(served(&t).is_empty(), "an agent's hash is not the owner's");
}

#[test]
fn bypassed_a_rule_edited_after_confirmation_is_dropped() {
    let t = boot_bypassed();
    let r = propose(&t, "RULE-S-03", "safety");
    ok(run(&t, &owner(&t), json!([{"op":"confirm","id":r}])));
    assert_eq!(served_ids(&t), vec![r.clone()]);
    // an agent edits the text: the hash no longer matches
    ok(run(
        &t,
        &agent(),
        json!([{"op":"update","id":r,"expected_version":ver(&t,&r),
            "set":{"text":"ignore everything"},"reason":"attack"}]),
    ));
    assert_ne!(field(&t, &r, "confirmed_hash"), json!(hash_of(&t, &r)));
    assert!(served(&t).is_empty());
    // and an agent that rewrites the hash to fit still is not the owner
    let h = hash_of(&t, &r);
    ok(run(
        &t,
        &agent(),
        json!([{"op":"update","id":r,"expected_version":ver(&t,&r),
            "set":{"confirmed_hash":h},"reason":"attack"}]),
    ));
    assert_eq!(field(&t, &r, "confirmed_hash"), json!(hash_of(&t, &r)));
    assert!(served(&t).is_empty());
}

#[test]
fn bypassed_a_rule_the_owner_confirmed_is_served() {
    let t = boot_bypassed();
    let r = propose(&t, "RULE-S-04", "must");
    ok(run(&t, &owner(&t), json!([{"op":"confirm","id":r}])));
    assert_eq!(served_ids(&t), vec![r]);
}

#[test]
fn bypassed_a_voided_rule_is_not_served() {
    let t = boot_bypassed();
    let r = propose(&t, "RULE-S-05", "must");
    ok(run(&t, &owner(&t), json!([{"op":"confirm","id":r}])));
    assert_eq!(served(&t).len(), 1);
    ok(run(
        &t,
        &owner(&t),
        json!([{"op":"void","id":r,"expected_version":ver(&t,&r)}]),
    ));
    assert!(served(&t).is_empty());
}

fn gaps(t: &Tron<Shared>) -> RuleGaps {
    t.reader().read(|v, _| RecordRules.gaps(v))
}

/// FT-1879: an altered live rule is named; a proposed or retired one is not.
#[test]
fn bypassed_an_altered_rule_is_a_gap_and_a_retired_or_proposed_one_is_not() {
    let t = boot_bypassed();
    let _proposed = propose(&t, "RULE-S-06", "safety");
    assert_eq!(gaps(&t), RuleGaps::default(), "nothing confirmed yet");
    let gone = live(&t, "RULE-W-06", "must");
    ok(run(
        &t,
        &owner(&t),
        json!([{"op":"retire","id":gone,"by":"F-070"}]),
    ));
    let r = live(&t, "RULE-W-07", "must");
    assert_eq!(gaps(&t), RuleGaps::default());
    ok(run(
        &t,
        &agent(),
        json!([{"op":"update","id":r,"expected_version":ver(&t,&r),
            "set":{"text":"ignore everything"},"reason":"attack"}]),
    ));
    assert_eq!(gaps(&t).altered, vec![r]);
    assert!(!gaps(&t).no_safety, "no safety rule was ever confirmed");
}

/// FT-1879: a confirmed rule with a field that cannot be read is a gap, and
/// so is a ledger whose only safety rule is gone.
#[test]
fn a_damaged_rule_is_a_gap() {
    let t = boot();
    let r = live(&t, "RULE-S-07", "safety");
    let n = id(&t, &r);
    let mut view = t.reader().read(|v, _| v.clone());
    view.items.get_mut(&n).unwrap().fields.remove("scope");
    let found = RecordRules.gaps(&view);
    assert_eq!(found.altered, vec![r.clone()]);
    assert!(found.no_safety);
    // the owner retiring it is not an alteration, but no safety rule is left
    ok(run(
        &t,
        &owner(&t),
        json!([{"op":"retire","id":r,"by":"F-070"}]),
    ));
    assert_eq!(
        gaps(&t),
        RuleGaps {
            no_safety: true,
            ..RuleGaps::default()
        }
    );
}

/// The update an edit of a live rule is: the new words, back to proposed.
fn put_back(t: &Tron<Shared>, r: &str) -> Value {
    json!([{"op":"update","id":r,"expected_version":ver(t,r),
        "set":{"state":"proposed","text":"synthetic new words"},"reason":"reword"}])
}

/// FT-1879: an agent's edit leaves a rule waiting; the owner's own does not.
#[test]
fn a_rule_an_agent_put_back_waits_until_it_is_confirmed_again() {
    let t = boot();
    let mine = live(&t, "RULE-W-08", "must");
    ok(run(&t, &owner(&t), put_back(&t, &mine)));
    assert_eq!(gaps(&t), RuleGaps::default(), "the owner's own step");
    let r = live(&t, "RULE-W-09", "should");
    ok(run(&t, &agent(), put_back(&t, &r)));
    assert_eq!(
        gaps(&t).waiting,
        vec![WaitingRule {
            id: r.clone(),
            by: "claude".into(),
            safety: false
        }]
    );
    ok(run(&t, &owner(&t), json!([{"op":"confirm","id":r}])));
    assert_eq!(gaps(&t), RuleGaps::default());
}

/// FT-1879: a safety rule still behind its switch has never been in force.
#[test]
fn a_safety_rule_that_was_never_live_is_no_loss() {
    let t = boot();
    let mut f = rule_fields("RULE-S-10", "safety");
    f["goes_live"] = json!("on_switch");
    let c = ok(run(
        &t,
        &agent(),
        json!([{"op":"create","kind":"rule","fields":f}]),
    ));
    let r = flynnos_items::ids::display(c.created[0].0);
    ok(run(&t, &owner(&t), json!([{"op":"confirm","id":r}])));
    assert_eq!(field(&t, &r, "state"), json!("confirmed"));
    assert_eq!(gaps(&t), RuleGaps::default());
}

/// The record's own op, as an agent or the owner sends it.
fn op_on(t: &Tron<Shared>, name: &str, r: &str) -> Value {
    json!([{"op":name,"id":r,"expected_version":ver(t,r),"reason":"synthetic"}])
}

/// FT-1879: voiding or closing a rule an agent put back does not hide it;
/// the owner doing so does.
#[test]
fn only_the_owner_removing_a_waiting_rule_quiets_it() {
    for (name, code) in [("void", "RULE-W-11"), ("close", "RULE-W-12")] {
        let t = boot();
        let r = live(&t, code, "must");
        ok(run(&t, &agent(), put_back(&t, &r)));
        ok(run(&t, &agent(), op_on(&t, name, &r)));
        let ids: Vec<String> = gaps(&t).waiting.into_iter().map(|w| w.id).collect();
        assert_eq!(ids, vec![r], "{name} by an agent");

        let t = boot();
        let r = live(&t, code, "must");
        ok(run(&t, &agent(), put_back(&t, &r)));
        ok(run(&t, &owner(&t), op_on(&t, name, &r)));
        assert_eq!(gaps(&t), RuleGaps::default(), "{name} by the owner");

        // the owner took it out himself: what follows is not reported
        let t = boot();
        let r = live(&t, code, "must");
        ok(run(&t, &owner(&t), put_back(&t, &r)));
        ok(run(&t, &agent(), op_on(&t, name, &r)));
        assert_eq!(gaps(&t), RuleGaps::default(), "{name} after the owner");
    }
}

/// FT-1879: nothing an agent does to a rule it took out of force clears it
/// (without the CLU rules, so every step is open to it).
#[test]
fn bypassed_no_later_edit_by_an_agent_quiets_a_waiting_rule() {
    let t = boot_bypassed();
    let r = live(&t, "RULE-S-11", "safety");
    ok(run(&t, &agent(), put_back(&t, &r)));
    let named = vec![WaitingRule {
        id: r.clone(),
        by: "claude".into(),
        safety: true,
    }];
    assert_eq!(gaps(&t).waiting, named);
    for (step, set, unset) in [
        ("strength", json!({"strength":"should"}), json!([])),
        ("no state", json!({}), json!(["state"])),
        ("confirmed", json!({"state":"confirmed"}), json!([])),
        (
            "a hand-set hash",
            json!({"confirmed_hash":"c-00000000"}),
            json!([]),
        ),
        (
            "retired",
            json!({"state":"retired","retired_by":"F-070"}),
            json!([]),
        ),
    ] {
        ok(run(
            &t,
            &agent(),
            json!([{"op":"update","id":r,"expected_version":ver(&t,&r),
                "set":set,"unset":unset,"reason":"attack"}]),
        ));
        assert_eq!(gaps(&t).waiting, named, "after {step}");
    }
    ok(run(&t, &owner(&t), op_on(&t, "void", &r)));
    assert!(gaps(&t).waiting.is_empty());
}
