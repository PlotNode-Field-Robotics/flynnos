//! FT-903: a release of an already released claim is a safe no-op for its
//! holder, not an illegal_state with no way forward. Synthetic data only.

mod common;

use common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::json;

#[test]
fn a_second_release_answers_no_change() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let id = a.make_item(
        "task",
        json!({"title":"alpha","status":"todo","priority":2}),
        "k-rt-0001",
    );
    let c = a.ok(
        "claim",
        json!({"ids":[id],"ttl_s":60,"idempotency_key":"k-rt-0002"}),
    );
    let args = |k: &str| json!({"claim":c["data"]["claim"],"token":c["data"]["token"],"disposition":"done","idempotency_key":k});
    a.ok("release", args("k-rt-0003"));
    let again = a.ok("release", args("k-rt-0004"));
    assert_eq!(again["mws"]["outcome"], "no_change", "{again}");
    assert_eq!(again["mws"]["already_released"], true, "{again}");
    // a wrong token is still refused, released or not: the token is the
    // proof, so no one without it learns the claim is released
    let (sc, err) = a.call(
        "release",
        json!({"disposition":"done","claim":c["data"]["claim"],"token":"deadbeef","idempotency_key":"k-rt-0005"}),
    );
    assert!(err, "{sc}");
    assert_eq!(sc["error"]["code"], "not_permitted", "{sc}");
}

#[test]
fn a_batch_release_skips_a_claim_already_released() {
    // FT-1062: one released claim does not refuse the whole batch
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let one = a.make_item(
        "task",
        json!({"title":"one","status":"todo","priority":2}),
        "k-rb-0001",
    );
    let two = a.make_item(
        "task",
        json!({"title":"two","status":"todo","priority":2}),
        "k-rb-0002",
    );
    let c1 = a.ok(
        "claim",
        json!({"ids":[one],"ttl_s":60,"idempotency_key":"k-rb-0003"}),
    );
    let c2 = a.ok(
        "claim",
        json!({"ids":[two],"ttl_s":60,"idempotency_key":"k-rb-0004"}),
    );
    a.ok(
        "release",
        json!({"disposition":"done","claim":c1["data"]["claim"],"token":c1["data"]["token"],"idempotency_key":"k-rb-0005"}),
    );
    let both = json!({"claims":[
        {"claim":c1["data"]["claim"],"token":c1["data"]["token"]},
        {"claim":c2["data"]["claim"],"token":c2["data"]["token"]}],
        "disposition":"done","idempotency_key":"k-rb-0006"});
    let r = a.ok("release", both);
    assert_eq!(r["mws"]["outcome"], "applied", "{r}");
    assert_eq!(r["mws"]["items"][0]["outcome"], "no_change", "{r}");
    assert_eq!(r["mws"]["items"][1]["outcome"], "applied", "{r}");
    // every one already released: no_change, like a single release
    let again = a.ok(
        "release",
        json!({"disposition":"done","claims":[
            {"claim":c1["data"]["claim"],"token":c1["data"]["token"]},
            {"claim":c2["data"]["claim"],"token":c2["data"]["token"]}],
            "disposition":"done","idempotency_key":"k-rb-0007"}),
    );
    assert_eq!(again["mws"]["outcome"], "no_change", "{again}");
}
