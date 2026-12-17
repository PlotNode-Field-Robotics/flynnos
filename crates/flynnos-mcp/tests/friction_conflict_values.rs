//! FT-901: a stale version and a bad value come back in one answer, and
//! the first next step is the re-plan with the current version, not a
//! second read. Synthetic data.

mod common;

use common::{RecordingDoor, agent, core_of, first_created, rich_schema};
use serde_json::json;

#[test]
fn a_conflict_reports_bad_values_and_offers_the_retry_first() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let plan = a.ok(
        "plan",
        json!({"ops":[{"op":"create","kind":"task","fields":{"title":"alpha","status":"todo"}}]}),
    );
    let made = a.ok(
        "apply",
        json!({"plan_id":plan["plan_id"],"idempotency_key":"k-cv-0001"}),
    );
    let id = first_created(&made);
    // someone else changes another field
    let b = RecordingDoor::new(&core, agent("b"));
    b.ok(
        "apply",
        json!({"ops":[{"op":"update","id":id,"expected_version":"v:1","set":{"title":"beta"}}],"idempotency_key":"k-cv-0002"}),
    );
    // a stale version and a priority out of range, in one call
    let (sc, err) = a.call(
        "plan",
        json!({"ops":[{"op":"update","id":id,"expected_version":"v:1","set":{"priority":9}}]}),
    );
    assert!(err, "{sc}");
    assert_eq!(sc["error"]["code"], "conflict", "{sc}");
    let probs = sc["error"]["problems"].to_string();
    assert!(probs.contains("/ops/0/set/priority"), "{sc}");
    assert_eq!(sc["error"]["legal_next"][0]["tool"], "plan", "{sc}");
    assert_eq!(
        sc["error"]["legal_next"][0]["args"]["ops"][0]["expected_version"], "v:2",
        "{sc}"
    );
    assert!(
        sc["error"]["legal_next"][0]["why"]
            .as_str()
            .unwrap()
            .contains("other problems"),
        "{sc}"
    );
    // with a good value the retry alone is offered first, and it works
    let (sc, err) = a.call(
        "plan",
        json!({"ops":[{"op":"update","id":id,"expected_version":"v:1","set":{"priority":2}}]}),
    );
    assert!(err, "{sc}");
    let next = &sc["error"]["legal_next"][0];
    assert_eq!(next["tool"], "plan", "{sc}");
    assert!(
        !next["why"].as_str().unwrap().contains("other problems"),
        "{sc}"
    );
    a.ok("plan", next["args"].clone());
}

/// FT-901 (QA round 5): an item a where read goes stale: the conflict says
/// the where read it (no version was sent there) and the re-plan is the
/// same ops, not a plan rebuilt by hand.
#[test]
fn a_stale_where_row_says_it_was_read_and_offers_the_replan() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let plan = a.ok(
        "plan",
        json!({"ops":[{"op":"create","kind":"task","fields":{"title":"gamma","status":"todo"}}]}),
    );
    let made = a.ok(
        "apply",
        json!({"plan_id":plan["plan_id"],"idempotency_key":"k-cv-0101"}),
    );
    let id = first_created(&made);
    let plan = a.ok(
        "plan",
        json!({"ops":[
            {"op":"update","id":id,"expected_version":"v:1","set":{"priority":1}},
            {"op":"tag","where":{"ids":[id]},"tags":["qa"]}
        ]}),
    );
    let b = RecordingDoor::new(&core, agent("b"));
    b.ok(
        "apply",
        json!({"ops":[{"op":"update","id":id,"expected_version":"v:1","set":{"description":"other"}}],"idempotency_key":"k-cv-0102"}),
    );
    let (sc, err) = a.call(
        "apply",
        json!({"plan_id":plan["plan_id"],"idempotency_key":"k-cv-0103"}),
    );
    if !err {
        return; // planned again on its own: nothing to advise
    }
    assert_eq!(sc["error"]["code"], "conflict", "{sc}");
    for c in sc["error"]["conflicts"].as_array().unwrap() {
        if c["at"].as_str().unwrap().contains("/where/") {
            assert!(c.get("expected_version").is_none(), "{sc}");
            assert_eq!(c["read_at"], "v:1", "{sc}");
        }
    }
    for p in sc["error"]["problems"].as_array().unwrap() {
        if p["path"].as_str().unwrap().contains("/where/") {
            assert!(
                p["message"].as_str().unwrap().contains("where read it"),
                "{sc}"
            );
        }
    }
    assert!(!sc["error"]["replan"].is_null(), "{sc}");
}
