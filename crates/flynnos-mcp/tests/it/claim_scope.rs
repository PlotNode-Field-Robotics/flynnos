//! Tests of ledger lane 2H. Until it is built: what is new is refused, never
//! taken and dropped. The lane replaces these with its own.

use crate::common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::json;

#[test]
fn paths_and_devices_are_refused_until_built() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let id = a.make_item(
        "task",
        json!({"title":"alpha","status":"todo"}),
        "k-cs-0001",
    );
    for (arg, value) in [("paths", json!(["src/**"])), ("devices", json!(["bench"]))] {
        let mut args = json!({"ids":[id],"idempotency_key":"k-cs-0002"});
        args[arg] = value;
        let (r, err) = a.call("claim", args);
        assert!(err, "{r}");
        assert_eq!(r["error"]["code"], "not_supported", "{r}");
        assert_eq!(r["mws"]["argument"], format!("/{arg}"), "{r}");
    }
    // nothing was taken, and the key is still free
    a.ok("claim", json!({"ids":[id],"idempotency_key":"k-cs-0002"}));
}
