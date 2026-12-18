//! FT-1073: a note on a close of an item made in the same plan is refused
//! at the note, saying note; a ticket going doing while open work blocks it
//! gets a warning naming the blocker. Synthetic data only.

mod common;

use common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::json;

#[test]
fn close_note_on_a_handle_names_the_note() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let (sc, err) = a.call(
        "plan",
        json!({"ops":[
            {"op":"create","kind":"task","as":"$t","fields":{"title":"done thing","status":"todo"}},
            {"op":"close","id":"$t","note":"done in test"}
        ]}),
    );
    assert!(err, "{sc}");
    let p = &sc["error"]["problems"][0];
    assert_eq!(p["path"], "/ops/1/note", "{sc}");
    assert!(p["message"].as_str().unwrap().contains("note"), "{sc}");
    assert!(!sc.to_string().contains("a comment goes on"), "{sc}");
}

#[test]
fn going_doing_while_blocked_warns() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let bug = a.make_item(
        "task",
        json!({"title":"the blocker","status":"todo"}),
        "k-ht-0001",
    );
    let t = a.make_item(
        "task",
        json!({"title":"the work","status":"todo"}),
        "k-ht-0002",
    );
    let p = a.ok(
        "plan",
        json!({"ops":[{"op":"link","from":bug,"type":"blocks","to":t}]}),
    );
    a.ok(
        "apply",
        json!({"plan_id":p["plan_id"],"idempotency_key":"k-ht-0003"}),
    );
    let v = a.ok("get", json!({"ids":[t]}))["items"][0]["v"].clone();
    let p = a.ok(
        "plan",
        json!({"ops":[{"op":"update","id":t,"expected_version":v,"set":{"status":"doing"}}]}),
    );
    let w = p["warnings"].to_string();
    assert!(w.contains("still_blocked"), "{p}");
    assert!(w.contains(bug.as_str()), "{p}");
    // closing the blocker in the same plan clears it
    let bv = a.ok("get", json!({"ids":[bug]}))["items"][0]["v"].clone();
    let p = a.ok(
        "plan",
        json!({"ops":[
            {"op":"close","id":bug,"expected_version":bv},
            {"op":"update","id":t,"expected_version":v,"set":{"status":"doing"}}
        ]}),
    );
    assert!(!p["warnings"].to_string().contains("still_blocked"), "{p}");
}

/// FT-1078: the empty-set refusal's example names the item that was sent.
#[test]
fn an_empty_set_refusal_example_names_the_id_sent() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let _first = a.make_item(
        "task",
        json!({"title":"first","status":"todo"}),
        "k-ht-0100",
    );
    let id = a.make_item(
        "task",
        json!({"title":"alpha","status":"todo"}),
        "k-ht-0101",
    );
    assert_ne!(id, "FT-1");
    let (sc, err) = a.call(
        "plan",
        json!({"ops":[{"op":"update","id":id,"expected_version":"v:1","set":{}}]}),
    );
    assert!(err, "{sc}");
    let text = sc["error"].to_string();
    assert!(text.contains(&format!("\\\"id\\\":\\\"{id}\\\"")), "{sc}");
    assert!(!text.contains("\\\"id\\\":\\\"FT-1\\\""), "{sc}");
}
