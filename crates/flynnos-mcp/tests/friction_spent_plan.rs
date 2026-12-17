//! FT-1059: a plan applied before, sent again under a new key (the first
//! answer was lost), names the receipt and the items it wrote, and does
//! not lead with "plan the same ops again". Synthetic data.

mod common;

use common::{RecordingDoor, agent, core_of, first_created, rich_schema};
use serde_json::json;

#[test]
fn a_spent_plan_points_at_what_it_wrote() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let p = a.ok(
        "plan",
        json!({"ops":[{"op":"create","kind":"task","fields":{"title":"once","status":"todo"}}]}),
    );
    let made = a.ok(
        "apply",
        json!({"plan_id":p["plan_id"],"idempotency_key":"k-sp-0001"}),
    );
    let id = first_created(&made);
    let (sc, err) = a.call(
        "apply",
        json!({"plan_id":p["plan_id"],"idempotency_key":"k-sp-0002"}),
    );
    assert!(err, "{sc}");
    assert_eq!(sc["error"]["code"], "plan_not_found", "{sc}");
    assert_eq!(sc["error"]["cause"], "applied", "{sc}");
    assert!(
        sc["error"]["first_receipt"]
            .as_str()
            .unwrap()
            .starts_with("rc-"),
        "{sc}"
    );
    let next = sc["error"]["legal_next"].as_array().unwrap();
    assert_eq!(next[0]["tool"], "history", "{sc}");
    assert_eq!(next[1]["tool"], "get", "{sc}");
    assert_eq!(next[1]["args"]["ids"][0], json!(id), "{sc}");
    assert_eq!(next.last().unwrap()["tool"], "plan", "{sc}");
    assert!(
        next.last().unwrap()["why"]
            .as_str()
            .unwrap()
            .contains("second copy"),
        "{sc}"
    );
}
