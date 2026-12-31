//! `memory_breakdown` of `get @system` (FT-1913): counted from a synthetic
//! store.

use disc_store_file::MemStore;
use flynnos_items::TestSchema;
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_tron::{Plugins, Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;

fn core() -> Core<MemStore> {
    let tron = Tron::boot(
        MemStore::new(),
        Plugins::schema_only(Arc::new(TestSchema::default().with_capture())),
        TronConfig::default(),
        Arc::new(ManualClock::new(10_000_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    Core::new(
        Arc::new(tron),
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: HomeZone::default(),
        },
    )
}

fn who() -> Ident {
    Ident {
        actor: Some(Actor {
            agent: "a".into(),
            session: "a-s".into(),
        }),
        door: flynnos_sextant::Door::Local,
        scopes: None,
    }
}

fn call(c: &Core<MemStore>, tool: &str, args: Value) -> Value {
    let r = c.call(tool, args.as_object().cloned(), &who());
    let out = r.structured_content.unwrap_or(Value::Null);
    assert!(!r.is_error.unwrap_or(false), "{tool}: {out}");
    out
}

fn breakdown(c: &Core<MemStore>) -> Value {
    call(
        c,
        "get",
        json!({"ids": ["@system"], "fields": ["memory_breakdown"]}),
    )["items"][0]["fields"]["memory_breakdown"]
        .clone()
}

#[test]
fn counts_what_the_store_holds() {
    let c = core();
    call(
        &c,
        "apply",
        json!({"ops": [
            {"op": "capture", "title": "first synthetic note"},
            {"op": "capture", "title": "second synthetic note"},
        ], "idempotency_key": "k-memory-breakdown"}),
    );
    let m = breakdown(&c);
    let h = &m["holders"];
    assert_eq!(h["items"]["count"], 2, "{m}");
    assert!(h["items"]["bytes"].as_u64().unwrap() > 40, "{m}");
    assert!(h["ledger_records"]["count"].as_u64().unwrap() >= 1, "{m}");
    assert!(h["ledger_records"]["bytes"].as_u64().unwrap() > 0, "{m}");
    assert_eq!(h["journal_entries"]["count"], 1, "{m}");
    assert_eq!(h["idempotency_keys"]["count"], 1, "{m}");
    assert_eq!(
        h["comments"],
        json!({"count": 0, "bytes": 0, "heap_bytes": 0}),
        "{m}"
    );
    // memory is never less than the text it holds
    for name in [
        "ledger_records",
        "journal_entries",
        "items",
        "idempotency_keys",
    ] {
        let of = |k: &str| h[name][k].as_u64().unwrap();
        assert!(
            of("bytes") > 0 && of("heap_bytes") >= of("bytes"),
            "{name}: {m}"
        );
    }
    assert!(m["accounted_heap_bytes"].as_u64().unwrap() > 0, "{m}");
    assert_eq!(h["device_actions"]["count"], 0, "{m}");
    assert!(m["search_index"]["copies"].is_u64(), "{m}");
    if cfg!(target_os = "linux") {
        assert!(m["unexplained_bytes"].is_i64(), "{m}");
        assert!(m["process"]["resident_bytes"].as_u64().unwrap() > 0, "{m}");
    }
    if cfg!(all(target_os = "linux", target_env = "gnu")) {
        assert!(m["allocator"]["in_use_bytes"].as_u64().unwrap() > 0, "{m}");
    }
}

#[test]
fn the_count_is_kept_not_taken_on_every_read() {
    let c = core();
    assert_eq!(breakdown(&c)["holders"]["items"]["count"], 0);
    call(
        &c,
        "apply",
        json!({"ops": [{"op": "capture", "title": "a note"}], "idempotency_key": "k-memory-kept"}),
    );
    assert_eq!(breakdown(&c)["holders"]["items"]["count"], 0);
}

#[test]
fn a_plain_system_read_does_not_count() {
    // the count walks the ledger while writers wait (FT-1913)
    let c = core();
    for args in [
        json!({"ids": ["@system"]}),
        json!({"ids": ["@system"], "view": "full"}),
        json!({"ids": ["@system"], "fields": ["memory"]}),
    ] {
        let out = call(&c, "get", args.clone());
        assert!(
            out["items"][0]["fields"].get("memory_breakdown").is_none(),
            "{args}"
        );
    }
}
