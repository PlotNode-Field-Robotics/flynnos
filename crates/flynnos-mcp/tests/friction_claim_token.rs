//! FT-1062: a plan with a wrong claim token is the holder's to fix: send
//! the token again or replay the claim call; the owner is the last resort.
//! Synthetic data only.

mod common;

use common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::json;

#[test]
fn a_wrong_token_on_plan_points_at_the_claim_call() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let x = a.make_item("task", json!({"title":"held","status":"todo"}), "k-ct-0001");
    let c = a.ok("claim", json!({"ids":[x],"idempotency_key":"k-ct-0002"}));
    let cl = c["data"]["claim"].as_str().unwrap().to_owned();
    let (sc, err) = a.call(
        "plan",
        json!({"ops":[{"op":"update","id":x,"expected_version":"v:1","set":{"status":"doing"}}],
            "claim":{"id":cl,"token":"not-the-token"}}),
    );
    assert!(err, "{sc}");
    let text = sc.to_string();
    assert!(!text.contains("shown once"), "{sc}");
    let next = &sc["error"]["legal_next"];
    assert_eq!(next[0]["tool"], "plan", "{sc}");
    assert_eq!(next[1]["tool"], "claim", "{sc}");
    assert_eq!(next[2]["owner_only"], true, "{sc}");
}
