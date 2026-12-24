//! FT-1363: `kora_score` and `kora_miss` are ops of `plan` and `apply`. The
//! kernel only routes them to Kora; who is calling comes from the
//! connection. Kora itself is a fake here (its own tests are in the kora
//! crate).

use crate::common::{agent, core_of, rich_schema};
use disc_store_file::MemStore;
use flynnos_items::model::Actor;
use flynnos_mcp::brief::{BriefCfg, KoraCaller, KoraRefusal};
use flynnos_mcp::{Core, Ident};
use flynnos_sextant::Door;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

type Seen = Arc<Mutex<Vec<(String, KoraCaller)>>>;

fn core(seen: &Seen) -> Core<MemStore> {
    let mut cfg = BriefCfg::default();
    let s = Arc::clone(seen);
    cfg.kora_score_plan = Some(Arc::new(move |ops, who, _| {
        s.lock().unwrap().push(("plan".into(), who.clone()));
        if ops[0]["verdict"] == "bad" {
            return Err(KoraRefusal {
                code: "invalid_argument",
                message: "verdict is right, wrong, noise or missed".into(),
            });
        }
        Ok(json!({"plan_id": "pl-k1", "rows": 3}))
    }));
    let s = Arc::clone(seen);
    cfg.kora_score_log = "FT-1".into();
    cfg.kora_score_apply = Some(Arc::new(move |plan, key, rows, who, _| {
        s.lock()
            .unwrap()
            .push((format!("apply {plan} {key} {rows:?}"), who.clone()));
        Ok(json!({"marked": 3, "counted": 2, "kept_as_history_only": 1,
            "audit": {"agent": who.agent, "session": who.session, "door": who.door,
                "plan": plan, "plan_digest": "d", "rows": 3, "marked": 3,
                "verdicts": {"agreed": 3}}}))
    }));
    core_of(rich_schema()).with_brief_cfg(cfg)
}

fn call(c: &Core<MemStore>, who: &Ident, tool: &str, args: Value) -> (Value, bool) {
    let r = c.call(tool, args.as_object().cloned(), who);
    (
        r.structured_content.clone().unwrap(),
        r.is_error == Some(true),
    )
}

fn ops() -> Value {
    json!([{"op": "kora_score", "where": {"playbook": "oom_kill"}, "verdict": "right", "note": "same fix"}])
}

#[test]
fn plan_then_apply_reach_kora_with_the_callers_own_identity() {
    let seen: Seen = Seen::default();
    let c = core(&seen);
    let who = Ident {
        actor: Some(Actor {
            agent: "desk-a".into(),
            session: "desk-a-conn".into(),
        }),
        door: Door::Remote,
        scopes: None,
    };
    let (p, err) = call(&c, &who, "plan", json!({"ops": ops()}));
    assert!(!err, "{p}");
    assert_eq!(p["plan_id"], "pl-k1");
    assert_eq!(p["rows"], 3);
    let (a, err) = call(
        &c,
        &who,
        "apply",
        json!({"plan_id": "pl-k1", "expect_rows": 3, "idempotency_key": "k-kora-score-0001"}),
    );
    assert!(!err, "{a}");
    // the plan's comment goes on the log ticket; here there is none, so the
    // answer says it was not written, and the marks stand
    assert_eq!(a["data"]["ledger_comment"]["written"], false, "{a}");
    assert_eq!(a["mws"]["outcome"], "applied");
    assert_eq!(a["data"]["marked"], 3);
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    for (_, c) in seen.iter() {
        assert_eq!(c.agent, "desk-a");
        assert_eq!(c.session, "desk-a-conn");
        assert_eq!(c.door, "remote");
    }
    assert!(seen[1].0.contains("pl-k1") && seen[1].0.contains("k-kora-score-0001"));
    assert!(seen[1].0.contains("Some(3)"), "{}", seen[1].0);
}

#[test]
fn kora_ops_go_alone_and_need_a_plan() {
    let seen: Seen = Seen::default();
    let c = core(&seen);
    let who = agent("desk-a");
    // mixed with an item op: refused, nothing reaches Kora
    let mixed = json!([
        {"op": "kora_miss", "device": "DV-13", "time": "2026-12-21 07:30", "what": "x"},
        {"op": "capture", "subject": "a thing"}
    ]);
    let (e, err) = call(&c, &who, "plan", json!({"ops": mixed}));
    assert!(err, "{e}");
    // inline apply of Kora ops is refused: the plan shows the row count first
    let (e, err) = call(
        &c,
        &who,
        "apply",
        json!({"ops": ops(), "idempotency_key": "k-kora-score-0002"}),
    );
    assert!(err, "{e}");
    assert!(seen.lock().unwrap().is_empty());
    // a refusal from Kora comes back with its code
    let bad = json!([{"op": "kora_score", "verdict": "bad"}]);
    let (e, err) = call(&c, &who, "plan", json!({"ops": bad}));
    assert!(err);
    assert_eq!(e["error"]["code"], "invalid_argument");
}

#[test]
fn without_kora_the_ops_say_so() {
    let c = core_of(rich_schema());
    let (e, err) = call(&c, &agent("desk-a"), "plan", json!({"ops": ops()}));
    assert!(err);
    assert_eq!(e["error"]["code"], "not_supported");
    let (e, err) = call(
        &c,
        &agent("desk-a"),
        "apply",
        json!({"plan_id": "pl-k1", "idempotency_key": "k-kora-score-0003"}),
    );
    assert!(err, "{e}");
}

#[test]
fn a_key_never_stands_for_both_an_item_write_and_koras_marks() {
    let seen: Seen = Seen::default();
    let c = core(&seen);
    let who = agent("desk-a");
    let capture = json!([{"op": "capture", "title": "a thing"}]);
    let (a, err) = call(
        &c,
        &who,
        "apply",
        json!({"ops": capture, "idempotency_key": "k-kora-both-0001"}),
    );
    assert!(!err, "{a}");
    // the kernel's key is not Kora's to take
    let (e, err) = call(
        &c,
        &who,
        "apply",
        json!({"plan_id": "pl-k1", "expect_rows": 3, "idempotency_key": "k-kora-both-0001"}),
    );
    assert!(err, "{e}");
    assert_eq!(e["error"]["code"], "idempotency_key_reused", "{e}");
    assert!(seen.lock().unwrap().is_empty(), "Kora was not asked");
}

/// The other direction: a key Kora's marks were applied under is refused for
/// an item write and for a seen marker.
#[test]
fn a_key_koras_marks_used_is_not_free_for_another_write() {
    let seen: Seen = Seen::default();
    let c = core(&seen);
    let who = agent("desk-a");
    // the log ticket (FT-1) must exist for the kernel to hold the key
    let (a, err) = call(
        &c,
        &who,
        "apply",
        json!({"ops": [{"op": "capture", "title": "Kora log"}], "idempotency_key": "k-kora-other-0001"}),
    );
    assert!(!err, "{a}");
    let (p, err) = call(&c, &who, "plan", json!({"ops": ops()}));
    assert!(!err, "{p}");
    let (a, err) = call(
        &c,
        &who,
        "apply",
        json!({"plan_id": p["plan_id"], "expect_rows": 3, "idempotency_key": "k-kora-other-0002"}),
    );
    assert!(!err, "{a}");
    assert_eq!(a["data"]["ledger_comment"]["written"], true, "{a}");
    for ops in [
        json!([{"op": "capture", "title": "another"}]),
        json!([{"op": "mark_seen", "ids": ["FT-1"]}]),
    ] {
        let (e, err) = call(
            &c,
            &who,
            "apply",
            json!({"ops": ops, "idempotency_key": "k-kora-other-0002"}),
        );
        assert!(err, "{e}");
        assert_eq!(e["error"]["code"], "idempotency_key_reused", "{e}");
    }
}

/// FT-1880: an apply that was cut off left no comment in the ledger; Kora
/// still holds its key, and no item write gets it.
#[test]
fn a_key_kora_holds_is_refused_for_an_item_write() {
    let mut cfg = BriefCfg::default();
    cfg.kora_score_key_used = Some(Arc::new(|agent, key| {
        agent == "desk-a" && key == "k-kora-cut-0001"
    }));
    let c = core_of(rich_schema()).with_brief_cfg(cfg);
    let ops = json!([{"op": "capture", "title": "a thing"}]);
    let (e, err) = call(
        &c,
        &agent("desk-a"),
        "apply",
        json!({"ops": ops, "idempotency_key": "k-kora-cut-0001"}),
    );
    assert!(err, "{e}");
    assert_eq!(e["error"]["code"], "idempotency_key_reused", "{e}");
    // another agent's same words are its own key
    let (a, err) = call(
        &c,
        &agent("desk-b"),
        "apply",
        json!({"ops": ops, "idempotency_key": "k-kora-cut-0001"}),
    );
    assert!(!err, "{a}");
}
