//! The claim, release and history friction batch (MCP friction batch 2)
//! through the MCP surface, on the test schema. Synthetic data only.

mod common;

use common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::json;

fn v_of(d: &RecordingDoor<'_>, id: &str) -> String {
    d.ok("get", json!({"ids":[id]}))["items"][0]["v"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// One item at v:3: created, then two updates.
fn item_at_v3(d: &RecordingDoor<'_>, key: &str) -> String {
    let id = d.make_item(
        "task",
        json!({"title":"alpha","status":"todo","priority":2}),
        &format!("{key}-mk"),
    );
    for (n, p) in [(1, 3), (2, 4)] {
        let v = v_of(d, &id);
        d.ok(
            "apply",
            json!({"ops":[{"op":"update","id":id,"expected_version":v,"set":{"priority":p}}],
                "idempotency_key":format!("{key}-up{n}")}),
        );
    }
    assert_eq!(v_of(d, &id), "v:3");
    id
}

/// FT-629: a claim's write result shows the item's own version under
/// `version` (the one a later write sends as expected_version), and the
/// claim generation apart, under `generation`.
#[test]
fn a_claim_result_shows_the_item_version_not_the_generation() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let id = item_at_v3(&a, "k-fc-0001");
    let c1 = a.ok(
        "claim",
        json!({"ids":[id],"ttl_s":60,"idempotency_key":"k-fc-0002"}),
    );
    assert_eq!(c1["mws"]["items"][0]["id"], json!(id));
    assert_eq!(c1["mws"]["items"][0]["version"], "v:3", "{c1}");
    assert_eq!(c1["mws"]["items"][0]["generation"], 1, "{c1}");
    assert_eq!(c1["data"]["generations"][&id], 1);
    // a second claim moves the generation on, never the version
    a.ok(
        "release",
        json!({"claim":c1["data"]["claim"],"token":c1["data"]["token"],"idempotency_key":"k-fc-0003"}),
    );
    let c2 = a.ok(
        "claim",
        json!({"ids":[id],"ttl_s":60,"idempotency_key":"k-fc-0004"}),
    );
    assert_eq!(c2["mws"]["items"][0]["version"], "v:3", "{c2}");
    assert_eq!(c2["mws"]["items"][0]["generation"], 2, "{c2}");
    // the version it shows is the one a guarded write takes
    a.ok(
        "apply",
        json!({"ops":[{"op":"update","id":id,"expected_version":c2["mws"]["items"][0]["version"],"set":{"priority":1}}],
            "claim":{"id":c2["data"]["claim"],"token":c2["data"]["token"]},
            "idempotency_key":"k-fc-0005"}),
    );
}
