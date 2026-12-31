//! FT-903: {prev} with no as is refused where it sits; a child voided or
//! closed later in the same plan is not named as left open; an item closed
//! earlier in the plan is not "unblocked". Synthetic data only.

use crate::common::{RecordingDoor, agent, core_of, rich_schema};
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
        ],"preview":"full"}),
    );
    let warns = r.to_string();
    assert!(!warns.contains(&format!("({child})")), "{r}");
    assert!(!warns.contains("open_children\":[\""), "{r}");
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
    let lp = a.ok(
        "plan",
        json!({"ops":[{"op":"link","from":x,"type":"blocks","to":y}]}),
    );
    a.ok(
        "apply",
        json!({"plan_id":lp["plan_id"],"idempotency_key":"k-wo-0007"}),
    );
    let xv = a.ok("get", json!({"ids":[x]}))["items"][0]["v"].clone();
    let yv = a.ok("get", json!({"ids":[y]}))["items"][0]["v"].clone();
    let r = a.ok(
        "plan",
        json!({"ops":[
            {"op":"close","id":y,"expected_version":yv},
            {"op":"close","id":x,"expected_version":xv}
        ],"preview":"full"}),
    );
    for row in r["preview"].as_array().unwrap() {
        if let Some(u) = row.get("unblocks") {
            assert!(!u.to_string().contains(&y), "{r}");
        }
    }
}

// FT-2006: a child the same plan moves elsewhere is not one the close leaves
#[test]
fn a_child_moved_away_before_the_close_is_not_warned_about() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let old = a.make_item(
        "epic",
        json!({"title":"old parent","status":"todo"}),
        "k-wo-0101",
    );
    let new = a.make_item(
        "epic",
        json!({"title":"new parent","status":"todo"}),
        "k-wo-0102",
    );
    let child = a.make_item("task", json!({"title":"kid","status":"todo"}), "k-wo-0103");
    let plan = a.ok(
        "plan",
        json!({"ops":[{"op":"move","id":child,"expected_version":"v:1","parent":old}]}),
    );
    a.ok(
        "apply",
        json!({"plan_id":plan["plan_id"],"idempotency_key":"k-wo-0104"}),
    );
    let ov = a.ok("get", json!({"ids":[old]}))["items"][0]["v"].clone();
    let cv = a.ok("get", json!({"ids":[child]}))["items"][0]["v"].clone();
    let r = a.ok(
        "plan",
        json!({"ops":[
            {"op":"move","id":child,"expected_version":cv,"parent":new},
            {"op":"close","id":old,"expected_version":ov}
        ],"preview":"full"}),
    );
    assert!(!r.to_string().contains("they stay open"), "{r}");
}
