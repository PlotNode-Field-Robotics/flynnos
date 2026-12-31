//! `get {"ids":["@system"]}`: RECOGNIZER's read-only status as a registry read
//! (F-023), on the fake ARCADE twin with an injected clock.

use disc_store_file::MemStore;
use flynnos_items::TestSchema;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::brief::BriefCfg;
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_sextant::card::{CardKey, Seed};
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
            human: false,
            default_actor: None,
            time_zone: HomeZone::default(),
        },
    )
    .with_system(Arc::new(system), false)
}

/// `get {"ids":["@system"], ...}`: (the whole result, the @system item's
/// fields, is_error).
fn get(c: &Core<MemStore>, extra: Value) -> (Value, Value, bool) {
    let mut args = json!({"ids": ["@system"]});
    for (k, v) in extra.as_object().unwrap() {
        args[k] = v.clone();
    }
    let r = c.call("get", args.as_object().cloned(), &Ident::default());
    let sc = r.structured_content.clone().unwrap_or(Value::Null);
    let fields = sc["items"][0]["fields"].clone();
    (sc, fields, r.is_error.unwrap_or(false))
}

#[test]
fn output_shape() {
    let now = Arc::new(AtomicU64::new(T0));
    let c = core(false, now.clone());
    let (sc, f, err) = get(&c, json!({"view": "full"}));
    assert!(!err, "{sc}");
    assert_eq!(sc["items"][0]["id"], "@system");
    assert_eq!(sc["items"][0]["kind"], "registry");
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
        "top_processes",
        "updates",
        "backup",
        "knowledge",
        "service_limits",
        "devices",
        "history",
        "collector",
    ] {
        assert!(f.get(k).is_some(), "missing {k} in {f}");
    }
    assert_eq!(f["component"], "recognizer");
    assert_eq!(f["source"], "fake");
    assert_eq!(f["at_ms"], T0);
    // The first read has one CPU sample, so no percentage yet.
    assert_eq!(f["cpu"]["pct"], Value::Null);
    assert_eq!(f["power"]["ok"], true);
    assert_eq!(f["power"]["since_boot"]["under_voltage"], true);
    assert_eq!(f["memory"]["total_bytes"], 8u64 << 30);
    assert!(f["os"]["name"].is_string());
    assert!(f["history"]["cpu_pct"].as_array().unwrap().is_empty());
    assert_eq!(f["collector"], "own");
    assert_eq!(f["history"]["window"]["cpu_pct"]["every_ms"], 2_000);

    // Two seconds later CPU is due again. The default view has no history.
    now.store(T0 + 2_000, Ordering::SeqCst);
    let (_, f, _) = get(&c, json!({}));
    assert_eq!(f["cpu"]["pct"], 18.0);
    assert!(f.get("history").is_none());
    // ages in seconds against the snapshot's own time, no epoch-ms (FT-898)
    assert!(f.get("collected_ms").is_none());
    assert_eq!(f["collected_age_s"]["cpu"], 0);
    assert_eq!(f["collected_age_s"]["os"], 2);
}

#[test]
fn view_and_fields_pick_history() {
    let c = core(false, Arc::new(AtomicU64::new(T0)));
    let (_, f, _) = get(&c, json!({"view": "history"}));
    assert!(f.get("history").is_some());
    let (_, f, _) = get(&c, json!({"view": "summary"}));
    assert!(f.get("history").is_none());
    let (_, f, _) = get(&c, json!({"fields": ["history", "temp"]}));
    let keys: Vec<&String> = f.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["history", "temp"]);
    let (_, f, _) = get(&c, json!({"fields": ["power"]}));
    assert_eq!(f.as_object().unwrap().len(), 1);
    assert_eq!(f["power"]["ok"], true);
}

#[test]
fn mixes_with_items_and_unknown_registries() {
    let c = core(true, Arc::new(AtomicU64::new(T0)));
    // Served in read-only mode, beside an unknown registry.
    let (sc, _, err) = get(&c, json!({"ids": ["@system", "@nope"]}));
    assert!(!err, "{sc}");
    assert_eq!(sc["items"].as_array().unwrap().len(), 1);
    assert_eq!(sc["not_found"], json!(["@nope"]));
    // Only unknown ones: not_found, like missing items.
    let (sc, _, err) = get(&c, json!({"ids": ["@nope"]}));
    assert!(err);
    assert_eq!(sc["error"]["code"], "not_found");
}

#[test]
fn byte_budget_drops_history_first() {
    let now = Arc::new(AtomicU64::new(T0));
    let c = core(false, now.clone());
    // Fill the sparklines a little.
    for i in 0..30 {
        now.store(T0 + i * 2_000, Ordering::SeqCst);
        get(&c, json!({}));
    }
    let (full, f, _) = get(&c, json!({"view": "full"}));
    assert!(f.get("history").is_some());
    assert!(full.get("truncated").is_none());
    let full_len = full.to_string().len();
    let (sc, f, err) = get(&c, json!({"view": "full", "max_bytes": full_len - 100}));
    assert!(!err, "{sc}");
    assert!(f.get("history").is_none(), "history dropped over budget");
    assert!(f.get("cpu").is_some(), "the values stay");
    assert_eq!(sc["truncated"], true);
    assert_eq!(sc["partial_ids"], json!(["@system"]));
    assert!(sc["narrow"].is_object());
    // cost_hint works as for items.
    let (sc, _, _) = get(&c, json!({"cost_hint": true}));
    assert!(sc["cost"]["bytes"].as_u64().unwrap() > 0);
}

#[test]
fn devices_are_counted_for_callers_who_may_read_them() {
    use flynnos_auth::ScopeSet;
    use flynnos_devices::fake::FakeDevice;
    use flynnos_devices::{Hub, NoCredentials, parse_devices};
    use flynnos_items::model::Actor;

    let now = Arc::new(AtomicU64::new(T0));
    // no hub: none configured
    let c = core(false, now.clone());
    let (_, f, _) = get(&c, json!({}));
    assert_eq!(f["devices"], json!({"configured": 0, "listed": 0}));

    let hub = Arc::new(
        Hub::new(
            vec![Arc::new(FakeDevice::new())],
            parse_devices("[[device]]\nid = \"lab\"\nplugin = \"fake\"\n[device.ssh]\nhost = \"lab.example\"\n")
                .unwrap(),
            Arc::new(NoCredentials),
        )
        .unwrap(),
    );
    let c = core(false, now).with_devices(hub);
    let (_, f, _) = get(&c, json!({}));
    assert_eq!(f["devices"], json!({"configured": 1, "listed": 0}));

    // a remote caller without devices:read gets null, never a count
    let who = Ident {
        actor: Some(Actor {
            agent: "remote-claude".into(),
            session: "g0123456789ab.s1".into(),
        }),
        door: flynnos_sextant::Door::Local,
        scopes: Some(ScopeSet::parse("flynnos:read").unwrap()),
    };
    let r = c.call(
        "get",
        json!({"ids": ["@system"]}).as_object().cloned(),
        &who,
    );
    let f = r.structured_content.unwrap()["items"][0]["fields"].clone();
    assert_eq!(f["devices"], Value::Null);
}

#[test]
fn brief_says_when_the_service_is_close_to_a_limit() {
    use recognizer::limits::{Limit, ServiceLimits};

    let health = |tasks: u64, shared: bool, args: Value| {
        let mut source = FakeSource::arcade();
        source.limits = Some(ServiceLimits {
            tasks_current: Some(tasks),
            tasks_max: Some(Limit::At(64)),
            ..Default::default()
        });
        let system = Arc::new(SystemStatus::new(
            Box::new(source),
            Schedule::default(),
            Arc::new(|| T0),
        ));
        system.refresh();
        let mut cfg = BriefCfg::default();
        cfg.card_key = Some(Arc::new(
            CardKey::from_seed(&Seed::from_bytes([7; 32])).unwrap(),
        ));
        let c = core(false, Arc::new(AtomicU64::new(T0)))
            .with_system(system, shared)
            .with_brief_cfg(cfg);
        let r = c.call("brief", args.as_object().cloned(), &Ident::default());
        r.structured_content.unwrap()["health"].clone()
    };
    let line = "FlynnOS is using 52 of 64 tasks: close to its limit";
    assert!(
        health(52, true, json!({}))["why"]
            .to_string()
            .contains(line)
    );
    assert!(
        !health(39, true, json!({}))["why"]
            .to_string()
            .contains("close to its limit")
    );
    // a session-only brief sends health for the line alone
    let h = health(52, true, json!({"mode": "session"}));
    assert_eq!(h["safe"], "yes", "{h}");
    assert_eq!(h["why"], json!([line]));
    // a server with its own collector says nothing about FlynnOS
    assert!(
        !health(52, false, json!({}))["why"]
            .to_string()
            .contains(line)
    );
}
