//! FT-945: an apply refused because an item is locked keeps the plan, the
//! locked advice names the real item, and a spent plan says it was spent.
//! Synthetic data only.

mod common;

use common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::json;

#[test]
fn a_locked_apply_keeps_the_plan_and_names_the_item() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let b = RecordingDoor::new(&core, agent("b"));
    let id = a.make_item(
        "task",
        json!({"title":"alpha","status":"todo","priority":2}),
        "k-lp-0001",
    );
    let p = b.ok(
        "plan",
        json!({"ops":[{"op":"update","id":id,"expected_version":"v:1","set":{"priority":3}}]}),
    );
    // someone else claims the item between plan and apply
    let c = a.ok(
        "claim",
        json!({"ids":[id],"ttl_s":600,"idempotency_key":"k-lp-0002"}),
    );
    let (sc, err) = b.call(
        "apply",
        json!({"plan_id":p["plan_id"],"idempotency_key":"k-lp-0003"}),
    );
    assert!(err, "{sc}");
    assert_eq!(sc["error"]["code"], "locked", "{sc}");
    // the advice names the locked item, never an empty list or an example
    let next = sc["error"]["legal_next"].as_array().unwrap();
    assert_eq!(next[0]["tool"], "get", "{sc}");
    assert_eq!(next[0]["args"]["ids"], json!([id]), "{sc}");
    assert_eq!(next[1]["args"]["id"], json!(id), "{sc}");
    let m = sc["error"]["message"].as_str().unwrap();
    assert!(!m.contains(" ms "), "{m}");
    // the claim ends: the same plan applies, under the same key
    a.ok(
        "release",
        json!({"disposition":"done","claim":c["data"]["claim"],"token":c["data"]["token"],"idempotency_key":"k-lp-0004"}),
    );
    b.ok(
        "apply",
        json!({"plan_id":p["plan_id"],"idempotency_key":"k-lp-0003"}),
    );
    // now it is spent: plan_not_found says it was applied
    let (sc, err) = b.call(
        "apply",
        json!({"plan_id":p["plan_id"],"idempotency_key":"k-lp-0005"}),
    );
    assert!(err, "{sc}");
    assert_eq!(sc["error"]["code"], "plan_not_found", "{sc}");
    assert_eq!(sc["error"]["cause"], "applied", "{sc}");
    assert!(
        sc["error"]["message"]
            .as_str()
            .unwrap()
            .contains("already applied"),
        "{sc}"
    );
}

#[test]
fn a_release_of_an_unknown_claim_points_at_the_brief_not_an_empty_get() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let (sc, err) = a.call(
        "release",
        json!({"disposition":"done","claim":"cl-999999","token":"deadbeef","idempotency_key":"k-lp-0101"}),
    );
    assert!(err, "{sc}");
    for n in sc["error"]["legal_next"].as_array().unwrap() {
        if n["tool"] == "get" {
            assert_ne!(n["args"]["ids"], json!([]), "{sc}");
        }
    }
}
