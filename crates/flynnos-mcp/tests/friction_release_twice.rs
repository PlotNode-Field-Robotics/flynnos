//! FT-903: a release of an already released claim is a safe no-op for its
//! holder, not an illegal_state with no way forward. Synthetic data only.

mod common;

use common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::json;

#[test]
fn a_second_release_answers_no_change() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let id = a.make_item(
        "task",
        json!({"title":"alpha","status":"todo","priority":2}),
        "k-rt-0001",
    );
    let c = a.ok(
        "claim",
        json!({"ids":[id],"ttl_s":60,"idempotency_key":"k-rt-0002"}),
    );
    let args = |k: &str| json!({"claim":c["data"]["claim"],"token":c["data"]["token"],"idempotency_key":k});
    a.ok("release", args("k-rt-0003"));
    let again = a.ok("release", args("k-rt-0004"));
    assert_eq!(again["mws"]["outcome"], "no_change", "{again}");
    assert_eq!(again["mws"]["already_released"], true, "{again}");
    // a wrong token is still refused, released or not
    let (sc, err) = a.call(
        "release",
        json!({"claim":c["data"]["claim"],"token":"deadbeef","idempotency_key":"k-rt-0005"}),
    );
    assert!(err, "{sc}");
    assert_eq!(sc["error"]["code"], "not_permitted", "{sc}");
    // another agent learns nothing about it either
    let b = RecordingDoor::new(&core, agent("b"));
    let (sc, err) = b.call(
        "release",
        json!({"claim":c["data"]["claim"],"token":c["data"]["token"],"idempotency_key":"k-rt-0006"}),
    );
    assert!(err, "{sc}");
    assert_ne!(sc["mws"]["outcome"], "no_change", "{sc}");
}
