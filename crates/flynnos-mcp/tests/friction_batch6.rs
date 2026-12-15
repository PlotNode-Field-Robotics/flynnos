//! Get, history and void fixes (MCP friction batch 6) through the MCP
//! surface, on the test schema. Synthetic data only.

mod common;

use common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::{Value, json};

/// Plan `ops`, then apply the plan under `key`; returns the plan.
fn plan_apply(d: &RecordingDoor<'_>, ops: Value, key: &str) -> Value {
    let p = d.ok("plan", json!({ "ops": ops }));
    d.ok(
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": key}),
    );
    p
}

fn v_of(d: &RecordingDoor<'_>, id: &str) -> String {
    d.ok("get", json!({"ids":[id]}))["items"][0]["v"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// An epic FT-1 with tasks FT-2 and FT-3 under it; FT-2 relates to FT-3.
fn seed(d: &RecordingDoor<'_>, key: &str) {
    plan_apply(
        d,
        json!([
            {"op":"create","kind":"epic","as":"$e","fields":{"title":"Shed"}},
            {"op":"create","kind":"task","as":"$a","parent":"$e","fields":{"title":"Roof","status":"todo","description":"d"}},
            {"op":"create","kind":"task","as":"$b","parent":"$e","fields":{"title":"Door","status":"todo","description":"d"}},
            {"op":"link","from":"$a","type":"relates","to":"$b"}
        ]),
        key,
    );
}

fn void(d: &RecordingDoor<'_>, id: &str, key: &str) {
    let v = v_of(d, id);
    plan_apply(d, json!([{"op":"void","id":id,"expected_version":v}]), key);
}

/// FT-606: `@devices` on a box with no device hub is an empty list that
/// says why, not not_found.
#[test]
fn devices_without_a_hub_is_an_empty_list() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let g = a.ok("get", json!({"ids":["@devices"]}));
    let f = &g["items"][0]["fields"];
    assert_eq!(f["count"], 0, "{g}");
    assert_eq!(f["devices"], json!([]), "{g}");
    assert_eq!(f["configured"], false, "{g}");
    assert!(f["why"].as_str().unwrap().contains("[[device]]"), "{g}");
    assert!(g.get("not_found").is_none(), "{g}");
}
