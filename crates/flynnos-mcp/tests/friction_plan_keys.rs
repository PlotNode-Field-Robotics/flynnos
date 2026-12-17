//! FT-995: a refused key names every key the op takes (note and reason
//! too), and parent in set points at op move. Synthetic data only.

mod common;

use common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::json;

#[test]
fn close_lists_note_and_reason_and_parent_points_at_move() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let id = a.make_item(
        "task",
        json!({"title":"alpha","status":"todo"}),
        "k-pk-0001",
    );
    let (sc, err) = a.call(
        "plan",
        json!({"ops":[{"op":"close","id":id,"expected_version":"v:1","zzqq":1}]}),
    );
    assert!(err, "{sc}");
    let fix = sc["error"]["problems"][0]["fix"]
        .as_str()
        .unwrap_or_default();
    assert!(fix.contains("note") && fix.contains("reason"), "{sc}");
    let (sc, err) = a.call(
        "plan",
        json!({"ops":[{"op":"update","id":id,"expected_version":"v:1","set":{"parent":null}}]}),
    );
    assert!(err, "{sc}");
    assert!(sc.to_string().contains("op move"), "{sc}");
    assert_eq!(
        sc["error"]["problems"][0]["path"], "/ops/0/set/parent",
        "{sc}"
    );
}
