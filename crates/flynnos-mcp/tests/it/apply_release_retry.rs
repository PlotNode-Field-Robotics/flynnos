//! FT-1462: retrying an `apply` with `release_after`, where the claim came
//! only from the plan, answers the first success again and never "nothing was
//! written".

use crate::common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::{Value, json};

/// Plans a rename of FT-1 under `claim`; returns the plan id.
fn plan_rename(d: &RecordingDoor, claim: &Value) -> Value {
    let v = d.ok("get", json!({"ids":["FT-1"]}))["items"][0]["v"].clone();
    d.ok(
        "plan",
        json!({"ops":[{"op":"update","id":"FT-1","expected_version":v,"set":{"title":"held, renamed"}}],"claim":claim}),
    )["plan_id"]
        .clone()
}

/// Captures an item, claims it and plans a claimed edit; returns the plan id.
fn claimed_plan(d: &RecordingDoor) -> Value {
    d.capture("held", "k-arr-0001");
    let cl = d.ok(
        "claim",
        json!({"ids":["FT-1"],"idempotency_key":"k-arr-0002"}),
    );
    plan_rename(d, &json!({"id":"cl-1","token":cl["data"]["token"]}))
}

#[test]
fn a_retry_replays_the_apply_and_its_release() {
    let c = core_of(rich_schema());
    let d = RecordingDoor::new(&c, agent("a"));
    let pid = claimed_plan(&d);
    let args = json!({"plan_id":pid,"release_after":true,"idempotency_key":"k-arr-0003"});
    let first = d.ok("apply", args.clone());
    assert_eq!(first["data"]["released"]["claim"], json!("cl-1"), "{first}");

    let again = d.ok("apply", args);
    assert_eq!(again["mws"]["replayed"], json!(true), "{again}");
    assert_eq!(
        again["data"]["released"], first["data"]["released"],
        "{again}"
    );
}

#[test]
fn a_retry_with_no_release_recorded_says_so_and_a_named_claim_finishes_it() {
    let c = core_of(rich_schema());
    let d = RecordingDoor::new(&c, agent("a"));
    d.capture("held", "k-arr-0001");
    let cl = d.ok(
        "claim",
        json!({"ids":["FT-1"],"idempotency_key":"k-arr-0002"}),
    );
    let claim = json!({"id":"cl-1","token":cl["data"]["token"]});
    let pid = plan_rename(&d, &claim);
    // the write lands and the claim is not released
    d.ok(
        "apply",
        json!({"plan_id":pid,"idempotency_key":"k-arr-0003"}),
    );

    let mut args = json!({"plan_id":pid,"release_after":true,"idempotency_key":"k-arr-0003"});
    let lost = d.ok("apply", args.clone());
    assert_eq!(lost["mws"]["replayed"], json!(true), "{lost}");
    assert_eq!(
        lost["data"]["released"]["failed"]["code"],
        json!("claim_not_found"),
        "{lost}"
    );

    args["claim"] = claim;
    let done = d.ok("apply", args);
    assert_eq!(done["data"]["released"]["claim"], json!("cl-1"), "{done}");
}

#[test]
fn a_plan_that_was_never_made_is_named_as_such() {
    let c = core_of(rich_schema());
    let d = RecordingDoor::new(&c, agent("a"));
    let (r, err) = d.call(
        "apply",
        json!({"plan_id":"pl-12","release_after":true,"idempotency_key":"k-arr-0004"}),
    );
    assert!(err);
    assert_eq!(r["error"]["code"], json!("plan_not_found"), "{r}");
}
