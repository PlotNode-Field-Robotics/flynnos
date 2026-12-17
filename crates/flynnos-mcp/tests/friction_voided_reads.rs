//! FT-1061: a voided item reads one way in every tool: "was voided" with
//! its receipt, and the next step is get, never a search. Synthetic data.

mod common;

use common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::json;

#[test]
fn comment_and_claim_say_voided() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let x = a.make_item("task", json!({"title":"gone","status":"todo"}), "k-vr-0001");
    let p = a.ok(
        "plan",
        json!({"ops":[{"op":"void","id":x,"expected_version":"v:1","reason":"test"}]}),
    );
    a.ok(
        "apply",
        json!({"plan_id":p["plan_id"],"idempotency_key":"k-vr-0002"}),
    );
    let (sc, err) = a.call(
        "comment",
        json!({"id":x,"body":"late","idempotency_key":"k-vr-0003"}),
    );
    assert!(err, "{sc}");
    let text = sc["error"].to_string();
    assert!(text.contains("was voided (rc-"), "{sc}");
    assert!(!text.contains("does not exist"), "{sc}");
    assert_eq!(sc["error"]["legal_next"][0]["tool"], "get", "{sc}");
    assert!(
        !sc["error"]["legal_next"].to_string().contains("title"),
        "{sc}"
    );
    let (sc, err) = a.call("claim", json!({"ids":[x],"idempotency_key":"k-vr-0004"}));
    assert!(err, "{sc}");
    let text = sc["error"].to_string();
    assert!(text.contains("was voided"), "{sc}");
    assert!(!text.contains("undone"), "{sc}");
}
