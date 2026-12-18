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
    let parent = a.make_item("epic", json!({"title":"parent item"}), "k-parent-0001");
    let typed = format!(" {} ", parent.to_ascii_lowercase());
    let (r, err) = a.call(
        "plan",
        json!({"ops":[{"op":"create","kind":"task","parent":typed,"fields":{"title":"child"}}]}),
    );
    assert!(!err, "{r}");
    assert!(r["plan_id"].is_string(), "{r}");
    assert_eq!(r["counts"]["create"], 1, "{r}");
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
    let r = a.ok("get", json!({"ids":["@skill/no-such-skill"]}));
    let f = &r["items"][0]["fields"];
    assert_eq!(f["served"], false, "{r}");
    assert_eq!(f["reason"], "no procedure has this name", "{r}");
    assert_eq!(
        f["next"], "get {\"ids\":[\"@skill\"]} lists the procedures there are",
        "{r}"
    );
}
