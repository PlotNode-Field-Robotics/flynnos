//! Tests of ledger lane 5B: the advice parts `changed`, `held_by` and
//! `unticked`. All text is invented; the rig is lane 5A's.

use crate::advice::Rig;
use flynnos_tron::Principal;
use serde_json::{Value, json};

fn comment(id: &str) -> Value {
    json!([{"op":"comment","id":id,"body":"a made-up remark"}])
}

fn part(block: Option<Value>, key: &str) -> Value {
    block.map_or(Value::Null, |b| b[key].clone())
}

fn claim(t: &Rig, agent: &str, session: &str, id: &str, paths: Value, key: &str) {
    let who = Principal::mcp(agent, session).with_asked("paths", paths);
    let done = t.tron.claim(&who, &[t.num(id)], 900_000, None, key).is_ok();
    assert!(done, "claim of {id}");
}

#[test]
fn changed_names_what_others_did_since_the_read() {
    let t = Rig::new();
    let task = t.task("fit the toy latch");
    let sid = t.session("claude");
    t.ok("get", json!({"ids":[task],"session":sid}), "claude");
    let ask = || part(t.block(Some(&sid), comment(&task), &[&task]), "changed");
    assert_eq!(ask(), Value::Null);
    t.agent_write(
        json!({"op":"update","id":task,"expected_version":t.version(&task),
        "set":{"subject":"fit the toy hinge"}}),
    );
    t.agent_write(json!({"op":"comment","id":task,"body":"swapped the part"}));
    assert_eq!(
        ask(),
        json!([{"id":task,"by":"claude","what":["subject"],"notes":1}])
    );
    // without a session there is no read to measure from
    assert_eq!(
        part(t.block(None, comment(&task), &[&task]), "changed"),
        Value::Null
    );
}

#[test]
fn held_by_names_another_holder_not_your_own() {
    let t = Rig::new();
    let task = t.task("fit the toy latch");
    let sid = t.session("claude");
    claim(&t, "claude", &sid, &task, json!([]), "k-advice-own-1");
    assert_eq!(
        part(t.block(Some(&sid), comment(&task), &[&task]), "held_by"),
        Value::Null
    );
    let other = t.task("paint the toy shelf");
    claim(&t, "desk-b", "s-other", &other, json!([]), "k-advice-oth-1");
    let row = part(t.block(Some(&sid), comment(&other), &[&other]), "held_by")[0].clone();
    assert_eq!(row["id"], json!(other), "{row}");
    assert_eq!(row["by"], "desk-b", "{row}");
    assert_eq!(row["session"], "s-other", "{row}");
}

#[test]
fn held_by_sees_a_shared_file() {
    let t = Rig::new();
    let held = t.task("fit the toy latch");
    claim(
        &t,
        "desk-b",
        "s-other",
        &held,
        json!(["toy/latch/**"]),
        "k-advice-path-1",
    );
    let ops = json!([{"op":"create","kind":"handoff","paths":["toy/latch/pin.rs"]}]);
    let row = part(t.block(None, ops, &[]), "held_by")[0].clone();
    assert_eq!(row["id"], json!(held), "{row}");
    assert_eq!(row["path"], "toy/latch/**", "{row}");
}

#[test]
fn closing_as_done_with_open_lines_names_them() {
    let t = Rig::new();
    let build = t
        .agent_write(
            json!({"op":"create","kind":"build","subject":"toy crane","status":"todo",
            "acceptance":[{"text":"arm turns","done":true},{"text":"hook lifts","done":false},
                {"text":"base holds","done":false}]}),
        )
        .remove(0);
    let v = t.version(&build);
    let close = |extra: Value| {
        let mut op = json!({"op":"close","id":build,"expected_version":v});
        op.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        part(t.block(None, json!([op]), &[&build]), "unticked")
    };
    let open = json!([{"id":build,"n":2,"line":"hook lifts"},
        {"id":build,"n":3,"line":"base holds"}]);
    assert_eq!(close(json!({})), open);
    assert_eq!(close(json!({"resolution":"done"})), open);
    // dropping it claims nothing about the lines
    assert_eq!(close(json!({"resolution":"wont_do"})), Value::Null);
    // setting the status says done too
    let ops = json!([{"op":"update","id":build,"expected_version":v,"set":{"status":"done"}}]);
    assert_eq!(part(t.block(None, ops, &[&build]), "unticked"), open);
}
