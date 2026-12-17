//! FT-942: a conflict's problems give versions as v:N, the shape every
//! other answer uses and plan takes back. Synthetic data only.

mod common;

use common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::json;

#[test]
fn conflict_problems_give_version_tokens() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let id = a.make_item(
        "task",
        json!({"title":"alpha","status":"todo","priority":2}),
        "k-vt-0001",
    );
    a.ok(
        "apply",
        json!({"ops":[{"op":"update","id":id,"expected_version":"v:1","set":{"priority":3}}],"idempotency_key":"k-vt-0002"}),
    );
    let (sc, err) = a.call(
        "plan",
        json!({"ops":[{"op":"update","id":id,"expected_version":"v:1","set":{"priority":4}}]}),
    );
    assert!(err, "{sc}");
    assert_eq!(sc["error"]["code"], "conflict", "{sc}");
    for p in sc["error"]["problems"].as_array().unwrap() {
        for k in ["have", "expected"] {
            if let Some(v) = p.get(k) {
                assert!(v.as_str().is_some_and(|s| s.starts_with("v:")), "{k}: {sc}");
            }
        }
    }
    assert!(sc["error"]["problems"][0].get("have").is_some(), "{sc}");
}
