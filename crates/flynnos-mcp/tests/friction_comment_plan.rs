//! FT-1040: a plan of only comments points at apply with the same ops,
//! and a comment beside another op rides in the plan. Synthetic data.

mod common;

use common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::json;

#[test]
fn comments_alone_go_to_apply_and_beside_ops_ride_in_the_plan() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let x = a.make_item("task", json!({"title":"one","status":"todo"}), "k-cp-0001");
    let ops = json!([{"op":"comment","id":x,"body":"seen"}]);
    let (sc, err) = a.call("plan", json!({"ops":ops}));
    assert!(err, "{sc}");
    let next = &sc["error"]["legal_next"];
    assert_eq!(next[0]["tool"], "apply", "{sc}");
    assert_eq!(next[0]["args"]["ops"], ops, "{sc}");
    assert_eq!(next[1]["tool"], "comment", "{sc}");
    // the advice works as given, with a new key
    let mut args = next[0]["args"].clone();
    args["idempotency_key"] = json!("k-cp-0002");
    a.ok("apply", args);
    // beside another op a comment is taken by plan
    a.ok(
        "plan",
        json!({"ops":[
            {"op":"tag","id":x,"tags":["qa"]},
            {"op":"comment","id":x,"body":"tagged"}
        ]}),
    );
}
