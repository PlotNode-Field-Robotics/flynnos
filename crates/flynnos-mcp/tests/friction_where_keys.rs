//! FT-890: a plan's where takes created and updated as find does, and an
//! unknown filter key gets a short answer, never the whole key list.
//! Synthetic data only.

mod common;

use common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::json;

#[test]
fn where_takes_created_and_updated() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    for k in ["k-wk-0001", "k-wk-0002"] {
        a.make_item("task", json!({"title":"alpha","status":"todo"}), k);
    }
    // everything was made after 2000, nothing on that one day
    let p = a.ok(
        "plan",
        json!({"ops":[{"op":"tag","where":{"filter":{"created":{"gte":"2000-01-01"}}},"tags":["x-wk"]}]}),
    );
    assert_eq!(p["counts"]["tag"], 2, "{p}");
    let p = a.ok(
        "plan",
        json!({"ops":[{"op":"tag","where":{"filter":{"updated":{"gte":"2000-01-01"},"title":"alpha"}},"tags":["x-wk"]}]}),
    );
    assert_eq!(p["counts"]["tag"], 2, "{p}");
    // a bad date is refused where it is
    let (sc, err) = a.call(
        "plan",
        json!({"ops":[{"op":"tag","where":{"filter":{"created":{"gte":"not a date"}}},"tags":["x-wk"]}]}),
    );
    assert!(err, "{sc}");
    assert!(
        sc.to_string().contains("/ops/0/where/filter/created"),
        "{sc}"
    );
}

#[test]
fn an_unknown_where_key_is_answered_short() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    a.make_item(
        "task",
        json!({"title":"alpha","status":"todo"}),
        "k-wk-0003",
    );
    let (sc, err) = a.call(
        "plan",
        json!({"ops":[{"op":"tag","where":{"filter":{"zzqqxxww":"x"}},"tags":["x-wk"]}]}),
    );
    assert!(err, "{sc}");
    let fix = sc["error"]["problems"][0]["fix"]
        .as_str()
        .unwrap_or_default();
    assert!(fix.contains("get @kinds"), "{sc}");
    assert!(fix.len() < 400, "{fix}");
}
