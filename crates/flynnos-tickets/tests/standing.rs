//! A6, standing: a done close and a ticked line say how they are known, and
//! who wrote decides, not the word typed. All through TRON over an in-memory
//! store. Every value is synthetic.

use disc_store_file::MemStore;
use flynnos_items::ManualClock;
use flynnos_items::model::ItemState;
use flynnos_items::plan::Presented;
use flynnos_items::store::CounterRng;
use flynnos_tickets::computed::{self, DAY_MS, days_from_civil};
use flynnos_tickets::standing::{self, By, UNKNOWN};
use flynnos_tron::{Done, OwnerProof, OwnerVerifier, Principal, Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;

struct TestVerifier;
impl OwnerVerifier for TestVerifier {
    fn verify(&self, session: &str, p: &OwnerProof) -> bool {
        p.key_id == "owner-key" && p.signature == b"ok" && p.signed == session.as_bytes()
    }
}

struct T {
    tron: Tron<MemStore>,
    keys: std::cell::Cell<u32>,
}

fn boot() -> T {
    let noon = days_from_civil(2026, 12, 5) * DAY_MS + 12 * 3_600_000;
    let tron = Tron::boot(
        MemStore::new(),
        flynnos_tickets::default_plugins(computed::utc_day()).unwrap(),
        TronConfig {
            owner_verifier: Some(Arc::new(TestVerifier)),
            exporter: None,
            devices: None,
        },
        Arc::new(ManualClock::new(noon)),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    T {
        tron,
        keys: std::cell::Cell::new(0),
    }
}

fn agent() -> Principal {
    Principal::mcp("desk-a", "desk-a-s1")
}

fn flynnos() -> Principal {
    Principal::connector("standing", "standing-s1")
}

impl T {
    fn owner(&self) -> Principal {
        let cli = Principal::cli("flynn", "cli-1");
        let proof = OwnerProof {
            key_id: "owner-key".into(),
            signed: b"cli-1".to_vec(),
            signature: b"ok".to_vec(),
        };
        self.tron.owner(&cli, &proof).expect("a valid proof")
    }

    fn key(&self) -> String {
        self.keys.set(self.keys.get() + 1);
        format!("k-standing-{:06}", self.keys.get())
    }

    /// Plan and apply; the warning codes and the ids created.
    fn run(&self, who: &Principal, ops: Value) -> (Vec<&'static str>, Vec<u64>) {
        let p = self
            .tron
            .plan(who, &ops, None)
            .unwrap_or_else(|r| panic!("{ops} refused: {:?}", r.problems));
        let codes = p.planned.warnings.iter().map(|w| w.code).collect();
        match self.tron.apply(who, p.n, &self.key()) {
            Ok(Done::Applied(a)) => (codes, a.committed.created.iter().map(|c| c.0).collect()),
            other => panic!("{ops}: {other:?}"),
        }
    }

    fn task(&self, who: &Principal, fields: Value) -> u64 {
        let mut f = json!({"subject": "Test the pump"});
        for (k, v) in fields.as_object().unwrap() {
            f[k.as_str()] = v.clone();
        }
        // only a build (or an epic) has acceptance lines
        let kind = if f.get("acceptance").is_some() {
            "build"
        } else {
            "task"
        };
        self.run(who, json!([{"op":"create","kind":kind,"fields":f}]))
            .1[0]
    }

    fn item(&self, id: u64) -> ItemState {
        self.tron.reader().read(|v, _| v.items[&id].clone())
    }

    /// One op on `id` at its current version.
    fn on(&self, who: &Principal, id: u64, mut op: Value) -> Vec<&'static str> {
        op["id"] = json!(flynnos_items::ids::display(id));
        op["expected_version"] = json!(format!("v:{}", self.item(id).version));
        self.run(who, json!([op])).0
    }

    fn how(&self, id: u64) -> Option<String> {
        let it = self.item(id);
        self.tron
            .reader()
            .read(|v, _| standing::of_close(v, &it))
            .map(|s| s.how)
    }

    fn stored(&self, id: u64) -> Option<Value> {
        self.item(id).fields.get("known").cloned()
    }
}

#[test]
fn an_agents_done_close_is_said_and_a_canceled_one_says_nothing() {
    let t = boot();
    let a = t.task(&agent(), json!({}));
    assert_eq!(t.how(a), None, "open");
    assert!(t.on(&agent(), a, json!({"op":"close"})).is_empty());
    assert_eq!(t.stored(a), Some(json!({"how":"said"})));
    assert_eq!(t.how(a).as_deref(), Some("said"));

    let b = t.task(&agent(), json!({}));
    t.on(&agent(), b, json!({"op":"close","resolution":"wont_do"}));
    assert_eq!(t.stored(b), None);
    assert_eq!(t.how(b), None);
}

#[test]
fn an_agents_update_cannot_type_a_stronger_word() {
    let t = boot();
    let a = t.task(
        &agent(),
        json!({"acceptance": [{"text":"pump runs","done":false}]}),
    );
    for set in [
        json!({"known":{"how":"seen","ref":"PR#1"}}),
        json!({"known":{"how":"confirmed"}}),
        json!({"acceptance":[{"text":"pump runs","done":true,"how":"seen"}]}),
        json!({"acceptance":[{"text":"pump runs","done":false,"how":"ran"}]}),
    ] {
        let ops = json!([{"op":"update","id":flynnos_items::ids::display(a),
            "expected_version":format!("v:{}", t.item(a).version),"set":set}]);
        let r = t.tron.plan(&agent(), &ops, None).expect_err("refused");
        assert!(
            r.problems
                .iter()
                .any(|p| p.rule.as_deref() == Some("TK-019")),
            "{:?}",
            r.problems
        );
    }
    let w = t.on(
        &agent(),
        a,
        json!({"op":"update","set":{"known":{"how":"said","ref":"PR#1"}}}),
    );
    assert!(w.is_empty(), "{w:?}");
    t.on(&agent(), a, json!({"op":"close"}));
    assert_eq!(t.stored(a), Some(json!({"how":"said","ref":"PR#1"})));

    // a line FlynnOS settled is carried along by a later update of the list
    let b = t.task(
        &agent(),
        json!({"acceptance": [{"text":"merged","done":false}]}),
    );
    let settled = json!({"text":"merged","done":true,"how":"seen"});
    t.on(
        &flynnos(),
        b,
        json!({"op":"update","set":{"acceptance":[settled]}}),
    );
    t.on(
        &agent(),
        b,
        json!({"op":"update","set":{"acceptance":[settled, {"text":"more","done":false}]}}),
    );
}

#[test]
fn a_new_ticket_with_a_stronger_word_is_warned_and_closes_as_said() {
    let t = boot();
    let a = t.task(&agent(), json!({"known":{"how":"seen","ref":"PR#1"}}));
    let w = t.on(&agent(), a, json!({"op":"close"}));
    assert!(w.contains(&"how_is_the_servers"), "{w:?}");
    assert_eq!(t.stored(a), Some(json!({"how":"said","ref":"PR#1"})));
    assert_eq!(t.how(a).as_deref(), Some("said"));
}

#[test]
fn a_create_and_close_in_one_plan_is_said_too() {
    let t = boot();
    let (w, ids) = t.run(
        &agent(),
        json!([
            {"op":"create","kind":"task","as":"$t",
             "fields":{"subject":"Test the pump","known":{"how":"ran"}}},
            {"op":"close","id":"$t"}
        ]),
    );
    assert!(w.contains(&"how_is_the_servers"), "{w:?}");
    assert_eq!(t.stored(ids[0]), Some(json!({"how":"said"})));
}

#[test]
fn flynns_close_is_confirmed() {
    let t = boot();
    let a = t.task(&agent(), json!({}));
    let owner = t.owner();
    t.on(&owner, a, json!({"op":"close"}));
    assert_eq!(t.how(a).as_deref(), Some("confirmed"));

    // a person on the Portal is Flynn too, whatever word is stored
    let b = t.task(&agent(), json!({}));
    let me = Principal::web_human("flynn", "portal:s-1");
    t.on(
        &agent(),
        b,
        json!({"op":"update","set":{"known":{"how":"said","ref":"PR#1"}}}),
    );
    t.on(&me, b, json!({"op":"close"}));
    assert_eq!(t.stored(b), Some(json!({"how":"confirmed","ref":"PR#1"})));
    assert_eq!(t.how(b).as_deref(), Some("confirmed"));
}

#[test]
fn what_flynnos_saw_is_kept_until_a_reopen() {
    let t = boot();
    let a = t.task(&agent(), json!({}));
    let w = t.on(
        &flynnos(),
        a,
        json!({"op":"update","set":{"known":{"how":"seen","ref":"PR#1"}}}),
    );
    assert!(w.is_empty(), "{w:?}");
    let w = t.on(&agent(), a, json!({"op":"close"}));
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(t.how(a).as_deref(), Some("seen"));

    t.on(&agent(), a, json!({"op":"reopen"}));
    assert_eq!(t.how(a), None);
    t.on(&agent(), a, json!({"op":"close"}));
    assert_eq!(
        t.how(a).as_deref(),
        Some("said"),
        "old proof is not repeated"
    );
}

#[test]
fn a_close_with_no_record_reads_unknown() {
    let t = boot();
    let a = t.task(&agent(), json!({}));
    t.on(&agent(), a, json!({"op":"close"}));
    // as a ticket closed before `known` existed stands
    let mut old = t.item(a);
    old.fields.remove("known");
    let s = t.tron.reader().read(|v, _| standing::of_close(v, &old));
    assert_eq!(s.unwrap().how, UNKNOWN);
}

#[test]
fn who_ticked_comes_from_history_not_from_the_word() {
    let t = boot();
    let line = |text: &str, done: bool| json!({"text": text, "done": done});
    let a = t.task(
        &agent(),
        json!({"acceptance": [line("pump runs", false), line("merged", false)]}),
    );
    // FlynnOS ticks line 2
    let w = t.on(
        &flynnos(),
        a,
        json!({"op":"update","set":{"acceptance":[
            line("pump runs", false),
            {"text":"merged","done":true,"how":"ran","ref":"PR#1"}
        ]}}),
    );
    assert!(w.is_empty(), "{w:?}");
    let it = t.item(a);
    let ticks = t.tron.reader().read(|v, _| standing::ticks(v, &it));
    assert_eq!(ticks.len(), 1);
    assert_eq!((ticks[0].n, ticks[0].by), (2, By::FlynnOs));
    assert_eq!(ticks[0].standing.how, "ran");

    // the agent that holds the claim ticks its own line
    let b = t.task(&agent(), json!({"acceptance": [line("pump runs", false)]}));
    let Ok(Done::Applied(grant)) = t.tron.claim(&agent(), &[b], 60_000, None, &t.key()) else {
        panic!("claim");
    };
    let held = Presented {
        claim: grant.claim,
        token: grant.token,
    };
    let ops = json!([{"op":"update","id":flynnos_items::ids::display(b),
        "expected_version":format!("v:{}", t.item(b).version),
        "set":{"acceptance":[{"text":"pump runs","done":true}]}}]);
    let p = t.tron.plan(&agent(), &ops, Some(held)).unwrap();
    t.tron.apply(&agent(), p.n, &t.key()).unwrap();
    let it = t.item(b);
    let ticks = t.tron.reader().read(|v, _| standing::ticks(v, &it));
    assert_eq!(ticks[0].standing.how, "said");
    assert_eq!((ticks[0].by, ticks[0].doer), (By::Agent, true));
}

impl T {
    /// Whether TK-019 refuses these ops on `id`.
    fn refused(&self, who: &Principal, id: u64, ops: &[Value]) -> bool {
        let ops: Vec<Value> = ops
            .iter()
            .map(|op| {
                let mut op = op.clone();
                op["id"] = json!(flynnos_items::ids::display(id));
                op["expected_version"] = json!(format!("v:{}", self.item(id).version));
                op
            })
            .collect();
        self.tron.plan(who, &json!(ops), None).is_err_and(|r| {
            r.problems
                .iter()
                .any(|p| p.rule.as_deref() == Some("TK-019"))
        })
    }
}

#[test]
fn regression_1913_a_reopen_takes_confirmed_away() {
    let t = boot();
    let a = t.task(&agent(), json!({}));
    t.on(&t.owner(), a, json!({"op":"close"}));
    assert_eq!(t.stored(a), Some(json!({"how":"confirmed"})));
    t.on(&agent(), a, json!({"op":"reopen","reason":"it broke"}));
    assert_eq!(t.stored(a), Some(json!({"how":"said"})));
    t.on(&agent(), a, json!({"op":"close"}));
    assert_eq!(t.stored(a), Some(json!({"how":"said"})));
}

#[test]
fn regression_1913_an_agent_cannot_create_a_confirmed_line() {
    let t = boot();
    for fields in [
        json!({"subject":"Cut over","acceptance":[{"text":"approved","done":true,"how":"confirmed"}]}),
        json!({"subject":"Cut over","known":{"how":"confirmed"}}),
    ] {
        let ops = json!([{"op":"create","kind":"build","fields":fields}]);
        let r = t.tron.plan(&agent(), &ops, None).expect_err("refused");
        assert!(
            r.problems
                .iter()
                .any(|p| p.rule.as_deref() == Some("TK-019"))
        );
    }
}

#[test]
fn regression_1913_what_flynnos_wrote_stands() {
    let t = boot();
    let line = json!({"text":"the pump is merged","done":true,"how":"seen","ref":"PR#1"});
    let a = t.task(
        &agent(),
        json!({"acceptance":[{"text":"the pump is merged","done":false}]}),
    );
    t.on(
        &flynnos(),
        a,
        json!({"op":"update","set":{"known":{"how":"ran","ref":"PR#1"},"acceptance":[line]}}),
    );
    let with = |k: &str, v: Value| {
        let mut l = line.clone();
        l[k] = v;
        json!({"op":"update","set":{"acceptance":[l]}})
    };
    for op in [
        json!({"op":"update","set":{"known":{"how":"said","ref":"PR#1"}}}),
        json!({"op":"update","set":{"known":{"how":"ran","ref":"PR#999"}}}),
        json!({"op":"update","unset":["known"]}),
        json!({"op":"update","set":{"acceptance":[{"text":"something else","done":false}]}}),
        with("ref", json!("PR#999")),
        with("done", json!(false)),
        with("how", json!("said")),
        with("text", json!("the whole site is approved")),
    ] {
        assert!(t.refused(&agent(), a, std::slice::from_ref(&op)), "{op}");
    }
    // a typo in the text is only an edit, and the tick stays FlynnOS's
    t.on(&agent(), a, with("text", json!("the pump is mergd")));
    let it = t.item(a);
    let ticks = t.tron.reader().read(|v, _| standing::ticks(v, &it));
    assert_eq!(ticks[0].standing.how, "seen");
    // one typo from what FlynnOS wrote, never a walk away from it
    assert!(t.refused(&agent(), a, &[with("text", json!("the pump is merd"))]));
}

#[test]
fn regression_1913_nothing_under_confirmed_changes() {
    let t = boot();
    let a = t.task(
        &agent(),
        json!({"acceptance":[{"text":"pump runs","done":false}]}),
    );
    let line = json!({"text":"pump runs","done":true,"how":"confirmed"});
    t.on(
        &t.owner(),
        a,
        json!({"op":"update","set":{"acceptance":[line]}}),
    );
    let typo = json!({"op":"update","set":{"acceptance":[{"text":"pump run","done":true,"how":"confirmed"}]}});
    assert!(t.refused(&agent(), a, &[typo]));
}

#[test]
fn regression_1913_a_reopen_and_retype_in_one_plan_is_refused() {
    let t = boot();
    let a = t.task(&agent(), json!({}));
    t.on(&t.owner(), a, json!({"op":"close"}));
    let ops = json!([
        {"op":"reopen","id":flynnos_items::ids::display(a),
         "expected_version":format!("v:{}", t.item(a).version),"reason":"it broke"},
        {"op":"update","id":flynnos_items::ids::display(a),
         "expected_version":format!("v:{}", t.item(a).version),"set":{"known":{"how":"confirmed"}}}
    ]);
    let r = t.tron.plan(&agent(), &ops, None).expect_err("refused");
    assert!(
        r.problems
            .iter()
            .any(|p| p.rule.as_deref() == Some("TK-019"))
    );
}
