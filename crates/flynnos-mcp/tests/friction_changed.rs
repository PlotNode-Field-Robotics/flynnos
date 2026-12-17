//! FT-1017: apply's `changed` names every field the write changed on the
//! item, not only the last op's; a write to several items says it per item.
//! Synthetic data only.

mod common;

use common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::json;

#[test]
fn changed_names_every_field_of_every_op() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let id = a.make_item(
        "task",
        json!({"title":"alpha","status":"todo","priority":2}),
        "k-ch-0001",
    );
    let id2 = a.make_item(
        "task",
        json!({"title":"beta","status":"todo","priority":2}),
        "k-ch-0002",
    );
    let p = a.ok(
        "plan",
        json!({"ops":[
            {"op":"update","id":id,"expected_version":"v:1","set":{"priority":3}},
            {"op":"tag","id":id,"tags":["x1"]}
        ]}),
    );
    let done = a.ok(
        "apply",
        json!({"plan_id":p["plan_id"],"idempotency_key":"k-ch-0003"}),
    );
    let ch = done["mws"]["changed"].as_array().expect("changed");
    assert!(ch.contains(&json!("/fields/priority")), "{done}");
    assert!(ch.contains(&json!("/fields/tags")), "{done}");
    // two items: each row has its own
    let v = a.ok("get", json!({"ids":[id]}))["items"][0]["v"].clone();
    let p = a.ok(
        "plan",
        json!({"ops":[
            {"op":"update","id":id,"expected_version":v,"set":{"priority":1}},
            {"op":"update","id":id2,"expected_version":"v:1","set":{"title":"gamma"}}
        ]}),
    );
    let done = a.ok(
        "apply",
        json!({"plan_id":p["plan_id"],"idempotency_key":"k-ch-0004"}),
    );
    assert!(done["mws"].get("changed").is_none(), "{done}");
    let rows = done["mws"]["items"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{done}");
    for r in rows {
        assert!(
            r["changed"].as_array().is_some_and(|c| !c.is_empty()),
            "{done}"
        );
    }
}
