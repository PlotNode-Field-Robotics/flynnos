//! FT-946: one guarded close or reopen of one item goes through apply
//! without a plan, as one update does; the undo hint says it is planned.
//! Synthetic data only.

use crate::common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::json;

fn v_of(d: &RecordingDoor<'_>, id: &str) -> String {
    d.ok("get", json!({"ids":[id]}))["items"][0]["v"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[test]
fn one_close_and_one_reopen_apply_inline() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let id = a.make_item(
        "task",
        json!({"title":"alpha","status":"todo","priority":2}),
        "k-ic-0001",
    );
    let v = v_of(&a, &id);
    let done = a.ok(
        "apply",
        json!({"ops":[{"op":"close","id":id,"expected_version":v}],"idempotency_key":"k-ic-0002"}),
    );
    assert_eq!(done["mws"]["outcome"], "applied", "{done}");
    assert_eq!(
        a.ok("get", json!({"ids":[id],"view":"full"}))["items"][0]["state"],
        "closed"
    );
    // the undo hint names the tool that takes it
    if let Some(u) = done["data"].get("undo") {
        assert_eq!(u["tool"], "plan", "{done}");
    }
    let v = v_of(&a, &id);
    a.ok(
        "apply",
        json!({"ops":[{"op":"reopen","id":id,"expected_version":v,"note":"back for a second pass"}],"idempotency_key":"k-ic-0003"}),
    );
    assert_eq!(
        a.ok("get", json!({"ids":[id],"view":"full"}))["items"][0]["state"],
        "open"
    );
    // a stale version is refused as an inline update's is
    let (sc, err) = a.call(
        "apply",
        json!({"ops":[{"op":"close","id":id,"expected_version":"v:1"}],"idempotency_key":"k-ic-0004"}),
    );
    assert!(err, "{sc}");
    assert_eq!(sc["error"]["code"], "conflict", "{sc}");
    // no version: still plan first
    let (sc, err) = a.call(
        "apply",
        json!({"ops":[{"op":"close","id":id}],"idempotency_key":"k-ic-0005"}),
    );
    assert!(err, "{sc}");
    assert_eq!(sc["error"]["code"], "not_supported", "{sc}");
}

/// FT-336: ids named without a state say which closed ones were left out,
/// and `resolution` shows how a closed item ended.
#[test]
fn closed_ids_are_named_and_resolution_is_a_field() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let id = a.make_item("task", json!({"title":"one","status":"todo"}), "k-fl-0101");
    a.ok(
        "apply",
        json!({"ops":[{"op":"close","id":id,"expected_version":"v:1","resolution":"done"}],"idempotency_key":"k-fl-0102"}),
    );
    let r = a.ok("find", json!({"queries":[{"filter":{"id":{"in":[id]}}}]}));
    assert_eq!(
        r["results"][0]["closed_left_out"]["ids"][0],
        json!(id),
        "{r}"
    );
    let r = a.ok(
        "find",
        json!({"queries":[{"filter":{"id":{"in":[id]}},"state":"any","fields":["resolution"]}]}),
    );
    assert_eq!(r["results"][0]["rows"][0]["resolution"], "done", "{r}");
    assert!(r["results"][0].get("warnings").is_none(), "{r}");
}

/// FT-336: `closed_left_out` names only what `state: any` would show, and
/// `resolution` is left out when there is none.
#[test]
fn closed_left_out_is_true_and_resolution_is_left_out_when_there_is_none() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let id = a.make_item("task", json!({"title":"one","status":"todo"}), "k-fl-0201");
    let find = |q: serde_json::Value| a.ok("find", json!({"queries":[q]}))["results"][0].clone();
    // open: no resolution, and nothing left out
    let r = find(json!({"filter":{"id":{"in":[id]}},"fields":["resolution"]}));
    assert!(r["rows"][0].get("resolution").is_none(), "{r}");
    assert!(r.get("closed_left_out").is_none(), "{r}");
    a.ok(
        "apply",
        json!({"ops":[{"op":"close","id":id,"expected_version":"v:1"}],"idempotency_key":"k-fl-0202"}),
    );
    // closed with no resolution
    let r = find(json!({"filter":{"id":{"in":[id]}},"state":"any","fields":["resolution"]}));
    assert!(r["rows"][0].get("resolution").is_none(), "{r}");
    // another kind: state any would not return it, so it is not named
    let r = find(json!({"filter":{"id":{"in":[id]}},"kinds":["epic"]}));
    assert!(r.get("closed_left_out").is_none(), "{r}");
    let r = find(json!({"filter":{"id":{"in":[id]}},"kinds":["task"]}));
    assert_eq!(r["closed_left_out"]["count"], 1, "{r}");
    let r = find(json!({"filter":{"id":{"in":[id]}},"text":"nowhere"}));
    assert!(r.get("closed_left_out").is_none(), "{r}");
}
