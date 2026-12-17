//! FT-894: a plan voiding several items says the void note once, not on
//! every row. Synthetic data only.

mod common;

use common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::json;

#[test]
fn the_void_note_is_said_once() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let x = a.make_item("task", json!({"title":"one","status":"todo"}), "k-vn-0001");
    let y = a.make_item("task", json!({"title":"two","status":"todo"}), "k-vn-0002");
    let p = a.ok(
        "plan",
        json!({"ops":[
            {"op":"void","id":x,"expected_version":"v:1","reason":"test"},
            {"op":"void","id":y,"expected_version":"v:1","reason":"test"}
        ],"preview":"full"}),
    );
    let notes = p["preview"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| {
            r.get("note")
                .is_some_and(|n| n.as_str().is_some_and(|s| s.starts_with("hidden")))
        })
        .count();
    assert_eq!(notes, 1, "{p}");
}
