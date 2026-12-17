//! FT-946: one guarded close or reopen of one item goes through apply
//! without a plan, as one update does; the undo hint says it is planned.
//! Synthetic data only.

mod common;

use common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::json;

fn v_of(d: &RecordingDoor<'_>, id: &str) -> String {
    d.ok("get", json!({"ids":[id]}))["items"][0]["v"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[test]
fn one_close_and_one_reopen_apply_inline() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let id = a.make_item(
        "task",
        json!({"title":"alpha","status":"todo","priority":2}),
        "k-ic-0001",
    );
    let v = v_of(&a, &id);
    let done = a.ok(
        "apply",
        json!({"ops":[{"op":"close","id":id,"expected_version":v}],"idempotency_key":"k-ic-0002"}),
    );
    assert_eq!(done["mws"]["outcome"], "applied", "{done}");
    assert_eq!(
        a.ok("get", json!({"ids":[id],"view":"full"}))["items"][0]["state"],
        "closed"
    );
    // the undo hint names the tool that takes it
    if let Some(u) = done["data"].get("undo") {
        assert_eq!(u["tool"], "plan", "{done}");
    }
    let v = v_of(&a, &id);
    a.ok(
        "apply",
        json!({"ops":[{"op":"reopen","id":id,"expected_version":v,"note":"back for a second pass"}],"idempotency_key":"k-ic-0003"}),
    );
    assert_eq!(
        a.ok("get", json!({"ids":[id],"view":"full"}))["items"][0]["state"],
        "open"
    );
    // a stale version is refused as an inline update's is
    let (sc, err) = a.call(
        "apply",
        json!({"ops":[{"op":"close","id":id,"expected_version":"v:1"}],"idempotency_key":"k-ic-0004"}),
    );
    assert!(err, "{sc}");
    assert_eq!(sc["error"]["code"], "conflict", "{sc}");
    // no version: still plan first
    let (sc, err) = a.call(
        "apply",
        json!({"ops":[{"op":"close","id":id}],"idempotency_key":"k-ic-0005"}),
    );
    assert!(err, "{sc}");
    assert_eq!(sc["error"]["code"], "not_supported", "{sc}");
}
