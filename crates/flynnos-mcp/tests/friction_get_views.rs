//! `get` views (MCP friction, FT-336): the work view carries what acting
//! needs (FT-889) and the history view shows the same entries as the
//! history tool (FT-896). On the tickets plugin; synthetic data only.

mod common;

use common::{RecordingDoor, agent, first_created};
use disc_store_file::MemStore;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core};
use flynnos_platform::HomeZone;
use flynnos_tron::{Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;

fn core() -> Core<MemStore> {
    let zone = HomeZone::default();
    let z = zone.clone();
    let plugins = flynnos_tickets::default_plugins(Arc::new(move |ms| z.date(ms))).unwrap();
    let tron = Tron::boot(
        MemStore::new(),
        plugins,
        TronConfig::default(),
        Arc::new(ManualClock::new(1_796_472_000_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    Core::new(
        Arc::new(tron),
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: zone,
        },
    )
}

fn task(d: &RecordingDoor<'_>, body: &str, key: &str) -> String {
    let p = d.ok(
        "plan",
        json!({"ops":[{"op":"create","kind":"task","fields":{
            "subject":"Fix the test pump","priority":"high","due":"2026-12-20","body":body}}]}),
    );
    first_created(&d.ok(
        "apply",
        json!({"plan_id":p["plan_id"],"idempotency_key":key}),
    ))
}

fn work(d: &RecordingDoor<'_>, id: &str) -> Value {
    d.ok("get", json!({"ids":[id],"view":"work"}))["items"][0].clone()
}

/// FT-889: one work read carries the body, priority and due date.
#[test]
fn the_work_view_carries_body_priority_and_due() {
    let c = core();
    let d = RecordingDoor::new(&c, agent("desk"));
    let id = task(&d, "Swap the seal, then run it dry.", "k-gv-0001");
    let it = work(&d, &id);
    let f = &it["fields"];
    assert_eq!(f["body"], "Swap the seal, then run it dry.", "{it}");
    assert_eq!(f["priority"], "high", "{it}");
    assert_eq!(f["due"], "2026-12-20", "{it}");
    assert!(f.get("subject").is_some(), "{it}");
    assert!(it.get("body_cut").is_none(), "{it}");
    // a fields list still limits the work view to what was asked
    let g = d.ok(
        "get",
        json!({"ids":[id],"view":"work","fields":["subject"]}),
    );
    assert!(g["items"][0]["fields"].get("body").is_none(), "{g}");
}

/// FT-889: a long body is cut with body_cut and the call that reads it
/// whole; that call gives the whole body.
#[test]
fn a_long_body_is_cut_in_the_work_view() {
    let c = core();
    let d = RecordingDoor::new(&c, agent("desk"));
    let long = "word ".repeat(1_000);
    let id = task(&d, &long, "k-gv-0002");
    let it = work(&d, &id);
    let shown = it["fields"]["body"].as_str().unwrap();
    assert_eq!(shown.chars().count(), 1_500);
    assert_eq!(it["body_cut"], true, "{it}");
    let more = &it["body_more"];
    assert_eq!(more["tool"], "get");
    let whole = d.ok("get", more["arguments"].clone());
    assert_eq!(whole["items"][0]["fields"]["body"], long.as_str());
}

/// FT-896: `get` view history shows comments (and claims), as the history
/// tool does for the same item.
#[test]
fn the_history_view_shows_comments() {
    let c = core();
    let d = RecordingDoor::new(&c, agent("desk"));
    let id = task(&d, "b", "k-gv-0003");
    d.ok(
        "apply",
        json!({"ops":[{"op":"comment","id":id,"body":"started on the bench"}],
            "idempotency_key":"k-gv-0004"}),
    );
    let g = d.ok("get", json!({"ids":[id],"view":"history"}));
    let rows = g["items"][0]["history"].as_array().unwrap().clone();
    let c = rows
        .iter()
        .find(|r| r["op"] == "comment")
        .expect("a comment row");
    assert_eq!(c["body"], "started on the bench");
    // newest first, the comment is the newest
    assert_eq!(rows[0]["op"], "comment", "{g}");
    let h = d.ok("history", json!({"id":id}));
    let ops = |a: &[Value]| a.iter().map(|r| r["op"].clone()).collect::<Vec<_>>();
    assert_eq!(ops(&rows), ops(h["entries"].as_array().unwrap()));
}

/// FT-998: ids other tools hand out (cm-, LK-, rc-, cl-, J-) are not items;
/// get says where each one is read instead of "unknown id prefix".
#[test]
fn get_points_other_ids_to_where_they_are_read() {
    let c = core();
    let d = RecordingDoor::new(&c, agent("desk"));
    let id = task(&d, "b", "k-gv-0201");
    let g = d.ok(
        "get",
        json!({"ids":[id,"cm-12","LK-3","rc-5","cl-2","J-9"]}),
    );
    assert_eq!(g["items"].as_array().unwrap().len(), 1, "{g}");
    let inv = g["invalid_ids"].as_array().unwrap();
    let msg = |raw: &str| {
        inv.iter()
            .find(|r| r["id"] == raw)
            .map(|r| r["message"].as_str().unwrap().to_owned())
            .unwrap_or_else(|| panic!("{raw} not in invalid_ids: {g}"))
    };
    assert!(msg("cm-12").contains("comment"));
    assert!(msg("LK-3").contains("link"));
    assert!(msg("rc-5").contains("receipt"));
    assert!(msg("cl-2").contains("claim"));
    assert!(msg("J-9").contains("device"));
    // alone, the refusal says the same
    let (e, err) = d.call("get", json!({"ids":["cm-12"]}));
    assert!(err);
    assert!(e.to_string().contains("comment"), "{e}");
}
