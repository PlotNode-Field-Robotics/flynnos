//! FT-987: a kind's name sent as the op is told the one path that works
//! (op create with that kind), by apply and by plan alike. Synthetic data
//! only.

mod common;

use common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::json;

#[test]
fn a_kind_sent_as_the_op_names_the_create() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let (sc, err) = a.call(
        "apply",
        json!({"ops":[{"op":"task","fields":{"title":"x"}}],"idempotency_key":"k-ko-0001"}),
    );
    assert!(err, "{sc}");
    assert_eq!(sc["error"]["code"], "invalid_argument", "{sc}");
    let p = &sc["error"]["problems"][0];
    assert!(p["message"].as_str().unwrap().contains("op create"), "{sc}");
    assert!(
        p["fix"].as_str().unwrap().contains("\"kind\":\"task\""),
        "{sc}"
    );
    // never "needs plan" pointing at a plan that refuses it as unknown
    assert!(!sc.to_string().contains("unknown op"), "{sc}");
    let (sc, err) = a.call(
        "plan",
        json!({"ops":[{"op":"task","fields":{"title":"x"}}]}),
    );
    assert!(err, "{sc}");
    assert!(!sc.to_string().contains("unknown op"), "{sc}");
    assert!(sc.to_string().contains("\\\"kind\\\":\\\"task\\\""), "{sc}");
}
