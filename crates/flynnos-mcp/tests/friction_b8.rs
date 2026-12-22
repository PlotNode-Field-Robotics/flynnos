//! Friction batch B8: a for_each close template takes a note (FT-1245).
//! Synthetic data only.

mod common;

use common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::json;

#[test]
fn a_for_each_close_template_takes_a_note_as_a_plain_close_does() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let one = a.make_item("task", json!({"title":"one","status":"todo"}), "k-b8-0001");
    let two = a.make_item("task", json!({"title":"two","status":"todo"}), "k-b8-0002");
    let v1 = a.ok("get", json!({"ids":[one]}))["items"][0]["v"].clone();
    let v2 = a.ok("get", json!({"ids":[two]}))["items"][0]["v"].clone();
    assert_eq!(v1, v2, "both are fresh items");
    let p = a.ok(
        "plan",
        json!({"ops":[{"op":"for_each","values":[one, two],
            "template":{"op":"close","id":"{value}","expected_version":v1,"note":"closed {value} in PR 9"}}]}),
    );
    let r = a.ok(
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "k-b8-0003"}),
    );
    assert_eq!(r["data"]["comments"].as_array().unwrap().len(), 2, "{r}");
    let w = a.ok("get", json!({"ids":[one], "view":"work"}));
    assert_eq!(w["items"][0]["state"], "closed", "{w}");
    assert!(
        w["items"][0]["comments"]["last"]["body"]
            .as_str()
            .unwrap()
            .starts_with("closed "),
        "{w}"
    );
}
