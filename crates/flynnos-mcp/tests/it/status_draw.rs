//! Tests of ledger lane 4A. Until it is built: what is new is refused, never
//! taken and dropped. The lane replaces these with its own.

use crate::common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::json;

#[test]
fn the_drawn_status_says_it_is_not_built() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let r = a.ok("get", json!({"ids":["@status","@status/SU-1"]}));
    for i in 0..2 {
        assert_eq!(r["items"][i]["fields"]["status"], "not_supported", "{r}");
    }
}
