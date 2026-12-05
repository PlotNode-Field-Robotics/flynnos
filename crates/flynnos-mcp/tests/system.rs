//! `system.status`: RECOGNIZER's read-only status through the MCP core, on the
//! fake ARCADE twin with an injected clock.

use disc_store_file::MemStore;
use flynnos_items::TestSchema;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_tron::{Plugins, Tron, TronConfig};
use recognizer::schedule::Schedule;
use recognizer::{FakeSource, SystemStatus};
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

const T0: u64 = 1_800_000_000_000;

fn core(read_only: bool, now: Arc<AtomicU64>) -> Core<MemStore> {
    let tron = Tron::boot(
        MemStore::new(),
        Plugins::schema_only(Arc::new(TestSchema::default())),
        TronConfig::default(),
        Arc::new(ManualClock::new(10_000_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    let system = SystemStatus::new(
        Box::new(FakeSource::arcade()),
        Schedule::default(),
        Arc::new(move || now.load(Ordering::SeqCst)),
    );
    Core::new(
        Arc::new(tron),
        Config {
            read_only,
            default_actor: None,
            time_zone: HomeZone::default(),
        },
    )
    .with_system(Arc::new(system), false)
}

fn call(c: &Core<MemStore>, args: Value) -> (Value, bool) {
    let r = c.call(
        "system.status",
        args.as_object().cloned(),
        &Ident::default(),
    );
    (
        r.structured_content.clone().unwrap_or(Value::Null),
        r.is_error.unwrap_or(false),
    )
}

#[test]
fn output_shape() {
    let now = Arc::new(AtomicU64::new(T0));
    let c = core(false, now.clone());
    let (sc, err) = call(&c, json!({}));
    assert!(!err, "{sc}");
    for k in [
        "component",
        "source",
        "at_ms",
        "cpu",
        "memory",
        "disk",
        "temp",
        "power",
        "uptime_s",
        "os",
        "net",
        "failed_units",
        "clock",
        "collected_ms",
        "not_collected",
        "history",
        "collector",
    ] {
        assert!(sc.get(k).is_some(), "missing {k} in {sc}");
    }
    assert_eq!(sc["component"], "recognizer");
    assert_eq!(sc["source"], "fake");
    assert_eq!(sc["at_ms"], T0);
    // The first call has one CPU sample, so no percentage yet.
    assert_eq!(sc["cpu"]["pct"], Value::Null);
    assert_eq!(sc["power"]["ok"], true);
    assert_eq!(sc["power"]["since_boot"]["under_voltage"], true);
    assert_eq!(sc["memory"]["total_bytes"], 8u64 << 30);
    assert!(sc["os"]["name"].is_string());
    assert!(sc["history"]["cpu_pct"].as_array().unwrap().is_empty());
    assert_eq!(sc["collector"], "own");
    assert_eq!(sc["history"]["window"]["cpu_pct"]["every_ms"], 2_000);

    // Two seconds later CPU is due again and has a percentage.
    now.store(T0 + 2_000, Ordering::SeqCst);
    let (sc, _) = call(&c, json!({"history": false}));
    assert_eq!(sc["cpu"]["pct"], 18.0);
    assert!(sc.get("history").is_none());
    assert_eq!(sc["collected_ms"]["cpu"], T0 + 2_000);
    assert_eq!(sc["collected_ms"]["os"], T0);
}

#[test]
fn is_read_only_and_strict() {
    let c = core(true, Arc::new(AtomicU64::new(T0)));
    let def = c
        .catalog
        .iter()
        .find(|d| d.name == "system.status")
        .unwrap();
    assert!(def.read_only && !def.write && !def.destructive);
    // Served in read-only mode too.
    let (_, err) = call(&c, json!({}));
    assert!(!err);
    let (sc, err) = call(&c, json!({"bogus": 1}));
    assert!(err);
    assert_eq!(sc["error"]["code"], "invalid_argument");
    let (_, err) = call(&c, json!({"history": "yes"}));
    assert!(err);
}

#[test]
fn deferred_discoverable_and_callable() {
    use flynnos_mcp::tools::{DEFERRED_META_KEY, search};
    let c = core(false, Arc::new(AtomicU64::new(T0)));
    let def = c
        .catalog
        .iter()
        .find(|d| d.name == "system.status")
        .unwrap();
    assert!(
        def.deferred(),
        "system.status is a deferred tool (tickets-spec 8.1)"
    );
    // The core tools stay always loaded.
    for name in ["brief", "find", "get", "plan", "apply", "comment"] {
        let d = c.catalog.iter().find(|d| d.name == name).unwrap();
        assert!(!d.deferred(), "{name} must stay always loaded");
        assert!(
            serde_json::to_value(d.to_tool())
                .unwrap()
                .get("_meta")
                .is_none()
        );
    }
    // Listed, with the defer marker in _meta.
    let listed = serde_json::to_value(def.to_tool()).unwrap();
    assert_eq!(listed["name"], "system.status");
    assert_eq!(listed["_meta"][DEFERRED_META_KEY], true);
    assert_eq!(listed["annotations"]["readOnlyHint"], true);
    // Found by tool search on its name or on what it reports.
    for q in [
        "system.status",
        "system status",
        "SoC temperature",
        "under-voltage power flags",
        "failed systemd units",
    ] {
        let hits: Vec<&str> = search(&c.catalog, q).iter().map(|d| d.name).collect();
        assert!(hits.contains(&"system.status"), "{q:?} found {hits:?}");
    }
    assert!(search(&c.catalog, "no such zebra tool").is_empty());
    // Callable once found.
    let found = search(&c.catalog, "system status")[0].name;
    let (sc, err) = call_named(&c, found, json!({"history": false}));
    assert!(!err, "{sc}");
    assert_eq!(sc["source"], "fake");
}

fn call_named(c: &Core<MemStore>, name: &str, args: Value) -> (Value, bool) {
    let r = c.call(name, args.as_object().cloned(), &Ident::default());
    (
        r.structured_content.clone().unwrap_or(Value::Null),
        r.is_error.unwrap_or(false),
    )
}

#[test]
fn byte_budget_and_cost_hint() {
    let now = Arc::new(AtomicU64::new(T0));
    let c = core(false, now.clone());
    // Fill the sparklines a little.
    for i in 0..30 {
        now.store(T0 + i * 2_000, Ordering::SeqCst);
        call(&c, json!({}));
    }
    let (full, _) = call(&c, json!({}));
    let full_len = full.to_string().len();
    assert!(full.get("truncated").is_none());
    // A budget that cannot fit the history drops it and says how to narrow.
    let (sc, err) = call(&c, json!({"max_bytes": full_len}));
    assert!(!err, "{sc}");
    assert!(sc.get("history").is_none());
    assert_eq!(sc["truncated"], true);
    assert_eq!(sc["narrow"]["argument"], "history");
    assert!(sc.to_string().len() <= full_len);
    // Too small even for the values: refused with the minimum.
    let (sc, err) = call(&c, json!({"max_bytes": 500}));
    assert!(err);
    assert_eq!(sc["error"]["code"], "invalid_argument");
    assert!(sc["error"]["minimum_max_bytes"].as_u64().unwrap() > 500);
    assert_eq!(sc["error"]["argument_errors"][0]["argument"], "/max_bytes");
    // cost_hint reports the size and the cheaper way to ask.
    let (sc, _) = call(&c, json!({"cost_hint": true}));
    assert!(sc["cost"]["bytes"].as_u64().unwrap() > 0);
    assert_eq!(sc["cost"]["cheaper"][0]["argument"], "history");
    let cheaper = sc["cost"]["cheaper"][0]["approx_tokens"].as_u64().unwrap();
    assert!(cheaper < sc["cost"]["approx_tokens"].as_u64().unwrap());
}
