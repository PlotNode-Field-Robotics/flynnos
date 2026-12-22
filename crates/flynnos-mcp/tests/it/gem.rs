//! `get @gem` and `get @gem/<kind>/<slug>`: the GEM pages over the existing
//! `get` tool (U-3, #78).

use disc_store_file::MemStore;
use flynnos_items::TestSchema;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_tron::{Plugins, Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;

fn core() -> Core<MemStore> {
    let tron = Tron::boot(
        MemStore::new(),
        Plugins::schema_only(Arc::new(TestSchema::default())),
        TronConfig::default(),
        Arc::new(ManualClock::new(10_000_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    Core::new(
        Arc::new(tron),
        Config {
            read_only: true,
            human: false,
            default_actor: None,
            time_zone: HomeZone::default(),
        },
    )
}

fn get(c: &Core<MemStore>, args: Value) -> (Value, bool) {
    let r = c.call("get", args.as_object().cloned(), &Ident::default());
    (
        r.structured_content.unwrap_or(Value::Null),
        r.is_error.unwrap_or(false),
    )
}

#[test]
fn the_index_and_a_page_are_read_with_get() {
    let c = core();
    // the index of ~230 pages is bigger than the default budget: ask for more
    let (sc, err) = get(&c, json!({"ids": ["@gem"], "max_bytes": 200000}));
    assert!(!err, "{sc}");
    let f = &sc["items"][0]["fields"];
    assert_eq!(sc["items"][0]["id"], "@gem");
    assert_eq!(sc["items"][0]["kind"], "registry");
    assert!(f["count"].as_u64().unwrap() > 100);
    let row = &f["pages"][0];
    for k in ["kind", "slug", "id", "summary", "stub"] {
        assert!(row.get(k).is_some(), "{k} in {row}");
    }
    let (kind, slug) = (row["kind"].as_str().unwrap(), row["slug"].as_str().unwrap());
    let id = format!("@gem/{kind}/{slug}");
    let (sc, err) = get(&c, json!({"ids": [id]}));
    assert!(!err, "{sc}");
    assert_eq!(sc["items"][0]["fields"]["id"], row["id"]);
    assert!(sc["items"][0]["fields"]["body"].is_string());
}

#[test]
fn several_pages_one_call_and_unknown_ones_are_named() {
    let c = core();
    let (sc, err) = get(
        &c,
        json!({"ids": ["@gem/mcp-tool/get", "@gem/mcp-tool/nope", "@gem/registry/devices"]}),
    );
    assert!(!err, "{sc}");
    assert_eq!(sc["items"].as_array().unwrap().len(), 2);
    assert_eq!(sc["not_found"], json!(["@gem/mcp-tool/nope"]));
    // fields picks top-level keys, as for the other registries
    let (sc, _) = get(
        &c,
        json!({"ids": ["@gem/mcp-tool/get"], "fields": ["summary"]}),
    );
    let f = sc["items"][0]["fields"].as_object().unwrap();
    assert_eq!(f.keys().collect::<Vec<_>>(), ["summary"]);
}

#[test]
fn a_small_budget_omits_pages_and_says_which() {
    let c = core();
    let ids: Vec<String> = (0..4)
        .map(|_| "@gem/mcp-tool/get".to_string())
        .chain(["@gem/mcp-tool/plan".to_string()])
        .collect();
    let (sc, err) = get(&c, json!({"ids": ids, "max_bytes": 500}));
    assert!(!err, "{sc}");
    assert_eq!(sc["truncated"], true);
    assert!(!sc["omitted_ids"].as_array().unwrap().is_empty());
}
