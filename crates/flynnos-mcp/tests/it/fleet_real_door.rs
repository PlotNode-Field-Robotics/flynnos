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
    // what adding to an open ticket needs
    for tool in ["find", "get", "comment"] {
        assert!(door.check(tool, None).is_ok(), "{tool}");
    }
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

/// Every updater ticket, open or closed: (id, body).
fn tickets(f: &mut McpFlynn) -> Vec<(String, String)> {
    let r = f
        .call(
            "find",
            json!({"queries":[{"kinds":["task"],"state":"any","order":"id","fields":["body"]}]}),
        )
        .expect("find");
    r["results"][0]["rows"]
        .as_array()
        .expect("rows")
        .iter()
        .map(|t| {
            (
                t["id"].as_str().unwrap().to_owned(),
                t["body"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

/// The first line of each comment, oldest first.
fn comments(f: &mut McpFlynn, id: &str) -> Vec<String> {
    let h = f
        .call("get", json!({"ids":[id],"view":"history"}))
        .expect("history");
    let mut all: Vec<(u64, String)> = h["items"][0]["history"]
        .as_array()
        .expect("history")
        .iter()
        .filter(|r| r["op"] == "comment")
        .map(|r| {
            let body = r["body"].as_str().unwrap();
            (
                r["seq"].as_u64().unwrap(),
                body.lines().next().unwrap().to_owned(),
            )
        })
        .collect();
    all.sort();
    all.into_iter().map(|(_, l)| l).collect()
}

fn report(f: &mut McpFlynn, key: &str) {
    f.file_ticket(key, &format!("synthetic {key}"), "synthetic report")
        .expect("filed");
}

/// (These ledgers have no `flynnos.devices` category, so every ticket here is
/// also a report filed under `unsorted` and not lost.)
///
/// FT-2007: a new release failing the same way on the same device is not a
/// new ticket while the old one is open.
#[test]
fn regression_2007_a_repeat_is_added_to_the_open_ticket() {
    let d = scratch("repeat");
    let _hubs = crate::hub::Hubs(d.join("disc.seg"));
    let mut f = open(&d.join("disc.seg"), "tentacle-fleet");
    report(&mut f, "tentacle-update-fail-0.1.8-DV-1");
    report(&mut f, "tentacle-update-fail-0.1.9-DV-1");
    // the same report again adds nothing
    report(&mut f, "tentacle-update-fail-0.1.9-DV-1");
    report(&mut f, "tentacle-update-fail-0.1.8-DV-1");
    report(&mut f, "tentacle-update-fail-0.2.0-DV-1");
    let all = tickets(&mut f);
    assert_eq!(all.len(), 1, "{all:?}");
    assert_eq!(
        comments(&mut f, &all[0].0),
        [
            "Seen again (2 times in all). updater-key: tentacle-update-fail-0.1.9-DV-1",
            "Seen again (3 times in all). updater-key: tentacle-update-fail-0.2.0-DV-1",
        ]
    );
    // another device (whose id begins the same) and another problem are new
    report(&mut f, "tentacle-update-fail-0.2.0-DV-13");
    report(&mut f, "tentacle-update-ro-0.2.0-DV-1");
    assert_eq!(tickets(&mut f).len(), 3);
}

/// A closed ticket takes no repeats: what comes back is filed anew.
#[test]
fn a_problem_that_returns_after_its_ticket_closed_is_filed_anew() {
    let d = scratch("returns");
    let _hubs = crate::hub::Hubs(d.join("disc.seg"));
    let mut f = open(&d.join("disc.seg"), "tentacle-fleet");
    report(&mut f, "tentacle-update-fail-0.1.8-DV-1");
    let first = tickets(&mut f)[0].0.clone();
    let got = f.call("get", json!({"ids":[first.as_str()]})).unwrap();
    let v = got["items"][0]["v"].as_str().unwrap().to_owned();
    write(
        &mut f,
        "k-door-close-1",
        json!([{"op":"close","id":first,"expected_version":v,"status":"done","reason":"test"}]),
    );
    report(&mut f, "tentacle-update-fail-0.1.9-DV-1");
    assert_eq!(tickets(&mut f).len(), 2);
    assert!(comments(&mut f, &first).is_empty());
}

/// A ticket from before the problem line is found by its exact subject.
#[test]
fn an_older_ticket_with_the_same_subject_is_not_filed_once_more() {
    let d = scratch("unmarked");
    let _hubs = crate::hub::Hubs(d.join("disc.seg"));
    let mut f = open(&d.join("disc.seg"), "tentacle-fleet");
    let key = "tentacle-update-fail-0.1.8-DV-1";
    write(
        &mut f,
        "k-door-old-1",
        json!([{"op":"create","kind":"task","fields":{
            "subject": format!("synthetic {key}"), "body": "as filed before",
            "category": "unsorted", "tags": ["tentacle","auto-update"],
            "priority": "high"}}]),
    );
    report(&mut f, key);
    let all = tickets(&mut f);
    assert_eq!(all.len(), 1, "{all:?}");
    assert_eq!(comments(&mut f, &all[0].0).len(), 1);
    // another subject is another ticket
    report(&mut f, "tentacle-update-ro-0.1.8-DV-1");
    assert_eq!(tickets(&mut f).len(), 2);
}

/// Long logs do not make a repeat a second ticket: the comment is cut to the
/// store's limit, on a character boundary.
#[test]
fn regression_2007_a_long_repeat_is_still_added_to_the_open_ticket() {
    let d = scratch("long");
    let _hubs = crate::hub::Hubs(d.join("disc.seg"));
    let mut f = open(&d.join("disc.seg"), "tentacle-fleet");
    report(&mut f, "tentacle-update-fail-0.1.8-DV-1");
    f.file_ticket(
        "tentacle-update-fail-0.1.9-DV-1",
        "synthetic long report",
        &"é".repeat(5000),
    )
    .expect("filed");
    let all = tickets(&mut f);
    assert_eq!(all.len(), 1, "{all:?}");
    assert_eq!(comments(&mut f, &all[0].0).len(), 1);
}
