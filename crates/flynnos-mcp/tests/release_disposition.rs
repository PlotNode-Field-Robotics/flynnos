//! FT-1129 (Bosun): a release says how the holder leaves the work.
//! Synthetic data only.

mod common;

use common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::{Value, json};

fn claimed(a: &RecordingDoor, n: u32) -> (Value, Value) {
    let id = a.make_item(
        "task",
        json!({"title":"alpha","status":"todo","priority":2}),
        &format!("k-rd-make-{n}"),
    );
    let c = a.ok(
        "claim",
        json!({"ids":[id],"ttl_s":60,"idempotency_key":format!("k-rd-claim-{n}")}),
    );
    (json!(id), c)
}

#[test]
fn a_disposition_is_written_in_front_of_the_reason() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let (id, c) = claimed(&a, 1);
    let rel = |extra: Value, k: &str| {
        let mut args =
            json!({"claim":c["data"]["claim"],"token":c["data"]["token"],"idempotency_key":k});
        for (key, v) in extra.as_object().unwrap() {
            args[key] = v.clone();
        }
        a.call("release", args)
    };
    // not one of the four
    let (sc, err) = rel(json!({"disposition":"parked"}), "k-rd-0001");
    assert!(err, "{sc}");
    assert_eq!(sc["error"]["code"], "invalid_argument", "{sc}");
    // waiting needs a wake note
    let (sc, err) = rel(
        json!({"disposition":"waiting","reason":"CI is slow"}),
        "k-rd-0002",
    );
    assert!(err, "{sc}");
    assert_eq!(sc["error"]["code"], "invalid_argument", "{sc}");
    // blocked and yielded need a reason; waiting needs one too
    for (d, k) in [
        ("blocked", "k-rd-0003"),
        ("yielded", "k-rd-0004"),
        ("waiting", "k-rd-0005"),
    ] {
        let (sc, err) = rel(json!({"disposition":d}), k);
        assert!(err, "{d}: {sc}");
    }
    // nothing was released by any refusal
    let h = a.ok("history", json!({"id":id}));
    assert_eq!(h["entries"][0]["op"], "claim", "{h}");
    // a wake note passes and shows in the history
    let r = "WAKE: PR 7 green -> merge it";
    let (sc, err) = rel(json!({"disposition":"waiting","reason":r}), "k-rd-0006");
    assert!(!err, "{sc}");
    let h = a.ok("history", json!({"id":id}));
    assert_eq!(h["entries"][0]["op"], "release", "{h}");
    assert_eq!(
        h["entries"][0]["reasons"],
        json!([format!("[waiting] {r}")]),
        "{h}"
    );
}

#[test]
fn done_needs_no_reason() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let (id, c) = claimed(&a, 2);
    a.ok(
        "release",
        json!({"claim":c["data"]["claim"],"token":c["data"]["token"],"disposition":"done","idempotency_key":"k-rd-0010"}),
    );
    let h = a.ok("history", json!({"id":id}));
    assert_eq!(h["entries"][0]["reasons"], json!(["[done]"]), "{h}");
}

#[test]
fn a_release_without_a_disposition_is_refused_and_lists_the_four() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let (id, c) = claimed(&a, 3);
    let one = json!({"claim":c["data"]["claim"],"token":c["data"]["token"],"reason":"done","idempotency_key":"k-rd-0011"});
    let many = json!({"claims":[{"claim":c["data"]["claim"],"token":c["data"]["token"]}],"idempotency_key":"k-rd-0012"});
    for args in [one, many] {
        let (sc, err) = a.call("release", args);
        assert!(err, "{sc}");
        assert_eq!(sc["error"]["code"], "invalid_argument", "{sc}");
        let next = sc["error"]["legal_next"].as_array().unwrap();
        let named: Vec<&str> = next
            .iter()
            .map(|n| n["args"]["disposition"].as_str().unwrap())
            .collect();
        assert_eq!(named, ["done", "waiting", "blocked", "yielded"], "{sc}");
    }
    // nothing was released by the refusals
    let h = a.ok("history", json!({"id":id}));
    assert_eq!(h["entries"][0]["op"], "claim", "{h}");
}

#[test]
fn a_recorded_disposition_shows_in_the_history_and_the_brief() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let (id, c) = claimed(&a, 4);
    a.ok(
        "release",
        json!({"claim":c["data"]["claim"],"token":c["data"]["token"],"disposition":"blocked","reason":"waiting for the schema review","idempotency_key":"k-rd-0013"}),
    );
    let h = a.ok("history", json!({"id":id}));
    assert_eq!(
        h["entries"][0]["reasons"],
        json!(["[blocked] waiting for the schema review"]),
        "{h}"
    );
    let b = a.ok("brief", json!({}));
    let row = b["you"]
        .as_array()
        .and_then(|y| y.iter().find(|r| r["type"] == "released"))
        .cloned()
        .unwrap_or_else(|| panic!("no released row: {b}"));
    assert_eq!(row["disposition"], "blocked", "{row}");
    assert_eq!(row["reason"], "waiting for the schema review", "{row}");
}

/// FT-1129: the spec every door advertises (the remote connector and the
/// local stdio server list the same catalog) carries `disposition`, so a
/// strict client can send it and no agent is left unable to release.
#[test]
fn the_advertised_release_spec_has_disposition() {
    let def = flynnos_mcp::tools::catalog()
        .into_iter()
        .find(|t| t.name == "release")
        .expect("release is in the catalog");
    let tool = def.to_tool();
    let schema = serde_json::Value::Object((*tool.input_schema).clone());
    let d = &schema["properties"]["disposition"];
    assert_eq!(
        d["enum"],
        serde_json::json!(["done", "waiting", "blocked", "yielded"]),
        "{schema}"
    );
    // FT-1205: the advertised values are the ones the server accepts.
    assert_eq!(
        d["enum"],
        serde_json::json!(flynnos_mcp::writes::RELEASE_DISPOSITIONS),
        "{schema}"
    );
    let req = schema["required"].as_array().expect("required list");
    assert!(req.iter().any(|r| r == "disposition"), "{schema}");
    assert!(
        def.description.contains("disposition"),
        "{}",
        def.description
    );
}
