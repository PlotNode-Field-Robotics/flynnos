//! FT-1030: the Codex landing through the real runner and TRON, below the
//! HTTP layer. An agent writes two articles; the landing has a card for each,
//! newest first, unchecked until Flynn reads one from the Portal; the search
//! finds an article by its words and filters. Synthetic data only.

use super::*;
use crate::portal_codex::StoreCodex;
use disc_store_file::MemStore;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_platform::HomeZone;
use flynnos_portal_api::CodexSource;
use flynnos_tron::interim::Done;
use flynnos_tron::{Tron, TronConfig};

const NOW: i64 = 1_800_000_000_000;
const SESSION: &str = "portal:s-codex-1";

// the file is a `#[cfg(test)]` module of portal.rs, but TRON's one-writer
// scan reads each file alone, so the kernel boot is marked here too
#[cfg(test)]
fn rig() -> TronCommands<MemStore> {
    let tron = Tron::boot(
        MemStore::new(),
        flynnos_mcp::default_plugins(&HomeZone::default()).unwrap(),
        TronConfig::default(),
        Arc::new(ManualClock::new(NOW)),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    TronCommands {
        core: Arc::new(Core::new(
            Arc::new(tron),
            flynnos_mcp::Config {
                read_only: false,
                human: false,
                default_actor: None,
                time_zone: HomeZone::default(),
            },
        )),
    }
}

/// The envelope the web app sends, run as the signed-in person.
fn send(c: &TronCommands<MemStore>, body: Value) -> CommandReply {
    let env = CommandEnvelope::parse(body.to_string().as_bytes()).unwrap();
    c.run_as("flynn", SESSION, env)
}

/// An agent's plan and apply, straight through TRON (the MCP door).
fn agent_run(c: &TronCommands<MemStore>, ops: Value, key: &str) {
    let who = Principal::mcp("helper-a", "s-agent-1");
    let tron = &c.core.tron;
    let p = tron
        .plan(&who, &ops, None)
        .unwrap_or_else(|r| panic!("{:?}", r.problems));
    match tron.apply(&who, p.n, key) {
        Ok(Done::Applied(_)) => {}
        other => panic!("{other:?}"),
    }
}

fn landing(c: &TronCommands<MemStore>, q: Option<&str>) -> Value {
    StoreCodex::new(c.core.tron.reader()).landing(q)
}

fn ids(l: &Value) -> Vec<String> {
    l["cards"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["id"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn every_article_has_a_card_and_the_search_finds_one() {
    let c = rig();
    // an empty Codex: no cards, never a made-up one
    let l = landing(&c, None);
    assert_eq!(l["count"], 0);
    assert_eq!(l["cards"], json!([]));

    agent_run(
        &c,
        json!([{"op": "create", "kind": "article", "fields": {
            "title": "Synthetic inverter notes", "type": "reference", "area": "solar.inverter",
            "body": "The synthetic inverter takes 500 V at most.", "tags": ["solar"],
            "claims": [{"text": "Max input is 500 V", "mark": "source-says", "source": "manual p. 4"}]}}]),
        "k-cdx-0001",
    );
    agent_run(
        &c,
        json!([{"op": "create", "kind": "article", "fields": {
            "title": "Synthetic bench meter", "type": "reference", "area": "lab",
            "body": "A meter on the bench."}}]),
        "k-cdx-0002",
    );

    let l = landing(&c, None);
    assert_eq!(l["count"], 2);
    // newest change first
    assert_eq!(ids(&l), ["CDX-2", "CDX-1"]);
    let one = &l["cards"][1];
    assert_eq!(one["title"], "Synthetic inverter notes");
    assert_eq!(one["area"], "solar.inverter");
    assert_eq!(one["tags"], json!(["solar"]));
    assert_eq!(one["claims"][0]["mark"], "source-says");
    assert_eq!(one["hero"], Value::Null);
    assert_eq!(one["photos"], 0);
    assert_eq!(one["by"], "helper-a");
    // an agent wrote it and Flynn has not read it
    assert_eq!(one["review"], "unchecked");
    assert!(l.get("search").is_none());

    // Flynn reads CDX-1 in the Portal: that card is checked
    let v = one["v"].as_str().unwrap().to_owned();
    let p = send(
        &c,
        json!({"v": 1, "mode": "plan", "idempotency_key": "k-rev-0001-p",
            "ops": [{"op": "review_article", "id": "CDX-1", "expected_version": v}]}),
    );
    assert_eq!(p.status, StatusCode::OK, "{}", p.body);
    let plan_id = p.body["plan_id"].as_str().unwrap().to_owned();
    let r = send(
        &c,
        json!({"v": 1, "mode": "apply", "idempotency_key": "k-rev-0001", "plan_id": plan_id}),
    );
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let l = landing(&c, None);
    let card = |id: &str| {
        l["cards"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["id"] == id)
            .unwrap()
            .clone()
    };
    assert_eq!(card("CDX-1")["review"], "checked");
    assert_eq!(card("CDX-2")["review"], "unchecked");

    // the search: words and a filter, hits only for articles with a card
    let l = landing(&c, Some("inverter tag:solar"));
    let s = &l["search"];
    assert_eq!(s["count"], 1, "{s}");
    assert_eq!(s["hits"][0]["id"], "CDX-1");
    assert_eq!(l["count"], 2, "the cards stay whole; the page narrows them");
    let l = landing(&c, Some("nothing-matches-this"));
    assert_eq!(l["search"]["hits"], json!([]));
}
