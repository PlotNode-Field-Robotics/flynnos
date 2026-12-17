//! FT-1003: a void says before it applies that it cannot be undone, and a
//! voided item is named voided, not "undone". Synthetic data only.

mod common;

use common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::json;

#[test]
fn a_void_warns_and_a_voided_item_says_so() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let id = a.make_item(
        "task",
        json!({"title":"alpha","status":"todo"}),
        "k-vf-0001",
    );
    let p = a.ok(
        "plan",
        json!({"ops":[{"op":"void","id":id,"expected_version":"v:1","reason":"test"}]}),
    );
    assert!(
        p["warnings"]
            .as_array()
            .is_some_and(|w| w.iter().any(|w| w["code"] == "void_is_final")),
        "{p}"
    );
    a.ok(
        "apply",
        json!({"plan_id":p["plan_id"],"idempotency_key":"k-vf-0002"}),
    );
    let (sc, err) = a.call(
        "plan",
        json!({"ops":[{"op":"reopen","id":id,"expected_version":"v:2"}]}),
    );
    assert!(err, "{sc}");
    let m = sc["error"]["problems"][0]["message"]
        .as_str()
        .unwrap_or_default();
    assert!(m.contains("is voided"), "{sc}");
    assert!(!m.contains("undone"), "{sc}");
}
