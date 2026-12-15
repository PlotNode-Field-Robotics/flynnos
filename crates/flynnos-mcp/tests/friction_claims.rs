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

/// FT-468: a write that sends the claim generation as expected_version is
/// told so, and pointed at the item's own version.
#[test]
fn a_generation_sent_as_a_version_is_named_in_the_conflict() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let id = item_at_v3(&a, "k-fc-0101");
    let c1 = a.ok(
        "claim",
        json!({"ids":[id],"ttl_s":60,"idempotency_key":"k-fc-0102"}),
    );
    a.ok(
        "release",
        json!({"claim":c1["data"]["claim"],"token":c1["data"]["token"],"idempotency_key":"k-fc-0103"}),
    );
    let c2 = a.ok(
        "claim",
        json!({"ids":[id],"ttl_s":60,"idempotency_key":"k-fc-0104"}),
    );
    assert_eq!(c2["data"]["generations"][&id], 2);
    // the mix-up: generation 2 sent as v:2 while the item is at v:3
    let (sc, err) = a.call(
        "plan",
        json!({"ops":[{"op":"update","id":id,"expected_version":"v:2","set":{"priority":1}}],
            "claim":{"id":c2["data"]["claim"],"token":c2["data"]["token"]}}),
    );
    assert!(err, "{sc}");
    assert_eq!(sc["error"]["code"], "conflict");
    let hint = sc["error"]["conflicts"][0]["hint"].as_str().unwrap_or("");
    assert!(hint.contains("claim generation"), "{sc}");
    assert!(hint.contains("v:3"), "{sc}");
    let next = &sc["error"]["legal_next"][0];
    assert_eq!(next["tool"], "plan", "{sc}");
    assert!(next["why"].as_str().unwrap().contains("v:3"), "{sc}");
    // an ordinary stale version (not the generation) gets no such hint
    let (sc, _) = a.call(
        "plan",
        json!({"ops":[{"op":"update","id":id,"expected_version":"v:1","set":{"priority":1}}],
            "claim":{"id":c2["data"]["claim"],"token":c2["data"]["token"]}}),
    );
    assert_eq!(sc["error"]["code"], "conflict");
    assert!(sc["error"]["conflicts"][0].get("hint").is_none(), "{sc}");
}

/// FT-595: an inline apply to a claimed item says when the lock ends in the
/// home zone and in seconds, as plan does, not in epoch milliseconds.
#[test]
fn an_inline_apply_lock_says_t_local_and_seconds_left() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let b = RecordingDoor::new(&core, agent("b"));
    let id = item_at_v3(&a, "k-fc-0201");
    a.ok(
        "claim",
        json!({"ids":[id],"ttl_s":600,"idempotency_key":"k-fc-0202"}),
    );
    let op = json!([{"op":"update","id":id,"expected_version":"v:3","set":{"priority":1}}]);
    let (pl, err) = b.call("plan", json!({"ops":op}));
    assert!(err);
    let (ap, err) = b.call("apply", json!({"ops":op,"idempotency_key":"k-fc-0203"}));
    assert!(err, "{ap}");
    assert_eq!(ap["error"]["code"], "locked", "{ap}");
    let p = &ap["error"]["problems"][0];
    assert!(p["t_local"].is_string(), "{ap}");
    assert_eq!(p["seconds_left"], 600, "{ap}");
    let m = p["message"].as_str().unwrap();
    assert!(!m.contains(" ms "), "{m}");
    assert!(m.contains("600 s left"), "{m}");
    // the same words as plan
    assert_eq!(pl["error"]["problems"][0]["message"], p["message"]);
}
