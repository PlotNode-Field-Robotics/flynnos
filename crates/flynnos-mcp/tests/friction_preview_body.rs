//! FT-894: a create preview does not echo a long body back; it says how
//! long it is. A short body still shows. Synthetic data only.

mod common;

use common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::json;

#[test]
fn a_long_body_is_counted_not_echoed() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let long = "word ".repeat(100);
    let p = a.ok(
        "plan",
        json!({"ops":[
            {"op":"create","kind":"task","fields":{"title":"long one","status":"todo","description":long}},
            {"op":"create","kind":"task","fields":{"title":"short one","status":"todo","description":"brief"}}
        ]}),
    );
    let rows = p["preview"].as_array().expect("preview");
    assert!(rows[0]["fields"].get("description").is_none(), "{p}");
    assert_eq!(rows[0]["chars"]["description"], 500, "{p}");
    assert_eq!(rows[1]["fields"]["description"], "brief", "{p}");
    // the body itself is written in full
    let r = a.ok(
        "apply",
        json!({"plan_id":p["plan_id"],"idempotency_key":"k-pb-0001"}),
    );
    let id = r["mws"]["items"][0]["id"].as_str().unwrap().to_owned();
    let g = a.ok("get", json!({"ids":[id],"view":"full"}));
    assert_eq!(
        g["items"][0]["fields"]["description"]
            .as_str()
            .unwrap()
            .len(),
        500,
        "{g}"
    );
}
