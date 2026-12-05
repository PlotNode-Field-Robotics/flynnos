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
    .with_system(Arc::new(system))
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
