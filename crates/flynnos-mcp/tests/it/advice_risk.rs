//! Tests of ledger lane 5C: the advice parts `dead_ends` and `risk`. All text
//! is invented; the rig is lane 5A's.

use crate::advice::Rig;
use serde_json::{Value, json};

fn part(block: Option<Value>, key: &str) -> Value {
    block.map_or(Value::Null, |b| b[key].clone())
}

fn drop_task(t: &Rig, id: &str, why: &str) {
    t.agent_write(
        json!({"op":"close","id":id,"expected_version":t.version(id),
        "resolution":"wont_do","note":why}),
    );
}

#[test]
fn a_dropped_neighbour_is_named_with_its_reason() {
    let t = Rig::new();
    let old = t.task("wind the toy by wire");
    let now = t.task("wind the toy by spring");
    t.agent_write(json!({"op":"link","from":now,"type":"relates","to":old}));
    let ops = json!([{"op":"comment","id":now,"body":"a made-up remark"}]);
    let ask = || part(t.block(None, ops.clone(), &[&now]), "dead_ends");
    assert_eq!(ask(), Value::Null);
    drop_task(&t, &old, "the wire was too thin");
    let row = ask()[0].clone();
    assert_eq!(row["id"], json!(old), "{row}");
    assert_eq!(row["as"], "wont_do", "{row}");
    assert_eq!(row["why"], "the wire was too thin", "{row}");
    assert_eq!(row["day"].as_str().unwrap().len(), 10, "{row}");
}

#[test]
fn a_new_item_like_a_dropped_one_is_told() {
    let t = Rig::new();
    let old = t.task("paint the wooden crane yellow");
    drop_task(&t, &old, "yellow paint ran out");
    let new = |subject: &str| {
        let ops = json!([{"op":"create","kind":"task","subject":subject,"status":"todo"}]);
        part(t.block(None, ops, &[]), "dead_ends")
    };
    assert_eq!(new("paint the wooden crane blue")[0]["id"], json!(old));
    assert_eq!(new("oil the crane hinge"), Value::Null);
}

#[test]
fn the_four_questions_come_only_with_a_risky_write() {
    let t = Rig::new();
    let task = t.task("fit the toy latch");
    let sid = t.session("claude");
    let ask = |op: Value| part(t.block(Some(&sid), json!([op]), &[&task]), "risk");
    assert_eq!(
        ask(json!({"op":"comment","id":task,"body":"fine"})),
        Value::Null
    );
    let void = json!({"op":"void","id":task,"expected_version":t.version(&task)});
    t.ok("get", json!({"ids":[task],"session":sid}), "claude");
    assert_eq!(
        ask(void.clone()),
        json!({"read_current":true,"corrected_since":false,"way_back":false,
            "way_to_check":false})
    );
    // someone rewrites it after the read
    t.agent_write(
        json!({"op":"update","id":task,"expected_version":t.version(&task),
        "set":{"subject":"fit the toy hinge"}}),
    );
    let risk = ask(void);
    assert_eq!(risk["read_current"], false, "{risk}");
    assert_eq!(risk["corrected_since"], true, "{risk}");
}

#[test]
fn a_change_to_a_rule_and_a_bulk_op_are_risky() {
    let t = Rig::new();
    let rule = t.rule("RULE-S-91", &[], "Weigh the toy before boxing it.");
    let ops = json!([{"op":"update","id":rule,"expected_version":t.version(&rule),
        "set":{"text":"Weigh it twice."}}]);
    let risk = part(t.block(None, ops, &[&rule]), "risk");
    assert_eq!(risk["way_back"], true, "{risk}");
    assert_eq!(risk["read_current"], false, "{risk}");
    let task = t.task("fit the toy latch");
    let ops = json!([{"op":"close","where":{"filter":{"kind":"task"}}}]);
    assert!(part(t.block(None, ops, &[&task]), "risk").is_object());
}
