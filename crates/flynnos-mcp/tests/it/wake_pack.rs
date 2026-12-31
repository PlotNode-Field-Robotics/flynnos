//! Tests of ledger lane 2G. Until it is built: what is new is refused, never
//! taken and dropped. The lane replaces these with its own.

use crate::common::{RecordingDoor, agent, core_of, rich_schema};
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_sextant::{MemOpStore, Sextant, SextantConfig};
use serde_json::json;
use std::sync::Arc;

#[test]
fn the_new_brief_arguments_are_refused_until_built() {
    let clock = Arc::new(ManualClock::new(10_000_000));
    let sx = Sextant::open(
        Box::new(MemOpStore::new(clock.clone())),
        clock,
        Arc::new(CounterRng::default()),
        SextantConfig::default(),
    )
    .unwrap();
    let core = core_of(rich_schema()).with_sextant(Arc::new(sx));
    let a = RecordingDoor::new(&core, agent("a"));
    let session = a.ok("brief", json!({}))["session"].clone();
    for (arg, value) in [
        ("work", json!("CP-1")),
        ("client_session", json!("c-1")),
        ("lost_context", json!(true)),
    ] {
        for mode in [false, true] {
            let mut args = json!({"session":session});
            args[arg] = value.clone();
            if mode {
                args["mode"] = json!("session");
            }
            let (r, err) = a.call("brief", args);
            assert!(err, "{r}");
            assert_eq!(r["error"]["code"], "not_supported", "{r}");
            assert_eq!(r["error"]["argument"], format!("/{arg}"), "{r}");
        }
    }
}
