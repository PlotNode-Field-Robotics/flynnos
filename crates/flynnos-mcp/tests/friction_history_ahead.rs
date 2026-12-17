//! FT-885: history refuses a since marker ahead of the head, as brief does.
//! Synthetic data only.

mod common;

use common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::json;

#[test]
fn a_marker_ahead_of_the_head_is_refused() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    a.make_item(
        "task",
        json!({"title":"alpha","status":"todo","priority":2}),
        "k-ha-0001",
    );
    let (sc, err) = a.call("history", json!({"since":"m:99999999","limit":5}));
    assert!(err, "{sc}");
    assert_eq!(sc["error"]["code"], "invalid_argument", "{sc}");
    assert!(
        sc["error"]["message"]
            .as_str()
            .unwrap()
            .contains("ahead of the head"),
        "{sc}"
    );
    assert!(sc["error"]["head"].as_str().is_some(), "{sc}");
    // the head itself is fine: an empty page
    let head = a.ok("history", json!({"limit":1}))["marker"].clone();
    let h = a.ok("history", json!({"since":head}));
    assert_eq!(h["shown"], 0, "{h}");
}
