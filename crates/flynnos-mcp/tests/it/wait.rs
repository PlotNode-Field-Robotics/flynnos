//! Tests of ledger lane 3A. Until it is built: what is new is refused, never
//! taken and dropped. The lane replaces these with its own.

use crate::common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::json;

#[test]
fn wake_is_refused_until_built() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let id = a.make_item(
        "task",
        json!({"title":"alpha","status":"todo"}),
        "k-wt-0001",
    );
    let c = a.ok("claim", json!({"ids":[id],"idempotency_key":"k-wt-0002"}));
    let (claim, token) = (&c["data"]["claim"], &c["data"]["token"]);
    let wake = json!({"on":"time","ref":"2030-01-01","then":"look again"});
    for args in [
        json!({"claim":claim,"token":token}),
        json!({"claims":[{"claim":claim,"token":token}]}),
    ] {
        let mut args = args;
        args["disposition"] = json!("done");
        args["wake"] = wake.clone();
        args["idempotency_key"] = json!("k-wt-0003");
        let (r, err) = a.call("release", args);
        assert!(err, "{r}");
        assert_eq!(r["error"]["code"], "not_supported", "{r}");
        assert_eq!(r["mws"]["argument"], "/wake", "{r}");
    }
    // the claim is still held, and the key is still free
    a.ok(
        "release",
        json!({"claim":claim,"token":token,"disposition":"done","idempotency_key":"k-wt-0003"}),
    );
}
