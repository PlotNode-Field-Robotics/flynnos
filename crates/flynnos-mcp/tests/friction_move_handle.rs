//! FT-1060: a move of an item made in the same plan is one problem that
//! says to give the create its parent, not two that disagree. Synthetic
//! data only.

mod common;

use common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::json;

#[test]
fn a_move_of_a_new_item_says_set_parent_on_the_create() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let (sc, err) = a.call(
        "plan",
        json!({"ops":[
            {"op":"create","kind":"task","as":"$t1","fields":{"title":"child","status":"todo"}},
            {"op":"create","kind":"epic","as":"$e","fields":{"title":"parent","status":"todo"}},
            {"op":"move","id":"$t1","parent":"$e"}
        ]}),
    );
    assert!(err, "{sc}");
    let probs = sc["error"]["problems"].as_array().unwrap();
    let at2: Vec<_> = probs
        .iter()
        .filter(|p| p["path"].as_str().unwrap().starts_with("/ops/2"))
        .collect();
    assert_eq!(at2.len(), 1, "{sc}");
    assert_eq!(at2[0]["path"], "/ops/2/id", "{sc}");
    assert!(
        at2[0]["fix"]
            .as_str()
            .unwrap()
            .contains("\"parent\":\"$e\""),
        "{sc}"
    );
    // the fix as given plans
    a.ok(
        "plan",
        json!({"ops":[
            {"op":"create","kind":"epic","as":"$e","fields":{"title":"parent","status":"todo"}},
            {"op":"create","kind":"task","as":"$t1","parent":"$e","fields":{"title":"child","status":"todo"}}
        ]}),
    );
}
