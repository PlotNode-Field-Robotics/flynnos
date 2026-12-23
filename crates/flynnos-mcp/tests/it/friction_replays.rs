//! Replays and write-result shapes (MCP friction batch 5: FT-584, FT-593,
//! FT-585, FT-602, FT-597) through the MCP surface, on the test schema.
//! Synthetic data only.

use crate::common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::json;

fn task(d: &RecordingDoor<'_>, title: &str, key: &str) -> String {
    d.make_item(
        "task",
        json!({"title": title, "status": "todo", "priority": 2}),
        key,
    )
}

/// FT-584: a same-key replay answers `created` as the first call did,
/// handle -> id, not id -> version.
#[test]
fn a_replay_keeps_the_handle_map() {
    let core = core_of(rich_schema());
    let d = RecordingDoor::new(&core, agent("a"));
    let p = d.ok(
        "plan",
        json!({"ops":[
            {"op":"create","kind":"task","as":"$a","fields":{"title":"one","status":"todo"}},
            {"op":"create","kind":"task","as":"$b","fields":{"title":"two","status":"todo"}},
            {"op":"link","from":"$a","type":"relates","to":"$b"}
        ]}),
    );
    let args = json!({"plan_id": p["plan_id"], "idempotency_key": "k-rp-0001"});
    let first = d.ok("apply", args.clone());
    let again = d.ok("apply", args);
    assert_eq!(again["mws"]["replayed"], true, "{again}");
    let created = &first["data"]["created"];
    assert!(created["$a"].is_string(), "{first}");
    assert_eq!(again["data"]["created"], *created, "{again}");
    assert_eq!(
        again["data"]["created_ids"], first["data"]["created_ids"],
        "{again}"
    );
    // a create with no handle answers no empty map
    let p = d.ok(
        "plan",
        json!({"ops":[{"op":"create","kind":"task","fields":{"title":"three","status":"todo"}}]}),
    );
    let r = d.ok(
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "k-rp-0002"}),
    );
    assert!(r["data"].get("created").is_none(), "{r}");
    assert_eq!(r["data"]["created_ids"].as_array().unwrap().len(), 1);
}

/// FT-593: a same-key replay of one comment gives its id and item back,
/// and no claim fields.
#[test]
fn a_comment_replay_names_the_comment_and_its_item() {
    let core = core_of(rich_schema());
    let d = RecordingDoor::new(&core, agent("a"));
    let id = task(&d, "talked about", "k-rp-0101");
    let args = json!({"id": id, "body": "a note", "idempotency_key": "k-rp-0102"});
    let first = d.ok("comment", args.clone());
    let again = d.ok("comment", args);
    assert_eq!(again["mws"]["replayed"], true, "{again}");
    assert_eq!(again["mws"]["object"], first["mws"]["object"], "{again}");
    assert_eq!(again["mws"]["object"]["type"], "comment");
    assert_eq!(again["mws"]["read_with"]["arguments"]["ids"], json!([id]));
    assert!(again["data"].get("claim").is_none(), "{again}");
    assert!(
        !again["data"]["note"]
            .as_str()
            .unwrap()
            .contains("claim token"),
        "{again}"
    );
}

/// FT-585: a reused key's history hint shows what the first use wrote,
/// not the start of the feed.
#[test]
fn a_reused_key_points_at_the_first_use() {
    let core = core_of(rich_schema());
    let d = RecordingDoor::new(&core, agent("a"));
    // some history first, so the start of the feed is not the answer
    task(&d, "older", "k-rp-0201");
    task(&d, "older too", "k-rp-0202");
    let id = task(&d, "the first use", "k-rp-0203");
    let p = d.ok(
        "plan",
        json!({"ops":[{"op":"create","kind":"task","fields":{"title":"other","status":"todo"}}]}),
    );
    let (sc, err) = d.call(
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "k-rp-0203"}),
    );
    assert!(err, "{sc}");
    assert_eq!(sc["error"]["code"], "idempotency_key_reused");
    let next = sc["error"]["legal_next"].as_array().unwrap();
    let hist = next.iter().find(|n| n["tool"] == "history").unwrap();
    let since = hist["args"]["since"].as_str().expect("a since marker");
    assert_ne!(since, "m:0", "{sc}");
    assert!(hist["args"]["limit"].as_u64().unwrap() >= 1);
    // following it shows the first use's item
    let h = d.ok("history", hist["args"].clone());
    assert_eq!(h["entries"][0]["id"], json!(id), "{h}");
    let get = next.iter().find(|n| n["tool"] == "get").unwrap();
    assert_eq!(get["args"]["ids"], json!([id]));
}

/// FT-602: a link that wrote says so: the LK id, the ends to read, and
/// `/links` changed.
#[test]
fn a_link_apply_names_the_link_and_its_ends() {
    let core = core_of(rich_schema());
    let d = RecordingDoor::new(&core, agent("a"));
    let a = task(&d, "from end", "k-rp-0301");
    let b = task(&d, "to end", "k-rp-0302");
    let p = d.ok(
        "plan",
        json!({"ops":[{"op":"link","from":a,"type":"blocks","to":b}]}),
    );
    let r = core.call(
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "k-rp-0303"})
            .as_object()
            .cloned(),
        &d.who,
    );
    assert_ne!(r.is_error, Some(true));
    let sc = r.structured_content.clone().unwrap();
    let lk = sc["data"]["links"][0].as_str().expect("a link id");
    assert!(lk.starts_with("LK-"), "{sc}");
    assert_eq!(sc["mws"]["object"], json!({"type":"link","id":lk}));
    assert_eq!(sc["mws"]["changed"], json!(["/links"]));
    assert_eq!(
        sc["mws"]["read_with"]["arguments"]["ids"],
        json!([a, b]),
        "{sc}"
    );
    let text = r.content[0]
        .as_text()
        .map(|t| t.text.clone())
        .unwrap_or_default();
    assert!(
        text.contains(&format!("linked {a} -> {b} ({lk})")),
        "{text}"
    );
}

/// FT-597: a batch where every op is a no-op says `no_change`, offers no
/// undo and never a read of no ids.
#[test]
fn a_no_op_tag_says_no_change() {
    let core = core_of(rich_schema());
    let d = RecordingDoor::new(&core, agent("a"));
    let id = task(&d, "tagged", "k-rp-0401");
    d.ok(
        "apply",
        json!({"ops":[{"op":"tag","id":id,"tags":["x"]}],"idempotency_key":"k-rp-0402"}),
    );
    let r = d.ok(
        "apply",
        json!({"ops":[{"op":"tag","id":id,"tags":["x"]}],"idempotency_key":"k-rp-0403"}),
    );
    assert_eq!(r["mws"]["outcome"], "no_change", "{r}");
    assert!(r["data"].get("undo").is_none(), "{r}");
    // nothing was written, so there is nothing to read
    assert!(r["mws"].get("read_with").is_none(), "{r}");
    // nothing was committed: no ledger rows, no receipt (FT-597)
    assert!(r["data"].get("ledger").is_none(), "{r}");
    assert!(r["data"].get("receipt").is_none(), "{r}");
}

/// FT-597: an untag of a tag the item does not carry, through a plan,
/// commits nothing either, and the history gains no batch.
#[test]
fn a_no_op_untag_plan_commits_nothing() {
    let core = core_of(rich_schema());
    let d = RecordingDoor::new(&core, agent("a"));
    let id = task(&d, "untagged", "k-rp-0701");
    let rc = |r: &serde_json::Value| {
        r["data"]["ledger"]["receipt"]
            .as_str()
            .and_then(|s| s.strip_prefix("rc-"))
            .and_then(|n| n.parse::<u64>().ok())
            .unwrap_or_else(|| panic!("no receipt: {r}"))
    };
    let first = d.ok(
        "apply",
        json!({"ops":[{"op":"tag","id":id,"tags":["one"]}],"idempotency_key":"k-rp-0703"}),
    );
    let p = d.ok(
        "plan",
        json!({"ops":[{"op":"untag","id":id,"tags":["absent"]}]}),
    );
    let args = json!({"plan_id": p["plan_id"], "idempotency_key": "k-rp-0702"});
    let r = d.ok("apply", args.clone());
    assert_eq!(r["mws"]["outcome"], "no_change", "{r}");
    assert!(r["data"].get("receipt").is_none(), "{r}");
    assert!(r["data"].get("undo").is_none(), "{r}");
    // the same key again answers no_change, with no receipt
    let again = d.ok("apply", args);
    assert_eq!(again["mws"]["replayed"], true, "{again}");
    assert_eq!(again["mws"]["outcome"], "no_change", "{again}");
    assert!(again["data"].get("receipt").is_none(), "{again}");
    // no batch was written: the next real write takes the next receipt
    let next = d.ok(
        "apply",
        json!({"ops":[{"op":"tag","id":id,"tags":["two"]}],"idempotency_key":"k-rp-0704"}),
    );
    assert_eq!(rc(&next), rc(&first) + 1, "{next}");
}

/// FT-597 with a replay: the same key answers `no_change` again.
#[test]
fn a_no_change_replay_still_says_no_change() {
    let core = core_of(rich_schema());
    let d = RecordingDoor::new(&core, agent("a"));
    let id = task(&d, "tagged", "k-rp-0501");
    d.ok(
        "apply",
        json!({"ops":[{"op":"tag","id":id,"tags":["x"]}],"idempotency_key":"k-rp-0502"}),
    );
    let args = json!({"ops":[{"op":"tag","id":id,"tags":["x"]}],"idempotency_key":"k-rp-0503"});
    let first = d.ok("apply", args.clone());
    let again = d.ok("apply", args);
    assert_eq!(first["mws"]["outcome"], "no_change", "{first}");
    assert_eq!(again["mws"]["replayed"], true, "{again}");
    assert_eq!(again["mws"]["outcome"], "no_change", "{again}");
    assert!(again["mws"].get("read_with").is_none(), "{again}");
    assert!(again["data"].get("links").is_none(), "{again}");
}

/// FT-602 with a replay: the same key answers the link, its ends and
/// `/links` as the first call did.
#[test]
fn a_link_replay_names_the_link_and_its_ends() {
    let core = core_of(rich_schema());
    let d = RecordingDoor::new(&core, agent("a"));
    let a = task(&d, "from end", "k-rp-0601");
    let b = task(&d, "to end", "k-rp-0602");
    let p = d.ok(
        "plan",
        json!({"ops":[{"op":"link","from":a,"type":"blocks","to":b}]}),
    );
    let args = json!({"plan_id": p["plan_id"], "idempotency_key": "k-rp-0603"});
    let first = d.ok("apply", args.clone());
    let again = d.ok("apply", args);
    assert_eq!(again["mws"]["replayed"], true, "{again}");
    assert_eq!(again["mws"]["outcome"], "applied", "{again}");
    for k in ["object", "changed", "read_with"] {
        assert_eq!(again["mws"][k], first["mws"][k], "{k}: {again}");
    }
    assert_eq!(again["data"]["links"], first["data"]["links"], "{again}");
    assert_eq!(again["mws"]["read_with"]["arguments"]["ids"], json!([a, b]));
}

/// FT-584: a journal entry with no stored handles (a plan that named none,
/// as every entry written before this change) replays `created_ids` and
/// no `created` map.
#[test]
fn a_replay_without_stored_handles_gives_ids_only() {
    let core = core_of(rich_schema());
    let d = RecordingDoor::new(&core, agent("a"));
    let p = d.ok(
        "plan",
        json!({"ops":[
            {"op":"create","kind":"task","fields":{"title":"one","status":"todo"}},
            {"op":"create","kind":"task","fields":{"title":"two","status":"todo"}}
        ]}),
    );
    let args = json!({"plan_id": p["plan_id"], "idempotency_key": "k-rp-0701"});
    let first = d.ok("apply", args.clone());
    let again = d.ok("apply", args);
    assert_eq!(again["mws"]["replayed"], true, "{again}");
    assert!(again["data"].get("created").is_none(), "{again}");
    assert_eq!(
        again["data"]["created_ids"], first["data"]["created_ids"],
        "{again}"
    );
    assert_eq!(again["data"]["created_ids"].as_array().unwrap().len(), 2);
}

/// FT-1666: a conflict that says "look at fresh_plan" carries it, in the
/// structured content and in the text, also when no item the plan read moved.
#[test]
fn a_conflict_that_names_a_fresh_plan_carries_it() {
    let core = core_of(rich_schema());
    let d = RecordingDoor::new(&core, agent("a"));
    let id = task(&d, "tagged twice", "k-rp-0801");
    d.ok(
        "apply",
        json!({"ops":[{"op":"tag","id":id,"tags":["one"]}],"idempotency_key":"k-rp-0802"}),
    );
    // the preview says the first tag op changes nothing
    let p = d.ok(
        "plan",
        json!({"ops":[{"op":"tag","id":id,"tags":["one"]},{"op":"tag","id":id,"tags":["two"]}]}),
    );
    d.ok(
        "apply",
        json!({"ops":[{"op":"untag","id":id,"tags":["one"]}],"idempotency_key":"k-rp-0803"}),
    );
    // now it would put the tag back, which the preview did not show
    let (r, failed) = d.call(
        "apply",
        json!({"plan_id":p["plan_id"],"idempotency_key":"k-rp-0804"}),
    );
    assert!(failed, "{r}");
    assert_eq!(r["error"]["code"], "conflict", "{r}");
    assert!(r["fresh_plan"]["preview"].is_array(), "{r}");
}
