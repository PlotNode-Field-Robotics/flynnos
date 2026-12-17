//! FT-452: a narrow door (`--allow-tools`, `--allow-ops`) is enforced in
//! dispatch, before any handler: other tools and other ops are refused
//! `not_permitted`, apply takes only the connection's own plans, nothing is
//! written, and every refusal is one line on the log feed.

mod common;

use common::{RecordingDoor, agent, core_of, rich_schema};
use flynnos_mcp::hub::allow::AllowSpec;
use iotower::LogBus;
use serde_json::{Value, json};
use std::sync::Arc;

fn spec() -> AllowSpec {
    AllowSpec::parse("brief,get,comment,plan,apply", Some("link")).unwrap()
}

fn refused(r: &(Value, bool)) -> String {
    assert!(r.1, "not refused: {}", r.0);
    assert_eq!(r.0["error"]["code"], "not_permitted", "{}", r.0);
    r.0["error"]["message"].as_str().unwrap().to_string()
}

#[test]
fn a_narrow_door_allows_only_its_tools_ops_and_plans() {
    let bus = Arc::new(LogBus::new(
        iotower::Config::default(),
        Arc::new(iotower::ManualClock::new(1_784_116_800_000)),
    ));
    let wide = core_of(rich_schema()).with_logs(bus.clone());
    let narrow = wide
        .for_client(wide.cfg.clone())
        .with_door_allow(Some(spec()));
    let w = RecordingDoor::new(&wide, agent("desk"));
    let n = RecordingDoor::new(&narrow, agent("periscope"));
    let a = w.capture("one", "k-door-0001");
    let b = w.capture("two", "k-door-0002");

    // a tool outside the list
    let m = refused(&n.call(
        "claim",
        json!({"ids": [a], "idempotency_key": "k-door-0003"}),
    ));
    assert!(
        m.contains("only the tools apply, brief, comment, get, plan"),
        "{m}"
    );
    refused(&n.call("find", json!({"queries": [{}]})));

    // an op outside the list, in a plan and inline in an apply
    let m = refused(&n.call("plan", json!({"ops": [{"op": "close", "id": a}]})));
    assert!(m.contains("only the ops link"), "{m}");
    refused(&n.call(
        "apply",
        json!({"ops": [{"op": "capture", "title": "x"}], "idempotency_key": "k-door-0004"}),
    ));
    refused(&n.call(
        "plan",
        json!({"ops": [{"op": "for_each", "values": [a], "template": {"op": "close", "id": "{value}"}}]}),
    ));

    // someone else's plan cannot be applied through the door
    let other = w.ok("plan", json!({"ops": [{"op": "capture", "title": "y"}]}));
    let m = refused(&n.call(
        "apply",
        json!({"plan_id": other["plan_id"], "idempotency_key": "k-door-0005"}),
    ));
    assert!(m.contains("a plan it made itself"), "{m}");

    // what the door allows works: a link by plan and apply, a comment, a get
    let plan = n.ok(
        "plan",
        json!({"ops": [{"op": "link", "from": b, "type": "relates", "to": a}]}),
    );
    n.ok(
        "apply",
        json!({"plan_id": plan["plan_id"], "idempotency_key": "k-door-0006"}),
    );
    n.ok(
        "comment",
        json!({"id": a, "body": "PR merged", "idempotency_key": "k-door-0007"}),
    );
    let got = n.ok("get", json!({"ids": [a, b], "view": "work"}));
    assert!(got.to_string().contains("relates"), "{got}");

    // the wide client is untouched by its narrow sibling
    w.ok("find", json!({"queries": [{}]}));

    // every refusal is one log line: tool, agent, code
    let f = iotower::Filter {
        text: Some("tool call refused".into()),
        ..iotower::Filter::default()
    };
    let entries = bus.tail(&f, None, 100).entries;
    // (repeats of one tool may be folded into one line with a count)
    assert!(entries.len() >= 4, "{entries:?}");
}

#[test]
fn a_narrow_door_reads_and_releases_only_what_its_tools_allow() {
    let wide = core_of(rich_schema());
    let narrow = wide
        .for_client(wide.cfg.clone())
        .with_door_allow(Some(spec()));
    let notify = wide
        .for_client(wide.cfg.clone())
        .with_door_allow(Some(AllowSpec::parse("comment", None).unwrap()));
    let who = agent("periscope");
    let blob = "blob:sha256:0000000000000000000000000000000000000000000000000000000000000000";
    let card = flynnos_mcp::gate::CARD_URI;
    // with get and brief: every resource is open to it, as to a wide door
    assert!(narrow.door_read(blob, &who).is_ok());
    assert!(narrow.door_read("flynn://view/x", &who).is_ok());
    assert!(narrow.door_read(card, &who).is_ok());
    assert!(wide.door_read(blob, &who).is_ok());
    // without them: files, views and the card are refused
    assert!(
        notify
            .door_read(blob, &who)
            .unwrap_err()
            .contains("needs get")
    );
    assert!(notify.door_read("flynn://view/x", &who).is_err());
    assert!(
        notify
            .door_read(card, &who)
            .unwrap_err()
            .contains("needs brief")
    );

    // release_after needs release
    let w = RecordingDoor::new(&wide, agent("desk"));
    let n = RecordingDoor::new(&narrow, who);
    let a = w.capture("one", "k-door-0101");
    let b = w.capture("two", "k-door-0102");
    let plan = n.ok(
        "plan",
        json!({"ops": [{"op": "link", "from": b, "type": "relates", "to": a}]}),
    );
    let m = refused(&n.call(
        "apply",
        json!({"plan_id": plan["plan_id"], "idempotency_key": "k-door-0103", "release_after": true}),
    ));
    assert!(m.contains("release"), "{m}");
    n.ok(
        "apply",
        json!({"plan_id": plan["plan_id"], "idempotency_key": "k-door-0104"}),
    );
}
