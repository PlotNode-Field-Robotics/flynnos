//! FT-903: {prev} with no as is refused where it sits; a child voided or
//! closed later in the same plan is not named as left open; an item closed
//! earlier in the plan is not "unblocked". Synthetic data only.

mod common;

use common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::json;

#[test]
fn prev_needs_as() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let (sc, err) = a.call(
        "plan",
        json!({"ops":[{"op":"for_each","values":["a","b"],"template":{"op":"create","kind":"task","fields":{"title":"{value} after {prev}","status":"todo"}}}]}),
    );
    assert!(err, "{sc}");
    let text = sc["error"]["problems"].to_string();
    assert!(text.contains("has no as"), "{sc}");
    // with as it plans
    a.ok(
        "plan",
        json!({"ops":[{"op":"for_each","values":["a","b"],"template":{"op":"create","kind":"task","as":"$x{i}","fields":{"title":"{value} after {prev}","status":"todo"}}}]}),
    );
}

#[test]
fn later_ops_on_children_and_blockers_count() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let p = a.make_item(
        "epic",
        json!({"title":"parent","status":"todo"}),
        "k-wo-0001",
    );
    let child = a.make_item("task", json!({"title":"kid","status":"todo"}), "k-wo-0003");
    let plan = a.ok(
        "plan",
        json!({"ops":[{"op":"move","id":child,"expected_version":"v:1","parent":p}]}),
    );
    a.ok(
        "apply",
        json!({"plan_id":plan["plan_id"],"idempotency_key":"k-wo-0004"}),
    );
    let pv = a.ok("get", json!({"ids":[p]}))["items"][0]["v"].clone();
    let cv = a.ok("get", json!({"ids":[child]}))["items"][0]["v"].clone();
    // parent first, child after: no warning that the child stays open
    let r = a.ok(
        "plan",
        json!({"ops":[
            {"op":"close","id":p,"expected_version":pv},
            {"op":"close","id":child,"expected_version":cv}
        ]}),
    );
    let warns = r.to_string();
    assert!(!warns.contains(&format!("({child})")), "{r}");
    // a blocker closed after the item it blocks unblocks nothing
    let x = a.make_item(
        "task",
        json!({"title":"blocker","status":"todo"}),
        "k-wo-0005",
    );
    let y = a.make_item(
        "task",
        json!({"title":"blocked","status":"todo"}),
        "k-wo-0006",
    );
    a.ok(
        "apply",
        json!({"ops":[{"op":"link","from":x,"type":"blocks","to":y}],"idempotency_key":"k-wo-0007"}),
    );
    let r = a.ok(
        "plan",
        json!({"ops":[
            {"op":"close","id":y,"expected_version":"v:1"},
            {"op":"close","id":x,"expected_version":"v:1"}
        ],"preview":"full"}),
    );
    for row in r["preview"].as_array().unwrap() {
        if let Some(u) = row.get("unblocks") {
            assert!(!u.to_string().contains(&y), "{r}");
        }
    }
}
