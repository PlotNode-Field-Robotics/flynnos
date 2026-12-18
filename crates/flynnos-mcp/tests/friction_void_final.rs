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

fn voided_task(a: &RecordingDoor, key: &str) -> (String, String) {
    let id = a.make_item(
        "task",
        json!({"title":"alpha","status":"todo"}),
        &format!("{key}-1"),
    );
    let p = a.ok(
        "plan",
        json!({"ops":[{"op":"void","id":id,"expected_version":"v:1","reason":"test"}]}),
    );
    let done = a.ok(
        "apply",
        json!({"plan_id":p["plan_id"],"idempotency_key":format!("{key}-2")}),
    );
    let rc = done["data"]["ledger"]["receipt"]
        .as_str()
        .unwrap()
        .to_owned();
    (id, rc)
}

/// FT-1003: the agent that voided an item takes it back within the undo
/// window, by `unvoid` or by `undo` of the void; another agent cannot.
#[test]
fn a_void_is_taken_back_by_its_writer_and_not_by_another_agent() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let b = RecordingDoor::new(&core, agent("b"));
    let (id, rc) = voided_task(&a, "k-uv-a");
    // another agent is refused, naming who may
    let (sc, err) = b.call(
        "plan",
        json!({"ops":[{"op":"unvoid","id":id,"expected_version":"v:2"}]}),
    );
    assert!(err, "{sc}");
    assert_eq!(sc["error"]["code"], "not_permitted", "{sc}");
    assert!(sc["error"].to_string().contains("voided"), "{sc}");
    let (sc, err) = b.call("plan", json!({"ops":[{"op":"undo","receipt":rc}]}));
    assert!(err, "{sc}");
    // the writer unvoids it
    let p = a.ok(
        "plan",
        json!({"ops":[{"op":"unvoid","id":id,"expected_version":"v:2"}]}),
    );
    a.ok(
        "apply",
        json!({"plan_id":p["plan_id"],"idempotency_key":"k-uv-a-3"}),
    );
    let got = a.ok("get", json!({"ids":[id]}));
    assert!(got["items"][0]["voided"].is_null(), "{got}");
    // not voided now: unvoid says so
    let (sc, err) = a.call(
        "plan",
        json!({"ops":[{"op":"unvoid","id":id,"expected_version":"v:3"}]}),
    );
    assert!(err, "{sc}");
    assert!(sc["error"].to_string().contains("not voided"), "{sc}");
    // and undo of a void does the same
    let (id2, rc2) = voided_task(&a, "k-uv-b");
    let p = a.ok("plan", json!({"ops":[{"op":"undo","receipt":rc2}]}));
    a.ok(
        "apply",
        json!({"plan_id":p["plan_id"],"idempotency_key":"k-uv-b-3"}),
    );
    let got = a.ok("get", json!({"ids":[id2]}));
    assert!(got["items"][0]["voided"].is_null(), "{got}");
}
