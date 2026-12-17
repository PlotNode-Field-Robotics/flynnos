//! FT-971: an unlink by its ends names the LK it removes, and the same LK
//! twice in one plan is one unlink with a warning, not a conflict.
//! Synthetic data only.

mod common;

use common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::json;

#[test]
fn unlinks_name_their_link_and_a_repeat_is_one() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let x = a.make_item("task", json!({"title":"one","status":"todo"}), "k-lu-0001");
    let y = a.make_item("task", json!({"title":"two","status":"todo"}), "k-lu-0002");
    let lp = a.ok(
        "plan",
        json!({"ops":[{"op":"link","from":x,"type":"blocks","to":y}]}),
    );
    a.ok(
        "apply",
        json!({"plan_id":lp["plan_id"],"idempotency_key":"k-lu-0003"}),
    );
    // by its ends: the preview names the record
    let p = a.ok(
        "plan",
        json!({"ops":[{"op":"unlink","id":x,"type":"blocks","to":y}],"preview":"full"}),
    );
    let row = p["preview"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["op"] == "unlink")
        .cloned()
        .unwrap();
    let lk = row["link"]
        .as_str()
        .unwrap_or_else(|| panic!("{p}"))
        .to_owned();
    assert!(lk.starts_with("LK-"), "{p}");
    // the same LK twice: planned once, with a warning
    let p = a.ok(
        "plan",
        json!({"ops":[{"op":"unlink","link":lk},{"op":"unlink","link":lk}],"preview":"full"}),
    );
    let text = p.to_string();
    assert!(text.contains("duplicate_op"), "{p}");
    let rows = p["preview"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["op"] == "unlink")
        .count();
    assert_eq!(rows, 1, "{p}");
}
