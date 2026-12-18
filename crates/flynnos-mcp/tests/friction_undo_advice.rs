//! FT-1004: an undo refused for a later change gives advice undo can take:
//! no expected_version, no "same ops with a new version". Synthetic data.

mod common;

use common::{RecordingDoor, agent, core_of, first_created, rich_schema};
use serde_json::json;

#[test]
fn an_undo_conflict_gives_undo_advice() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let plan = a.ok(
        "plan",
        json!({"ops":[{"op":"create","kind":"task","fields":{"title":"alpha","status":"todo"}}]}),
    );
    let made = a.ok(
        "apply",
        json!({"plan_id":plan["plan_id"],"idempotency_key":"k-ua-0001"}),
    );
    let id = first_created(&made);
    let rc = made["data"]["ledger"]["receipt"]
        .as_str()
        .unwrap()
        .to_owned();
    // someone changes it after
    let b = RecordingDoor::new(&core, agent("b"));
    b.ok(
        "apply",
        json!({"ops":[{"op":"update","id":id,"expected_version":"v:1","set":{"title":"beta"}}],"idempotency_key":"k-ua-0002"}),
    );
    let (sc, err) = a.call("plan", json!({"ops":[{"op":"undo","receipt":rc}]}));
    assert!(err, "{sc}");
    assert_eq!(sc["error"]["code"], "conflict", "{sc}");
    let text = sc["error"]["legal_next"].to_string();
    assert!(!text.contains("expected_version as"), "{sc}");
    assert!(!text.contains("new expected_version"), "{sc}");
    assert_eq!(sc["error"]["legal_next"][0]["tool"], "history", "{sc}");
    for c in sc["error"]["conflicts"].as_array().unwrap() {
        assert!(c.get("expected_version").is_none(), "{sc}");
    }
}

/// FT-1004: a claim taken on a created item afterwards leaves it as made, so
/// the undo of its create still plans.
#[test]
fn a_claim_after_a_create_does_not_block_its_undo() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let plan = a.ok(
        "plan",
        json!({"ops":[{"op":"create","kind":"task","fields":{"title":"alpha","status":"todo"}}]}),
    );
    let made = a.ok(
        "apply",
        json!({"plan_id":plan["plan_id"],"idempotency_key":"k-ub-0001"}),
    );
    let id = first_created(&made);
    let rc = made["data"]["ledger"]["receipt"]
        .as_str()
        .unwrap()
        .to_owned();
    let c = a.ok(
        "claim",
        json!({"ids":[id],"ttl_s":60,"idempotency_key":"k-ub-0002"}),
    );
    a.ok(
        "release",
        json!({"claim":c["data"]["claim"],"token":c["data"]["token"],"reason":"done","idempotency_key":"k-ub-0003"}),
    );
    let (sc, err) = a.call("plan", json!({"ops":[{"op":"undo","receipt":rc}]}));
    assert!(!err, "{sc}");
}
