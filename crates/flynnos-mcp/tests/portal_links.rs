//! `get` carries each item's permanent Portal address (FT-284): the
//! configured origin plus `/i/<ID>`, never a token; none without an origin.

mod common;

use common::{RecordingDoor, agent, core_of};
use flynnos_items::TestSchema;
use serde_json::json;

fn url_of(core: flynnos_mcp::Core<disc_store_file::MemStore>) -> serde_json::Value {
    let door = RecordingDoor::new(&core, agent("desk"));
    let id = door.make_item("task", json!({"title":"A thing"}), "key-portal-0001");
    let r = door.ok("get", json!({"ids":[id.clone()]}));
    assert_eq!(r["items"][0]["id"], json!(id));
    r["items"][0]["url"].clone()
}

#[test]
fn an_item_carries_its_portal_url() {
    let core = core_of(TestSchema::default()).with_portal_origin("https://portal.example.test/");
    let u = url_of(core);
    let u = u.as_str().unwrap();
    assert!(u.starts_with("https://portal.example.test/i/"), "{u}");
    assert!(!u.contains('?') && !u.contains('#'), "{u}");
}

#[test]
fn an_invalid_origin_gives_no_url() {
    let core = core_of(TestSchema::default()).with_portal_origin("http://portal.example.test");
    assert!(url_of(core).is_null());
}
