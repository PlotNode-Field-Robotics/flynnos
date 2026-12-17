//! The shared test helpers themselves (FT-363, FT-402): a capture, an item
//! maker, a Ref field and a recording door.

mod common;

use common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::json;

#[test]
fn capture_and_make_item_return_ids_and_the_door_records_every_call() {
    let core = core_of(rich_schema());
    let door = RecordingDoor::new(&core, agent("helper"));
    let a = door.capture("first thought", "key-cap-0001");
    let b = door.make_item("task", json!({"title":"second"}), "key-mk-0001");
    assert_eq!(a, "FT-1");
    assert_eq!(b, "FT-2");
    // capture is one apply; make_item is a plan then an apply
    assert_eq!(door.tools(), ["apply", "plan", "apply"]);
    assert!(door.calls().iter().all(|c| !c.is_error));
    assert_eq!(door.calls()[0].args["ops"][0]["op"], "capture");
}

/// FT-413: the capture helper can name the text field.
#[test]
fn capture_with_sends_the_named_field() {
    let core = core_of(rich_schema());
    let door = RecordingDoor::new(&core, agent("helper"));
    assert_eq!(door.capture_with("title", "named", "key-cap-0004"), "FT-1");
    assert_eq!(door.calls()[0].args["ops"][0]["title"], "named");
}

#[test]
#[should_panic(expected = "apply failed")]
fn capture_with_a_field_the_schema_lacks_fails() {
    let core = core_of(rich_schema());
    let door = RecordingDoor::new(&core, agent("helper"));
    door.capture_with("subject", "wrong field", "key-cap-0005");
}

#[test]
fn the_ref_field_takes_an_item_id_and_refuses_a_bad_one() {
    let core = core_of(rich_schema());
    let door = RecordingDoor::new(&core, agent("helper"));
    let a = door.capture("target", "key-cap-0002");
    let b = door.make_item(
        "task",
        json!({"title":"points at it","related":a}),
        "key-mk-0002",
    );
    let got = door.ok("get", json!({"ids":[b],"view":"full"}));
    assert_eq!(got["items"][0]["fields"]["related"], json!(a));
    let (res, err) = door.call(
        "plan",
        json!({"ops":[{"op":"create","kind":"task","fields":{"title":"bad","related":"nope"}}]}),
    );
    assert!(err, "{res}");
}

#[test]
fn a_plain_schema_still_has_no_capture() {
    let core = core_of(flynnos_items::TestSchema::default());
    let door = RecordingDoor::new(&core, agent("helper"));
    let (res, err) = door.call(
        "apply",
        json!({"ops":[{"op":"capture","title":"x"}],"idempotency_key":"key-cap-0003"}),
    );
    assert!(err, "{res}");
}

/// FT-399: the dev binary is gated by a feature; without `required-features`
/// a bare `cargo run --bin tool-budget` fails with an error that does not say
/// why. With it, cargo prints the feature hint.
#[test]
fn tool_budget_bin_declares_its_required_feature() {
    let toml = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml")).unwrap();
    let at = toml
        .find("name = \"tool-budget\"")
        .expect("tool-budget bin");
    let block = &toml[at..toml[at..].find("\n\n").map_or(toml.len(), |n| at + n)];
    assert!(
        block.contains("required-features = [\"dev-tools\"]"),
        "{block}"
    );
}
