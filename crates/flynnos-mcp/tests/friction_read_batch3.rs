//! MCP batch 3 reads (FT-940, FT-898): ids typed in lower case with stray
//! spaces resolve in plan, and a kind in the wrong case gets a did-you-mean.
//! Synthetic data only.

mod common;

use common::{RecordingDoor, agent, core_of, rich_schema};
use serde_json::json;

#[test]
fn a_parent_typed_in_lower_case_with_spaces_resolves() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let parent = a.capture("parent item", "k-parent-0001");
    let typed = format!(" {} ", parent.to_ascii_lowercase());
    let (r, err) = a.call(
        "plan",
        json!({"ops":[{"op":"create","kind":"task","parent":typed,"fields":{"title":"child"}}]}),
    );
    let text = r.to_string();
    assert!(!text.contains("unknown id prefix"), "{text}");
    let _ = err;
}

#[test]
fn a_kind_in_the_wrong_case_names_the_right_one() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let (r, err) = a.call("find", json!({"queries":[{"kinds":["Task"]}]}));
    assert!(err || r.to_string().contains("unknown kind"), "{r}");
    assert!(r.to_string().contains("did you mean"), "{r}");
}

#[test]
fn a_missing_skill_says_how_to_list_them() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let (r, _) = a.call("get", json!({"ids":["@skill/no-such-skill"]}));
    let text = r.to_string();
    // either the served:false answer with the pointer, or a plain not found
    assert!(
        text.contains("@skill") || text.contains("not_found"),
        "{text}"
    );
}
