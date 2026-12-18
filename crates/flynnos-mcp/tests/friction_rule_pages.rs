//! FT-976: the rule a refusal names (gem "rules/<id>") can be read, by
//! @rule/<id> or by the gem pointer itself. Synthetic data only.

mod common;

use common::{RecordingDoor, agent};
use disc_store_file::MemStore;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core};
use flynnos_platform::HomeZone;
use flynnos_tron::{Tron, TronConfig};
use serde_json::json;
use std::sync::Arc;

/// The tickets plugins, so the ticket rules (TK-...) are live.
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

#[test]
fn a_rule_reads_by_its_id_and_its_gem_pointer() {
    let core = core();
    let a = RecordingDoor::new(&core, agent("a"));
    let ids = ["@rule/TK-001", "@gem/rules/TK-001"];
    let g = a.ok("get", json!({"ids": ids}));
    let items = g["items"].as_array().unwrap();
    assert_eq!(items.len(), 2, "{g}");
    for it in items {
        assert_eq!(it["fields"]["rule"], "TK-001", "{g}");
        assert!(
            it["fields"]["says"].as_str().is_some_and(|s| !s.is_empty()),
            "{g}"
        );
    }
    // a bare rule id says how to read it
    let (sc, err) = a.call("get", json!({"ids":["TK-001"]}));
    assert!(err, "{sc}");
    assert!(sc.to_string().contains("@rule/TK-001"), "{sc}");
}

/// FT-976: a rule that is not a CLU rule reads too, by its item id or its
/// code; an id that is neither stays not found.
#[test]
fn a_rule_record_reads_by_item_id_and_by_code() {
    let zone = HomeZone::default();
    let tron = Tron::boot(
        MemStore::new(),
        flynnos_mcp::default_plugins(&zone).unwrap(),
        TronConfig::default(),
        Arc::new(ManualClock::new(1_796_472_000_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    let core = Core::new(
        Arc::new(tron),
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: zone,
        },
    );
    let a = RecordingDoor::new(&core, agent("a"));
    let p = a.ok(
        "plan",
        json!({"ops":[{"op":"create","kind":"rule","fields":{
            "code":"RULE-Z-01","group":"S","text":"synthetic rule text",
            "strength":"must","scope":"all","decisions":["F-069.3"]}}]}),
    );
    let pid = p["plan_id"].as_str().unwrap().to_owned();
    let ap = a.ok(
        "apply",
        json!({"plan_id": pid, "idempotency_key": "k-rule-0001"}),
    );
    let id = ap["mws"]["items"][0]["id"].as_str().unwrap().to_owned();
    for want in [id.as_str(), "RULE-Z-01"] {
        let g = a.ok("get", json!({"ids": [format!("@rule/{want}")]}));
        let it = &g["items"][0];
        assert_eq!(it["id"], json!(id), "{g}");
        assert_eq!(it["fields"]["code"], json!("RULE-Z-01"), "{g}");
    }
    let (g, _) = a.call("get", json!({"ids": ["@rule/RULE-Z-99"]}));
    assert!(g.to_string().contains("not_found"), "{g}");
}

/// FT-976 leftovers: a bare @rule lists the rules, @gem/<kind> lists one
/// kind of page, @gem/search/<words> finds pages.
#[test]
fn rules_and_gem_pages_list_and_search() {
    let core = core();
    let a = RecordingDoor::new(&core, agent("a"));
    let g = a.ok("get", json!({"ids":["@rule"]}));
    let f = &g["items"][0]["fields"];
    let clu = f["clu_rules"].as_array().expect("clu_rules");
    assert!(
        clu.iter()
            .any(|r| r["id"] == "TK-001" && r["read"] == "@rule/TK-001"),
        "{g}"
    );
    assert!(f["rule_records"].is_array(), "{g}");
    let g = a.ok("get", json!({"ids":["@gem/mcp-tool"]}));
    let f = &g["items"][0]["fields"];
    assert!(f["count"].as_u64().unwrap() > 1, "{g}");
    assert!(
        f["pages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["id"] == "@gem/mcp-tool/get"),
        "{g}"
    );
    let g = a.ok("get", json!({"ids":["@gem/search/plan+apply"]}));
    assert!(
        g["items"][0]["fields"]["count"].as_u64().unwrap() >= 1,
        "{g}"
    );
    // a kind that does not exist is not found, as before
    let (sc, err) = a.call("get", json!({"ids":["@gem/no-such-kind"]}));
    assert!(err, "{sc}");
}

fn full_core() -> Core<MemStore> {
    let zone = HomeZone::default();
    let tron = Tron::boot(
        MemStore::new(),
        flynnos_mcp::default_plugins(&zone).unwrap(),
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

/// FT-1064 point 5: a move onto a closed ticket's child stays refused, says
/// why, and offers the exact reopen call.
#[test]
fn a_change_to_a_closed_ticket_names_the_reopen_call() {
    let core = full_core();
    let a = RecordingDoor::new(&core, agent("a"));
    let p = a.ok(
        "plan",
        json!({"ops":[
            {"op":"create","kind":"task","as":"$t","fields":{"subject":"synthetic done work"}},
            {"op":"create","kind":"epic","as":"$e","fields":{"subject":"synthetic epic"}}
        ]}),
    );
    let ap = a.ok(
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "k-cl-open-1"}),
    );
    let ids: Vec<String> = ap["data"]["created_ids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap().to_owned())
        .collect();
    let (task, epic) = (ids[0].clone(), ids[1].clone());
    let v = a.ok("get", json!({"ids":[task]}))["items"][0]["v"].clone();
    a.ok(
        "apply",
        json!({"ops":[{"op":"close","id":task,"expected_version":v}],"idempotency_key":"k-cl-open-2"}),
    );
    let v = a.ok("get", json!({"ids":[task]}))["items"][0]["v"].clone();
    let (sc, err) = a.call(
        "plan",
        json!({"ops":[{"op":"move","id":task,"expected_version":v,"parent":epic}]}),
    );
    assert!(err, "{sc}");
    let text = sc.to_string();
    assert!(text.contains("keeps its close time and resolution"), "{sc}");
    let next = &sc["error"]["legal_next"][0];
    assert_eq!(next["tool"], "plan", "{sc}");
    assert_eq!(next["args"]["ops"][0]["op"], "reopen", "{sc}");
    assert_eq!(next["args"]["ops"][0]["id"], json!(task), "{sc}");
    assert_eq!(next["args"]["ops"][0]["expected_version"], v, "{sc}");
}

/// FT-1073 point 4: the read of a blocked ticket shows the lane of its
/// blocker, and the blocker's read says what it blocks.
#[test]
fn a_blocking_bugs_lane_shows_in_the_read() {
    let core = full_core();
    let a = RecordingDoor::new(&core, agent("a"));
    let p = a.ok(
        "plan",
        json!({"ops":[
            {"op":"create","kind":"task","as":"$t","fields":{"subject":"synthetic blocked task"}},
            {"op":"create","kind":"bug","as":"$b","fields":{"subject":"synthetic blocking bug"}},
            {"op":"link","from":"$b","type":"blocks","to":"$t"}
        ]}),
    );
    let ap = a.ok(
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "k-bl-lane-1"}),
    );
    let ids: Vec<String> = ap["data"]["created_ids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap().to_owned())
        .collect();
    let (task, bug) = (ids[0].clone(), ids[1].clone());
    let g = a.ok("get", json!({"ids":[task],"view":"work"}));
    let lane = g["items"][0]["blocker_lanes"][&bug].as_str();
    assert!(lane.is_some_and(|l| !l.is_empty()), "{g}");
    let g = a.ok("get", json!({"ids":[bug],"view":"work"}));
    assert_eq!(g["items"][0]["blocks_open"], json!([task]), "{g}");
}
