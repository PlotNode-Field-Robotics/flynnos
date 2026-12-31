//! FT-1317: the updater's question read and retire, against the real FlynnOS
//! tools (the real `flynnos-mcp` binary on a scratch ledger), not the fake.
//! Synthetic data only.

use flynnos_mcp::fleet::real::{DOOR_OPS, DOOR_TOOLS, McpFlynn};
use flynnos_mcp::fleet::rollout::Flynn;
use flynnos_mcp::hub::allow::{AllowSpec, DoorAllow};
use serde_json::{Value, json};
use std::path::PathBuf;

const NONCE: &str = "0123456789abcdef0123456789abcdef";

fn scratch(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("fleet-door-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn open(data: &std::path::Path, agent: &str) -> McpFlynn {
    McpFlynn::start_with(
        env!("CARGO_BIN_EXE_flynnos-mcp"),
        data.to_str().unwrap(),
        agent,
        "FT-1239",
        false,
    )
    .expect("the real server starts")
}

fn write(f: &mut McpFlynn, key: &str, ops: Value) -> Value {
    let plan = f.call("plan", json!({ "ops": ops })).expect("plan");
    let id = plan["plan_id"].as_str().expect("plan_id").to_owned();
    f.call("apply", json!({"plan_id": id, "idempotency_key": key}))
        .expect("apply")
}

fn question_id(f: &mut McpFlynn) -> String {
    let r = f
        .call(
            "find",
            json!({"queries":[{"kinds":["question"],"state":"any","fields":["subject"]}]}),
        )
        .expect("find");
    r["results"][0]["rows"][0]["id"]
        .as_str()
        .expect("a question row")
        .to_owned()
}

#[test]
fn a_leftover_question_is_read_and_retired_by_the_real_tools() {
    let d = scratch("retire");
    // dropped last: stops the hub, then removes `d`
    let _hubs = crate::hub::Hubs(d.join("disc.seg"));
    let data = d.join("disc.seg");
    let subject = format!("HA Tentacle app 0.1.8? [{NONCE}]");
    let id = {
        let mut f = open(&data, "tentacle-fleet");
        // the question as the earlier updater wrote it
        write(
            &mut f,
            "k-door-ask-1",
            json!([{"op":"ask","fields":{"subject": subject, "body": "b",
                "choices": ["approve", "not now"]}}]),
        );
        let id = question_id(&mut f);
        let q = f.question(&id).unwrap().expect("a question");
        assert!(q.ours, "the creating agent is recognised");
        assert!(q.answer.is_none());
        assert!(!q.closed);
        assert_eq!(q.subject, subject);
        id
    };
    // another agent reading it: not ours
    {
        let mut other = open(&data, "someone-else");
        let q = other.question(&id).unwrap().expect("a question");
        assert!(!q.ours, "an item of another agent is not ours");
    }
    // the updater retires it: dropped, with the reason, no answer written
    let mut f = open(&data, "tentacle-fleet");
    f.retire_question("k-door-retire-1", &id, "retired by the updater: test")
        .expect("retire");
    let q = f.question(&id).unwrap().expect("a question");
    assert!(
        q.closed && q.answer.is_none(),
        "closed is read from the item"
    );
    let got = f
        .call("get", json!({"ids":[id.as_str()],"view":"full"}))
        .unwrap();
    let it = &got["items"][0];
    assert_eq!(it["fields"]["status"], "dropped", "{it}");
    assert!(
        it["fields"]["answer"].is_null()
            || it["fields"]["answer"].as_str().is_some_and(str::is_empty),
        "an answer was written: {it}"
    );
    // retiring something that is not a question is refused by the updater
    let ticket = write(
        &mut f,
        "k-door-create-1",
        json!([{"op":"create","kind":"task","fields":{"subject":"not a question"}}]),
    );
    drop(ticket);
    let r = f
        .call(
            "find",
            json!({"queries":[{"kinds":["task"],"state":"any"}]}),
        )
        .unwrap();
    let task = r["results"][0]["rows"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let e = f
        .retire_question("k-door-retire-2", &task, "retired by the updater: test")
        .unwrap_err();
    assert!(e.contains("not a question"), "{e}");
}

#[test]
fn the_door_allows_create_and_close_and_nothing_that_answers_or_asks() {
    let spec = AllowSpec::parse(DOOR_TOOLS, Some(DOOR_OPS)).expect("the door's own list parses");
    let door = DoorAllow::new(spec);
    let args = |v: Value| v.as_object().unwrap().clone();
    let ok = |op: &str| {
        door.check(
            "plan",
            Some(&args(json!({"ops":[{"op": op, "id": "FT-1"}]}))),
        )
    };
    assert!(ok("close").is_ok());
    assert!(ok("create").is_ok());
    for bad in ["ask", "answer", "void", "update", "link"] {
        assert!(ok(bad).is_err(), "{bad} must not be on the door");
    }
    for tool in ["claim", "release", "upload", "home_assistant", "tv"] {
        assert!(door.check(tool, None).is_err(), "{tool}");
    }
}

/// F-070: the session `brief` gave goes on every call, and a call refused as
/// not oriented is sent again after one more brief. A scripted door.
#[test]
fn regression_1913_the_updater_sends_its_session_and_orients_again_when_asked() {
    use std::os::unix::fs::PermissionsExt;
    let d = scratch("session");
    let door = d.join("door.sh");
    let log = d.join("calls");
    let script = r#"#!/usr/bin/env bash
log=LOG
refused=0
while IFS= read -r line; do
  [[ $line =~ \"id\":([0-9]+) ]] || continue
  id=${BASH_REMATCH[1]}
  printf '%s\n' "$line" >> "$log"
  body='{"structuredContent":{"session":"s-1-test"}}'
  if [[ $line == *'"name":"find"'* && $refused == 0 ]]; then
    refused=1
    body='{"isError":true,"structuredContent":{"error":{"code":"orient_required","message":"Call brief first"}}}'
  fi
  printf '{"jsonrpc":"2.0","id":%s,"result":%s}\n' "$id" "$body"
done
"#
    .replace("LOG", log.to_str().unwrap());
    std::fs::write(&door, script).unwrap();
    std::fs::set_permissions(&door, std::fs::Permissions::from_mode(0o755)).unwrap();
    // a file just written can be "text busy" for a moment while other tests fork
    let mut opened = None;
    for _ in 0..20 {
        let data = d.join("disc.seg");
        opened = McpFlynn::start_with(
            door.to_str().unwrap(),
            data.to_str().unwrap(),
            "tentacle-fleet",
            "FT-1239",
            false,
        )
        .ok();
        if opened.is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let mut f = opened.expect("the scripted door starts");
    f.call("find", json!({"queries": []})).expect("sent again");
    let calls: Vec<Value> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .filter(|v: &Value| v["method"] == "tools/call")
        .collect();
    let names: Vec<&str> = calls
        .iter()
        .map(|c| c["params"]["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["brief", "find", "brief", "find"]);
    for c in &calls[1..] {
        assert_eq!(c["params"]["arguments"]["session"], "s-1-test");
    }
    let _ = std::fs::remove_dir_all(&d);
}
