//! Comments that ride in a write batch (FT-467, FT-561): a comment op beside
//! other ops in a plan or an inline apply, and a close or update with a
//! `note`, are appended in the same ledger batch. Synthetic data only.

mod common;

use common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::{Value, json};

fn v_of(d: &RecordingDoor<'_>, id: &str) -> String {
    d.ok("get", json!({"ids":[id]}))["items"][0]["v"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn item(d: &RecordingDoor<'_>, key: &str) -> String {
    d.make_item("task", json!({"title":"alpha","status":"todo"}), key)
}

fn work(d: &RecordingDoor<'_>, id: &str) -> Value {
    d.ok("get", json!({"ids":[id],"view":"work"}))["items"][0].clone()
}

#[test]
fn a_plan_takes_a_comment_beside_an_update_in_one_batch() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let id = item(&a, "k-bc-0001");
    let v = v_of(&a, &id);
    let p = a.ok(
        "plan",
        json!({"ops":[
            {"op":"update","id":id,"expected_version":v,"set":{"status":"doing"}},
            {"op":"comment","id":id,"body":"started in PR 7"}]}),
    );
    assert_eq!(p["counts"]["comment"], 1, "{p}");
    let row = p["preview"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["op"] == "comment")
        .cloned()
        .unwrap_or_else(|| panic!("no comment row: {p}"));
    assert_eq!(row["at"], "/ops/1");
    assert_eq!(row["id"], json!(id));
    let r = a.ok(
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "k-bc-0002"}),
    );
    assert_eq!(r["data"]["comments"].as_array().unwrap().len(), 1, "{r}");
    // one batch: the update, the comment, the journal record and the seal
    assert_eq!(r["data"]["ledger"]["records"], 4, "{r}");
    let w = work(&a, &id);
    assert_eq!(w["fields"]["status"], "doing");
    assert_eq!(w["comments"]["count"], 1, "{w}");
    assert_eq!(w["comments"]["last"]["body"], "started in PR 7");
}

#[test]
fn a_close_with_a_note_closes_and_comments_in_one_batch() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let id = item(&a, "k-bc-0011");
    let v = v_of(&a, &id);
    let p = a.ok(
        "plan",
        json!({"ops":[{"op":"close","id":id,"expected_version":v,"note":"done in PR 9"}]}),
    );
    let r = a.ok(
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "k-bc-0012"}),
    );
    assert_eq!(r["data"]["comments"].as_array().unwrap().len(), 1, "{r}");
    let w = work(&a, &id);
    assert_eq!(w["state"], "closed", "{w}");
    assert_eq!(w["comments"]["last"]["body"], "done in PR 9");
    // a note needs one item by id
    let (sc, err) = a.call(
        "plan",
        json!({"ops":[{"op":"close","where":{"filter":{"status":"todo"}},"note":"x"}]}),
    );
    assert!(err);
    assert_eq!(sc["error"]["problems"][0]["path"], "/ops/0/note", "{sc}");
}

#[test]
fn an_inline_update_takes_a_comment_in_one_call() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let id = item(&a, "k-bc-0021");
    let v = v_of(&a, &id);
    let r = a.ok(
        "apply",
        json!({"ops":[
            {"op":"update","id":id,"expected_version":v,"set":{"status":"doing"},"note":"picked up"},
            {"op":"comment","id":id,"body":"see the log"}],
            "idempotency_key":"k-bc-0022"}),
    );
    assert_eq!(r["data"]["comments"].as_array().unwrap().len(), 2, "{r}");
    let w = work(&a, &id);
    assert_eq!(w["fields"]["status"], "doing");
    assert_eq!(w["comments"]["count"], 2, "{w}");
    // the same key again writes nothing more
    let again = a.ok(
        "apply",
        json!({"ops":[
            {"op":"update","id":id,"expected_version":v,"set":{"status":"doing"},"note":"picked up"},
            {"op":"comment","id":id,"body":"see the log"}],
            "idempotency_key":"k-bc-0022"}),
    );
    assert_eq!(again["mws"]["replayed"], true, "{again}");
    assert_eq!(work(&a, &id)["comments"]["count"], 2);
    // a comment on an item that does not exist refuses the whole call
    let (sc, err) = a.call(
        "apply",
        json!({"ops":[
            {"op":"tag","id":id,"tags":["x"]},
            {"op":"comment","id":"FT-999","body":"nope"}],
            "idempotency_key":"k-bc-0023"}),
    );
    assert!(err);
    assert_eq!(sc["error"]["problems"][0]["path"], "/ops/1/id", "{sc}");
    assert_eq!(work(&a, &id)["comments"]["count"], 2);
}

/// FT-779: a comment on an item the same plan voids is refused where it
/// sits, naming the op that voids it.
#[test]
fn a_comment_on_an_item_voided_in_the_same_plan_is_refused() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let id = item(&a, "k-bc-0779");
    let v = v_of(&a, &id);
    let (sc, err) = a.call(
        "plan",
        json!({"ops":[
            {"op":"void","id":id,"expected_version":v},
            {"op":"comment","id":id,"body":"gone now"}]}),
    );
    assert!(err, "{sc}");
    assert_eq!(sc["error"]["code"], "illegal_state", "{sc}");
    let p = &sc["error"]["problems"][0];
    assert_eq!(p["path"], "/ops/1", "{sc}");
    assert!(
        p["message"].as_str().unwrap().contains("voided by /ops/0"),
        "{sc}"
    );
    // FT-781: the fix points at what works, a reason on the void
    let fix = p["fix"].as_str().unwrap_or_default();
    assert!(
        fix.contains("reason") && !fix.contains("before the void"),
        "{sc}"
    );
    // the void alone still plans, and with a reason too
    a.ok(
        "plan",
        json!({"ops":[{"op":"void","id":id,"expected_version":v}]}),
    );
    a.ok(
        "plan",
        json!({"ops":[{"op":"void","id":id,"expected_version":v,"reason":"made twice"}]}),
    );
}
