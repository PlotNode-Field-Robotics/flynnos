//! FT-466: a fresh Portal passkey (the step-up owner, `Principal::web_owner`)
//! counts as the owner for undoing an agent's change and confirming an asset,
//! for adding, hiding or showing a top-level category (FT-685), and for
//! nothing else. The asset and category parts are in those plugins' tests
//! (they need their kinds and rules). Every id and value is synthetic.

use disc_store_file::MemStore;
use flynnos_items::store::CounterRng;
use flynnos_items::{ManualClock, TestSchema};
use flynnos_tron::{
    Done, OwnerProof, OwnerVerifier, Plugin, Plugins, Principal, Role, RulePack, Tron, TronConfig,
};
use serde_json::{Value, json};
use std::sync::Arc;

/// A passkey short id (`Passkey.id`), not a credential id.
const CRED: &str = "pk-0001";

struct TestVerifier;
impl OwnerVerifier for TestVerifier {
    fn verify(&self, session: &str, p: &OwnerProof) -> bool {
        p.key_id == "owner-key" && p.signature == b"ok" && p.signed == session.as_bytes()
    }
}

fn boot() -> Tron<MemStore> {
    let mut b = Plugins::builder();
    b.add(Plugin {
        schema: Arc::new(TestSchema::default()),
        ops: vec![],
        rules: RulePack::default(),
    })
    .unwrap();
    Tron::boot(
        MemStore::new(),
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

fn agent() -> Principal {
    Principal::mcp("claude", "s1")
}

fn person() -> Principal {
    Principal::web_human("flynn", "portal:s-1")
}

fn step_up() -> Principal {
    Principal::web_owner("flynn", "portal:s-1", CRED)
}

fn cli_owner(t: &Tron<MemStore>) -> Principal {
    let proof = OwnerProof {
        key_id: "owner-key".into(),
        signed: b"cli-1".to_vec(),
        signature: b"ok".to_vec(),
    };
    t.owner(&Principal::cli("flynn", "cli-1"), &proof)
        .expect("a valid proof")
}

/// Plan and apply; the receipt number.
fn run(t: &Tron<MemStore>, who: &Principal, ops: Value) -> u64 {
    let p = t.plan(who, &ops, None).unwrap_or_else(|r| panic!("{r:?}"));
    match t
        .apply(who, p.n, &format!("k-{}-{}", who.agent(), p.n))
        .unwrap()
    {
        Done::Applied(ok) => ok.committed.no,
        other => panic!("{other:?}"),
    }
}

fn ver(t: &Tron<MemStore>, s: &str) -> String {
    let n = flynnos_items::plan::parse_id(&**t.reader().schema(), s).unwrap();
    format!("v:{}", t.reader().read(|v, _| v.items[&n].version))
}

fn status(t: &Tron<MemStore>, s: &str) -> Value {
    let n = flynnos_items::plan::parse_id(&**t.reader().schema(), s).unwrap();
    t.reader()
        .read(|v, _| v.items[&n].fields.get("status").cloned())
        .unwrap_or(Value::Null)
}

/// FT-1 made by the agent, then its status changed by `who`; that receipt.
fn changed_by(t: &Tron<MemStore>, who: &Principal) -> u64 {
    run(
        t,
        &agent(),
        json!([{"op": "create", "kind": "task", "fields": {"title": "One", "status": "todo"}}]),
    );
    let v = ver(t, "FT-1");
    run(
        t,
        who,
        json!([{"op": "update", "id": "FT-1", "expected_version": v, "set": {"status": "doing"}}]),
    )
}

fn undo(rc: u64) -> Value {
    json!([{"op": "undo", "receipt": format!("rc-{rc}")}])
}

fn codes(r: &flynnos_items::Refused) -> Vec<&str> {
    r.problems.iter().map(|p| p.code).collect()
}

#[test]
fn a_step_up_undoes_an_agents_change_and_the_journal_shows_flynn_on_the_web() {
    let t = boot();
    let rc = changed_by(&t, &agent());
    assert_eq!(status(&t, "FT-1"), json!("doing"));
    let un = run(&t, &step_up(), undo(rc));
    assert_eq!(status(&t, "FT-1"), json!("todo"), "undone");
    let (blob, meta) = t
        .reader()
        .read(|v, _| (v.journal[&un].blob.clone(), v.journal[&un].meta.clone()));
    assert_eq!(blob["role"], "owner");
    assert_eq!(blob["channel"], "web");
    assert_eq!(blob["passkey"], CRED);
    assert_eq!(meta.agent, "flynn");
    assert_eq!(meta.session, "portal:s-1");
    // a write by anyone else carries no passkey, and its own channel (every
    // record names its channel since main's journal change), never `web`
    let other = t.reader().read(|v, _| v.journal[&rc].blob.clone());
    assert!(other.get("passkey").is_none(), "{other}");
    assert_eq!(other["channel"], "mcp");
    assert_eq!(other["role"], "agent");
}

#[test]
fn a_person_without_a_step_up_stays_human_and_cannot_undo_an_agents_change() {
    let t = boot();
    let rc = changed_by(&t, &agent());
    let r = t.plan(&person(), &undo(rc), None).unwrap_err();
    assert_eq!(codes(&r), ["not_permitted"], "{r:?}");
    assert_eq!(person().role(), Role::Human);
    assert!(!person().is_step_up());
    assert_eq!(status(&t, "FT-1"), json!("doing"));
}

#[test]
fn a_step_up_does_not_undo_the_owners_or_a_persons_own_write() {
    for who in [None, Some(person())] {
        let t = boot();
        let writer = who.unwrap_or_else(|| cli_owner(&t));
        let rc = changed_by(&t, &writer);
        let r = t.plan(&step_up(), &undo(rc), None).unwrap_err();
        assert_eq!(codes(&r), ["not_permitted"], "{r:?}");
        assert_eq!(r.problems[0].path, "/ops/0/receipt");
        assert_eq!(status(&t, "FT-1"), json!("doing"));
    }
}

#[test]
fn a_step_up_runs_nothing_but_its_few_ops() {
    let t = boot();
    let rc = changed_by(&t, &agent());
    let v = ver(&t, "FT-1");
    let refused = [
        json!([{"op": "create", "kind": "task", "fields": {"title": "Two"}}]),
        json!([{"op": "update", "id": "FT-1", "expected_version": v, "set": {"status": "done"}}]),
        json!([{"op": "close", "id": "FT-1", "expected_version": v}]),
        json!([{"op": "answer", "id": "FT-1", "answer": "yes"}]),
        json!([{"op": "tag", "id": "FT-1", "tags": ["x"]}]),
        // a confirm of something that is not an asset
        json!([{"op": "confirm", "id": "FT-1"}]),
        // the right op in a shape that could pick other targets
        json!([{"op": "undo", "receipt": format!("rc-{rc}"), "where": {"all": true}}]),
        json!([{"op": "for_each", "values": [rc], "template": {"op": "undo", "receipt": "rc-{value}"}}]),
        // a category op in any shape but its own, or on a sub-category
        json!([{"op": "add_category", "code": "home.solar", "label": "Solar"}]),
        json!([{"op": "add_category", "code": "home", "label": "Home", "parent": null}]),
        json!([{"op": "archive_category", "code": "home.solar"}]),
        json!([{"op": "unarchive_category", "code": "home.solar"}]),
        json!([{"op": "archive_category", "where": {"all": true}}]),
        // a good op beside a bad one: all or nothing
        json!([{"op": "undo", "receipt": format!("rc-{rc}")}, {"op": "create", "kind": "task", "fields": {"title": "Two"}}]),
        json!([]),
    ];
    for ops in refused {
        let r = t.plan(&step_up(), &ops, None).unwrap_err();
        assert!(
            codes(&r).contains(&"not_permitted"),
            "{ops}: {:?}",
            r.problems
        );
        // inline apply goes through the same check
        assert!(
            t.apply_inline(&step_up(), &ops, "k-inline-x").is_err(),
            "{ops}"
        );
    }
    assert_eq!(status(&t, "FT-1"), json!("doing"), "nothing was written");
}

#[test]
fn a_step_up_approves_exactly_one_op() {
    let t = boot();
    let rc = changed_by(&t, &agent());
    for ops in [
        // two confirms in one step-up
        json!([{"op": "confirm", "id": "AS-1"}, {"op": "confirm", "id": "AS-2"}]),
        // two ops that are each fine alone
        json!([{"op": "undo", "receipt": format!("rc-{rc}")}, {"op": "undo", "receipt": format!("rc-{rc}")}]),
    ] {
        let r = t.plan(&step_up(), &ops, None).unwrap_err();
        assert_eq!(codes(&r), ["not_permitted"], "{ops}");
        assert!(
            r.problems[0].message.contains("exactly one op"),
            "{:?}",
            r.problems
        );
        assert!(
            t.apply_inline(&step_up(), &ops, "k-inline-two").is_err(),
            "{ops}"
        );
    }
    assert_eq!(status(&t, "FT-1"), json!("doing"), "nothing was written");
    // the same undo alone still plans
    assert!(t.plan(&step_up(), &undo(rc), None).is_ok());
}

#[test]
fn a_step_up_cannot_release_anothers_claim() {
    let t = boot();
    changed_by(&t, &agent());
    let id = flynnos_items::plan::parse_id(&**t.reader().schema(), "FT-1").unwrap();
    let g = match t.claim(&agent(), &[id], 60_000, None, "k-claim").unwrap() {
        Done::Applied(g) => g,
        other => panic!("{other:?}"),
    };
    assert!(
        t.release(&step_up(), g.claim, None, Some("mine now"), "k-rel")
            .is_err(),
        "releasing another's claim stays the owner's (RL-56)"
    );
    // the owner proper still can
    let o = cli_owner(&t);
    assert!(
        t.release(&o, g.claim, None, Some("mine now"), "k-rel-o")
            .is_ok()
    );
}

#[test]
fn the_action_digest_is_for_the_planner_only_and_names_the_plan() {
    let t = boot();
    let rc = changed_by(&t, &agent());
    let p = t.plan(&step_up(), &undo(rc), None).unwrap();
    let d = t.step_up_action(&step_up(), p.n).expect("held");
    assert_eq!(
        d,
        flynnos_tron::step_up::action_digest("portal:s-1", p.n, &undo(rc), &p.planned.digest)
    );
    // nobody else sees it: another passkey, the person, an agent
    for who in [
        Principal::web_owner("flynn", "portal:s-1", "b3RoZXI"),
        person(),
        agent(),
    ] {
        assert_eq!(t.step_up_action(&who, p.n), None, "{who:?}");
    }
    // a plan of the same ops by the same principal is a different plan, and
    // its challenge cannot apply the first (the plan id is in the digest)
    let q = t.plan(&step_up(), &undo(rc), None).unwrap();
    assert_ne!(q.n, p.n);
    let dq = t.step_up_action(&step_up(), q.n).expect("held");
    assert_ne!(dq, d, "two identical plans never share an action digest");
    // gone once applied
    match t.apply(&step_up(), p.n, "k-apply-1").unwrap() {
        Done::Applied(_) => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(t.step_up_action(&step_up(), p.n), None);
}

#[test]
fn an_mcp_agent_never_becomes_an_owner() {
    let t = boot();
    let proof = OwnerProof {
        key_id: "owner-key".into(),
        signed: b"s1".to_vec(),
        signature: b"ok".to_vec(),
    };
    // a perfect owner proof on the MCP channel is still refused
    assert_eq!(t.owner(&agent(), &proof), None);
    assert_eq!(
        t.owner(&Principal::human("flynn", "s1"), &proof),
        None,
        "a person through the MCP server neither"
    );
    // and the agent's own undo of the owner-only kind stays refused
    let rc = changed_by(&t, &agent());
    let r = t
        .plan(&Principal::mcp("other", "s2"), &undo(rc), None)
        .unwrap_err();
    assert_eq!(codes(&r), ["not_permitted"]);
}

/// A list of confirms is for proposed rules that each name their version
/// (FT-483): without versions, or on anything else, the whole list is refused
/// before any passkey prompt, and nothing is written.
#[test]
fn a_list_of_confirms_that_are_not_versioned_rules_is_refused() {
    let t = boot();
    changed_by(&t, &agent());
    let v = ver(&t, "FT-1");
    for list in [
        json!([{"op":"confirm","id":"FT-1","expected_version":v},{"op":"confirm","id":"FT-2","expected_version":"v:1"}]),
        json!([{"op":"void","id":"FT-1","expected_version":v},{"op":"void","id":"FT-2","expected_version":"v:1"}]),
        // one op alone, on what is not a proposed rule or procedure
        json!([{"op":"void","id":"FT-1","expected_version":v}]),
        json!([{"op":"confirm","id":"FT-1","expected_version":v}]),
    ] {
        assert!(
            t.apply_inline(&step_up(), &list, "k-rule-list").is_err(),
            "{list}"
        );
        let r = t.plan(&step_up(), &list, None).unwrap_err();
        assert_eq!(codes(&r), ["not_permitted"], "{list}");
    }
    assert_eq!(status(&t, "FT-1"), json!("doing"), "nothing was written");
}
