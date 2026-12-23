//! FT-1665 (was FT-1040): a plan takes comments on their own and beside
//! other ops. Synthetic data.

use crate::common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::json;

#[test]
fn comments_are_taken_by_plan_alone_and_beside_ops() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let x = a.make_item("task", json!({"title":"one","status":"todo"}), "k-cp-0001");
    let p = a.ok(
        "plan",
        json!({"ops":[{"op":"comment","id":x,"body":"seen"}]}),
    );
    assert_eq!(p["counts"]["comment"], 1, "{p}");
    let r = a.ok(
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "k-cp-0002"}),
    );
    assert_eq!(r["data"]["comments"].as_array().unwrap().len(), 1, "{r}");
    // comments cannot be undone, so no undo is offered
    assert!(r["data"].get("undo").is_none(), "{r}");
    // beside another op a comment is taken by plan too
    a.ok(
        "plan",
        json!({"ops":[
            {"op":"tag","id":x,"tags":["qa"]},
            {"op":"comment","id":x,"body":"tagged"}
        ]}),
    );
}
