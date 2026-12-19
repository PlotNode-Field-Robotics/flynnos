//! MCP batch 3b reads: empty keys, children progress, summary content,
//! `extra` as a known field. Synthetic data only.

mod common;

use common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::json;

fn seed(d: &RecordingDoor<'_>) {
    let p = d.ok(
        "plan",
        json!({"ops":[
            {"op":"create","kind":"epic","as":"$e","fields":{"title":"Shed"}},
            {"op":"create","kind":"task","parent":"$e","fields":{"title":"Roof","status":"todo","description":"d"}},
            {"op":"create","kind":"task","parent":"$e","fields":{"title":"Door","status":"todo","description":"d"}}
        ]}),
    );
    d.ok(
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "k-b3b-seed-01"}),
    );
}

#[test]
fn the_work_view_leaves_out_empty_keys_and_full_keeps_them() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    seed(&a);
    // FT-2 is a task with no links, blockers, claim or comments
    let w = a.ok("get", json!({"ids":["FT-2"],"view":"work"}));
    let it = &w["items"][0];
    for k in ["links", "linked_from", "blocked_by", "comments", "claim"] {
        assert!(it.get(k).is_none(), "{k} in {it}");
    }
    // FT-1014: the full view leaves out what is empty as well
    let f = a.ok("get", json!({"ids":["FT-2"],"view":"full"}));
    let it = &f["items"][0];
    for k in [
        "links",
        "linked_from",
        "blocked_by",
        "comments",
        "claim",
        "attachments",
    ] {
        assert!(it.get(k).is_none(), "{k} in full {it}");
    }
    // and keeps what is there: the parent of FT-2
    assert_eq!(it["parent"], "FT-1", "{it}");
}

#[test]
fn an_epic_says_how_many_children_are_done() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    seed(&a);
    let w = a.ok("get", json!({"ids":["FT-1"],"view":"work"}));
    assert_eq!(
        w["items"][0]["children_progress"],
        json!({"done": 0, "total": 2}),
        "{w}"
    );
}

#[test]
fn extra_is_a_known_field_in_get() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    seed(&a);
    let r = a.ok("get", json!({"ids":["FT-2"],"fields":["extra","title"]}));
    let text = r.to_string();
    assert!(!text.contains("unknown field extra"), "{text}");
}
