//! `get` carries each item's permanent Portal address (FT-284): the
//! configured origin plus `/i/<ID>`, never a token; none without an origin.
//! These tests fix the origin on the core, so the owner's environment
//! setting is never read and cannot change the result.

mod common;

use common::{RecordingDoor, agent, core_of};
use flynnos_items::TestSchema;
use serde_json::json;

/// The id and `url` of one item made and read back through `get`.
fn id_and_url(core: flynnos_mcp::Core<disc_store_file::MemStore>) -> (String, serde_json::Value) {
    let door = RecordingDoor::new(&core, agent("desk"));
    let id = door.make_item("task", json!({"title":"A thing"}), "key-portal-0001");
    let r = door.ok("get", json!({"ids":[id.clone()]}));
    assert_eq!(r["items"][0]["id"], json!(id));
    (id, r["items"][0]["url"].clone())
}

#[test]
fn an_item_carries_its_portal_url() {
    let core = core_of(TestSchema::default()).with_portal_origin("https://portal.example.test/");
    let (id, u) = id_and_url(core);
    // exact: the trailing slash is trimmed, no `//i/`, no query, no fragment
    assert_eq!(u, json!(format!("https://portal.example.test/i/{id}")));
}

#[test]
fn every_item_of_a_multi_id_get_carries_its_own_url() {
    let core = core_of(TestSchema::default()).with_portal_origin("https://portal.example.test");
    let door = RecordingDoor::new(&core, agent("desk"));
    let a = door.make_item("task", json!({"title":"First"}), "key-portal-0002");
    let b = door.make_item("task", json!({"title":"Second"}), "key-portal-0003");
    let r = door.ok("get", json!({"ids":[a.clone(), b.clone()]}));
    let items = r["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    for item in items {
        let id = item["id"].as_str().unwrap();
        assert_eq!(
            item["url"],
            json!(format!("https://portal.example.test/i/{id}"))
        );
    }
    assert_ne!(items[0]["url"], items[1]["url"]);
}

#[test]
fn an_invalid_origin_gives_no_url_whatever_the_environment_says() {
    let core = core_of(TestSchema::default()).with_portal_origin("http://portal.example.test");
    assert!(id_and_url(core).1.is_null());
}

#[test]
fn an_empty_origin_gives_no_url() {
    let core = core_of(TestSchema::default()).with_portal_origin("");
    assert!(id_and_url(core).1.is_null());
}
