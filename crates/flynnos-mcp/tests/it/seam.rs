//! The hooks the ledger build's lanes plug into (W0b), where they can be seen
//! before those lanes land.

use crate::common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::json;

#[test]
fn reverses_of_a_missing_comment_is_refused_and_takes_no_key() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let id = a.make_item(
        "task",
        json!({"title":"alpha","status":"todo"}),
        "k-sm-0001",
    );
    let one = json!({"id":id,"body":"that was wrong","idempotency_key":"k-sm-0002"});
    let many =
        json!({"comments":[{"id":id,"body":"that was wrong"}],"idempotency_key":"k-sm-0002"});
    for plain in [one, many] {
        let mut args = plain.clone();
        args["reverses"] = json!("cm-1");
        let (r, err) = a.call("comment", args);
        assert!(err, "{r}");
        assert_eq!(r["error"]["code"], "not_found", "{r}");
        assert_eq!(r["mws"]["argument"], "/reverses", "{r}");
    }
    // nothing was written, and the key is still free
    a.ok(
        "comment",
        json!({"id":id,"body":"that was wrong","idempotency_key":"k-sm-0002"}),
    );
}

#[test]
fn a_session_is_told_each_thing_once() {
    let core = core_of(rich_schema());
    assert!(core.first_time("s-1", "takeover FT-1"));
    assert!(!core.first_time("s-1", "takeover FT-1"));
    assert!(core.first_time("s-2", "takeover FT-1"));
    assert!(core.first_time("s-1", "takeover FT-2"));
}
