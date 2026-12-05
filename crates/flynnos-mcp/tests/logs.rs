//! logs.tail and logs.summary over I/O TOWER: read-only, filtered, followed
//! by cursor, within a byte budget, and never showing a secret.

use disc_store_file::MemStore;
use flynnos_items::Schema;
use flynnos_items::model::Actor;
use flynnos_items::schema::{FieldSpec, FieldType, KindSpec, LinkType, MASK};
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core, Ident};
use flynnos_tron::{Plugins, Tron, TronConfig};
use iotower::{Level, LogBus};
use serde_json::{Value, json};
use std::sync::Arc;

struct Assets(Vec<KindSpec>);

impl Schema for Assets {
    fn name(&self) -> &str {
        "logs-test/1"
    }
    fn kinds(&self) -> &[KindSpec] {
        &self.0
    }
    fn link_types(&self) -> &[LinkType] {
        &[]
    }
    fn summary_fields(&self) -> &[&str] {
        &["name"]
    }
}

struct T {
    core: Core<MemStore>,
    bus: Arc<LogBus>,
    clock: Arc<iotower::ManualClock>,
}

fn t(read_only: bool) -> T {
    let kind = KindSpec {
        name: "asset".into(),
        prefix: "AS".into(),
        parent_kinds: vec![],
        fields: vec![
            FieldSpec::new("name", FieldType::Text { max: 50 }, true, ""),
            FieldSpec::new(
                "serial",
                FieldType::Sensitive(Box::new(FieldType::Text { max: 40 })),
                false,
                "",
            ),
        ],
    };
    let tron = Tron::boot(
        MemStore::new(),
        Plugins::schema_only(Arc::new(Assets(vec![kind]))),
        TronConfig::default(),
        Arc::new(ManualClock::new(10_000_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    let clock = Arc::new(iotower::ManualClock::new(1_784_116_800_000));
    let bus = Arc::new(LogBus::new(iotower::Config::default(), clock.clone()));
    let core = Core::new(
        Arc::new(tron),
        Config {
            read_only,
            default_actor: None,
            time_zone: flynnos_platform::HomeZone::default(),
        },
    )
    .with_logs(bus.clone());
    T { core, bus, clock }
}

fn who() -> Ident {
    Ident {
        actor: Some(Actor {
            agent: "a".into(),
            session: "s".into(),
        }),
    }
}

impl T {
    fn call(&self, name: &str, args: Value) -> (Value, bool, String) {
        let r = self.core.call(name, args.as_object().cloned(), &who());
        let text = serde_json::to_value(&r.content).unwrap()[0]["text"]
            .as_str()
            .unwrap_or("")
            .to_owned();
        (
            r.structured_content.clone().unwrap_or(Value::Null),
            r.is_error.unwrap_or(false),
            text,
        )
    }
}

fn messages(sc: &Value) -> Vec<String> {
    sc["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["message"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn the_masks_agree() {
    assert_eq!(iotower::MASK, MASK);
}

#[test]
fn tail_filters_follows_and_shows_repeats_drops_and_pins() {
    let t = t(false);
    t.bus
        .log("usb", Level::Info, "usb device added", &[("port", "1-1")]);
    t.bus.log("arcade.power", Level::Warn, "brownout", &[]);
    t.bus.log("arcade.power", Level::Warn, "brownout", &[]);
    t.bus.log("tron", Level::Error, "batch failed", &[]);
    t.bus.log("usb", Level::Debug, "chatty", &[]);

    let (sc, err, text) = t.call("logs.tail", json!({}));
    assert!(!err, "{text}");
    assert_eq!(sc["feed"], "I/O TOWER");
    assert_eq!(sc["floor"], "info");
    assert_eq!(
        messages(&sc),
        ["usb device added", "brownout", "batch failed"]
    );
    let e = &sc["entries"];
    assert_eq!(e[0]["fields"]["port"], "1-1");
    assert_eq!(e[1]["count"], 2);
    assert_eq!(e[2]["pinned"], true);
    assert!(e[0]["t_local"].as_str().unwrap().contains("T"));

    let (sc, _, _) = t.call("logs.tail", json!({"sources": ["arcade"], "level": "warn"}));
    assert_eq!(messages(&sc), ["brownout"]);
    let (sc, _, _) = t.call("logs.tail", json!({"unacked": true}));
    assert_eq!(messages(&sc), ["batch failed"]);
    let (sc, _, _) = t.call("logs.tail", json!({"text": "DEVICE"}));
    assert_eq!(messages(&sc), ["usb device added"]);

    // follow with the cursor
    let (sc, _, _) = t.call("logs.tail", json!({}));
    let cursor = sc["cursor"].as_u64().unwrap();
    let (sc, _, _) = t.call("logs.tail", json!({"since": cursor}));
    assert!(messages(&sc).is_empty());
    t.clock.advance(1);
    t.bus
        .log("usb", Level::Info, "usb device removed", &[("port", "1-1")]);
    let (sc, _, _) = t.call("logs.tail", json!({"since": cursor}));
    assert_eq!(messages(&sc), ["usb device removed"]);

    // a bad source name or level is refused with its pointer
    let (sc, err, _) = t.call("logs.tail", json!({"sources": ["Bad Name"]}));
    assert!(err);
    assert_eq!(sc["error"]["argument"], "/sources/0");
    let (_, err, _) = t.call("logs.tail", json!({"level": "loud"}));
    assert!(err);
}

#[test]
fn a_flood_shows_one_dropped_line_and_the_budget_holds() {
    let t = t(false);
    for i in 0..400 {
        t.bus.log(
            "arcade.fan",
            Level::Info,
            &format!("rpm {i} {}", "x".repeat(100)),
            &[],
        );
    }
    let s = t.bus.summary();
    assert!(s.dropped > 0);
    let (sc, err, text) = t.call(
        "logs.tail",
        json!({"sources": ["arcade.fan"], "limit": 500, "max_bytes": 4000}),
    );
    assert!(!err, "{text}");
    assert!(text.len() <= 2 * 4000 + 500, "{}", text.len());
    assert_eq!(sc["truncated"], true);
    let last = sc["entries"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(last["dropped"].as_u64(), Some(s.dropped));
    assert!(last["message"].as_str().unwrap().contains("lines dropped"));

    // following within a budget moves the cursor back to the last row kept
    let (p1, _, _) = t.call(
        "logs.tail",
        json!({"since": 0, "limit": 500, "max_bytes": 4000}),
    );
    assert_eq!(p1["more"], true);
    let c1 = p1["cursor"].as_u64().unwrap();
    let (p2, _, _) = t.call(
        "logs.tail",
        json!({"since": c1, "limit": 500, "max_bytes": 4000}),
    );
    let first2 = p2["entries"][0]["seq"].as_u64().unwrap();
    let last1 = p1["entries"].as_array().unwrap().last().unwrap()["seq"]
        .as_u64()
        .unwrap();
    assert_eq!(first2, last1 + 1);
}

#[test]
fn summary_counts_per_source_and_level() {
    let t = t(false);
    t.bus.log("usb", Level::Info, "a", &[]);
    t.bus.log("usb", Level::Info, "a", &[]);
    t.bus.log("tron", Level::Error, "b", &[]);
    t.bus.log("tron", Level::Debug, "c", &[]);
    let (sc, err, _) = t.call("logs.summary", json!({}));
    assert!(!err);
    assert_eq!(sc["unacked"], 1);
    assert_eq!(sc["lines"], json!({"info": 2, "error": 1}));
    let tron = sc["sources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["source"] == "tron")
        .unwrap();
    assert_eq!(tron["below_floor"], 1);
    assert_eq!(tron["unacked"], 1);
    let (_, err, _) = t.call("logs.summary", json!({"x": 1}));
    assert!(err);
}

#[test]
fn no_secret_leaves_through_the_log_tools() {
    let t = t(false);
    t.bus.log(
        "plugin.sync",
        Level::Warn,
        "auth failed: Authorization: Bearer tok-SYNTHETIC-1 password=hunter2",
        &[
            ("api_token", "tok-SYNTHETIC-2"),
            ("serial", "SN-SYNTHETIC-3"),
            ("port", "1-1"),
        ],
    );
    let (_, err, text) = t.call("logs.tail", json!({}));
    assert!(!err);
    for secret in [
        "tok-SYNTHETIC-1",
        "hunter2",
        "tok-SYNTHETIC-2",
        "SN-SYNTHETIC-3",
    ] {
        assert!(!text.contains(secret), "{secret} leaked: {text}");
    }
    assert!(text.contains(MASK));
    assert!(text.contains("1-1"));
}

#[test]
fn log_tools_work_read_only_and_refused_calls_reach_the_feed_without_arguments() {
    let t = t(true);
    let (_, err, _) = t.call("logs.tail", json!({}));
    assert!(!err);
    // a refused write lands as one mcp line: tool, agent, code
    let (_, err, _) = t.call(
        "comment",
        json!({"id": "AS-1", "body": "secret body text", "idempotency_key": "k-12345678"}),
    );
    assert!(err);
    let (sc, _, text) = t.call("logs.tail", json!({"sources": ["mcp"]}));
    assert_eq!(messages(&sc), ["tool call refused"]);
    let f = &sc["entries"][0]["fields"];
    assert_eq!(f["tool"], "comment");
    assert_eq!(f["agent"], "a");
    assert_eq!(f["code"], "read_only");
    assert!(!text.contains("secret body text"));
    // log tool errors are not fed back into the feed
    let _ = t.call("logs.tail", json!({"level": "loud"}));
    let (sc, _, _) = t.call("logs.tail", json!({"sources": ["mcp"]}));
    assert_eq!(sc["entries"].as_array().unwrap().len(), 1);
}

#[test]
fn log_tools_are_deferred_found_on_the_second_page_and_callable() {
    use flynnos_mcp::deferred::CURSOR;
    use flynnos_mcp::server::list_page;
    let t = t(false);
    // not in the core profile, so not on the first page
    assert!(t.core.catalog.iter().all(|d| !d.name.starts_with("logs.")));
    let first = list_page(&t.core, None).unwrap();
    let names: Vec<String> = first.tools.iter().map(|x| x.name.to_string()).collect();
    assert!(!names.iter().any(|n| n.starts_with("logs.")), "{names:?}");
    assert_eq!(first.next_cursor.as_deref(), Some(CURSOR));
    // the deferred page has them, and it is the last page
    let second = list_page(&t.core, Some(CURSOR)).unwrap();
    let names: Vec<String> = second.tools.iter().map(|x| x.name.to_string()).collect();
    assert!(names.contains(&"logs.tail".to_string()));
    assert!(names.contains(&"logs.summary".to_string()));
    assert!(second.next_cursor.is_none());
    assert!(list_page(&t.core, Some("nope")).is_err());
    // named in the instructions, known and callable by name
    let ins = t.core.instructions();
    assert!(
        ins.contains("logs.tail") && ins.contains("logs.summary"),
        "{ins}"
    );
    for n in ["logs.tail", "logs.summary"] {
        assert!(t.core.knows(n));
        let (_, err, text) = t.call(n, json!({}));
        assert!(!err, "{n}: {text}");
    }
    // deferred tools meet the same bar as core ones
    for d in &t.core.deferred {
        assert_eq!(d.schema["additionalProperties"], json!(false), "{}", d.name);
        assert!(d.description.contains("Example"), "{}", d.name);
        assert!(d.read_only && !d.write, "{}", d.name);
        let tool = serde_json::to_value(d.to_tool()).unwrap();
        assert_eq!(tool["annotations"]["readOnlyHint"], json!(true));
    }
}
