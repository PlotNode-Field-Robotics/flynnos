//! Frictions in the two read tools, find and get (FT-1651, FT-1656,
//! FT-1663, FT-1664). Default plugins, synthetic data only.

use crate::common::{RecordingDoor, agent};
use disc_store_file::MemStore;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core};
use flynnos_platform::HomeZone;
use flynnos_tron::{Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;

fn core() -> Core<MemStore> {
    let zone = HomeZone::default();
    let plugins = flynnos_mcp::default_plugins(&zone).unwrap();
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

fn plan_apply(d: &RecordingDoor<'_>, ops: Value, key: &str) {
    let p = d.ok("plan", json!({"ops": ops}));
    d.ok(
        "apply",
        json!({"plan_id":p["plan_id"],"idempotency_key":key}),
    );
}

fn find(d: &RecordingDoor<'_>, q: Value) -> Value {
    let r = d.ok("find", json!({"queries": [q]}))["results"][0].clone();
    assert!(r.get("error").is_none(), "{r}");
    r
}

fn ids(r: &Value) -> Vec<String> {
    r["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["id"].as_str().unwrap().to_owned())
        .collect()
}

fn task(subject: &str) -> Value {
    json!({"op":"create","kind":"task","fields":{"subject":subject,"status":"todo"}})
}

/// FT-1651: a plain text search is for tickets; articles are counted, and
/// found by naming the kind. No warning for a field some rows lack when the
/// caller named no kinds.
#[test]
fn a_plain_text_search_leaves_articles_out_and_does_not_warn() {
    let c = core();
    let d = RecordingDoor::new(&c, agent("desk"));
    plan_apply(
        &d,
        json!([
            task("seal the pump"),
            {"op":"create","kind":"article","fields":{"title":"pump manual"}},
        ]),
        "k-mr-0001",
    );
    let r = find(&d, json!({"text":"pump","fields":["subject"]}));
    assert_eq!(ids(&r), ["FT-1"], "{r}");
    assert_eq!(r["other_kinds"], json!({"article": 1}), "{r}");
    assert!(
        !r["searched_kinds"]
            .as_array()
            .unwrap()
            .contains(&json!("article")),
        "{r}"
    );
    let r = find(&d, json!({"text":"pump","kinds":["article"]}));
    assert_eq!(ids(&r), ["CDX-1"], "{r}");
    // no text: the article is still listed, without a warning about subject
    let r = find(&d, json!({"fields":["subject"]}));
    assert!(ids(&r).contains(&"CDX-1".to_owned()), "{r}");
    assert!(r.get("warnings").is_none(), "{r}");
}

/// FT-1656 and FT-1664: `relates` is stored lower id first, so the links of
/// a later item point at it; both link filters still match them, and the
/// history view folds the run into one row.
#[test]
fn relates_matches_from_either_end_and_folds_in_history() {
    let c = core();
    let d = RecordingDoor::new(&c, agent("desk"));
    plan_apply(
        &d,
        json!([task("a"), task("b"), task("c"), task("d"), task("hub")]),
        "k-mr-0101",
    );
    let links: Vec<Value> = (1..=4)
        .map(|n| json!({"op":"link","from":"FT-5","type":"relates","to":format!("FT-{n}")}))
        .collect();
    plan_apply(&d, json!(links), "k-mr-0102");

    let all = ["FT-1", "FT-2", "FT-3", "FT-4"];
    let r = find(&d, json!({"filter":{"linked_from":"FT-5"}}));
    assert_eq!(ids(&r), all, "{r}");
    let r = find(&d, json!({"filter":{"link":"FT-5"}}));
    assert_eq!(ids(&r), all, "{r}");
    let r = find(&d, json!({"filter":{"link":"FT-1"}}));
    assert_eq!(ids(&r), ["FT-5"], "{r}");

    let g = d.ok("get", json!({"ids":["FT-5"],"view":"history"}));
    let item = &g["items"][0];
    let rows = item["history"].as_array().unwrap();
    let runs: Vec<&Value> = rows.iter().filter(|r| r["op"] == "link").collect();
    assert_eq!(runs.len(), 1, "{item}");
    assert_eq!(runs[0]["count"], 4, "{item}");
    assert_eq!(runs[0]["links"].as_array().unwrap().len(), 4, "{item}");
    assert_eq!(item["history_more"]["tool"], "history", "{item}");
    assert!(item.get("history_omitted").is_none(), "{item}");
    // the history tool still gives each one
    let h = d.ok("history", json!({"id":"FT-5"}));
    let n = h["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["op"] == "link")
        .count();
    assert_eq!(n, 4, "{h}");
}

/// FT-1663: the work view shows a kind's own fields and names the empty
/// ones.
#[test]
fn the_work_view_shows_a_bugs_own_fields_and_names_the_empty_ones() {
    let c = core();
    let d = RecordingDoor::new(&c, agent("desk"));
    plan_apply(
        &d,
        json!([{"op":"create","kind":"bug","fields":{
            "subject":"pump stalls","severity":"high","repro":"run it dry"}}]),
        "k-mr-0201",
    );
    let g = d.ok("get", json!({"ids":["FT-1"],"view":"work"}));
    let item = &g["items"][0];
    assert_eq!(item["fields"]["severity"], "high", "{item}");
    assert_eq!(item["fields"]["repro"], "run it dry", "{item}");
    assert_eq!(item["empty_fields"], json!(["repo"]), "{item}");
}
