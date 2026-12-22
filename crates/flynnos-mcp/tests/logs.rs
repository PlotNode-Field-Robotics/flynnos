//! The log feed (I/O TOWER) through the existing tools (F-023): `find
//! {view:"logs"}` is the tail, `get {ids:["@logs"]}` the summary. Read-only,
//! filtered, followed by cursor, within a byte budget, never showing a secret.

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
            human: false,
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
        door: flynnos_sextant::Door::Local,
        scopes: None,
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

/// One logs query through find (find takes a list of queries). Returns the
/// query's result (or its error) and whether it was refused.
fn flog(t: &T, mut q: Value) -> (Value, bool, String) {
    let mut call = json!({});
    if let Some(m) = q.as_object_mut().and_then(|m| m.remove("max_bytes")) {
        call["max_bytes"] = m;
    }
    call["queries"] = json!([q]);
    let (sc, err, text) = t.call("find", call);
    if err {
        return (sc, true, text);
    }
    let r = sc["results"][0].clone();
    if r.get("error").is_some() {
        return (json!({"error": r["error"]}), true, text);
    }
    (r, false, text)
}

fn tail(t: &T, filter: Value) -> (Value, bool, String) {
    flog(t, json!({"view": "logs", "filter": filter}))
}

#[test]
fn the_masks_agree() {
    assert_eq!(iotower::MASK, MASK);
}

#[test]
fn find_logs_filters_follows_and_shows_repeats_drops_and_pins() {
    let t = t(false);
    t.bus
        .log("usb", Level::Info, "usb device added", &[("port", "1-1")]);
    t.bus.log("arcade.power", Level::Warn, "brownout", &[]);
    t.bus.log("arcade.power", Level::Warn, "brownout", &[]);
    t.bus.log("tron", Level::Error, "batch failed", &[]);
    t.bus.log("usb", Level::Debug, "chatty", &[]);

    let (sc, err, text) = tail(&t, json!({}));
    assert!(!err, "{text}");
    assert_eq!(sc["view"], "logs");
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
    assert!(e[0]["t_local"].as_str().unwrap().contains('T'));

    let (sc, _, _) = tail(&t, json!({"source": "arcade", "level": "warn"}));
    assert_eq!(messages(&sc), ["brownout"]);
    let (sc, _, _) = tail(&t, json!({"source": ["usb", "tron"]}));
    assert_eq!(messages(&sc), ["usb device added", "batch failed"]);
    let (sc, _, _) = tail(&t, json!({"unacked": true}));
    assert_eq!(messages(&sc), ["batch failed"]);
    let (sc, _, _) = tail(&t, json!({"text": "DEVICE"}));
    assert_eq!(messages(&sc), ["usb device added"]);
    let (sc, _, _) = flog(&t, json!({"view": "logs", "text": "device"}));
    assert_eq!(messages(&sc), ["usb device added"]);
    let (sc, _, _) = flog(&t, json!({"view": "logs", "count_only": true}));
    assert_eq!(sc["count"], 3);

    // follow with the cursor
    let (sc, _, _) = tail(&t, json!({}));
    let cursor = sc["cursor"].as_u64().unwrap();
    let (sc, _, _) = tail(&t, json!({"since": cursor}));
    assert!(messages(&sc).is_empty());
    t.clock.advance(1);
    t.bus
        .log("usb", Level::Info, "usb device removed", &[("port", "1-1")]);
    let (sc, _, _) = tail(&t, json!({"since": cursor}));
    assert_eq!(messages(&sc), ["usb device removed"]);

    // in a batch, a logs query answers beside an items query
    let (sc, err, text) = t.call(
        "find",
        json!({"queries": [{"view": "logs", "filter": {"source": "tron"}}, {"count_only": true}]}),
    );
    assert!(!err, "{text}");
    assert_eq!(sc["results"][0]["entries"][0]["message"], "batch failed");

    // bad arguments are refused with their pointer
    for (args, ptr) in [
        (
            json!({"view": "logs", "filter": {"source": "Bad Name"}}),
            "/filter/source/0",
        ),
        (
            json!({"view": "logs", "filter": {"level": "loud"}}),
            "/filter/level",
        ),
        (
            json!({"view": "logs", "filter": {"since": "x"}}),
            "/filter/since",
        ),
        (
            json!({"view": "logs", "filter": {"status": "doing"}}),
            "/filter/status",
        ),
        (json!({"view": "logs", "kinds": ["task"]}), "/kinds"),
    ] {
        let (sc, err, _) = flog(&t, args.clone());
        assert!(err, "{args}");
        // inside a find list, pointers start at the query
        assert_eq!(
            sc["error"]["argument_errors"][0]["argument"],
            format!("/queries/0{ptr}"),
            "{args}"
        );
    }
    let (_, err, _) = flog(&t, json!({"view": "pictures"}));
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
    let (sc, err, text) = flog(
        &t,
        json!({"view": "logs", "filter": {"source": "arcade.fan"}, "limit": 200, "max_bytes": 4000}),
    );
    assert!(!err, "{text}");
    assert!(text.len() <= 2 * 4000 + 500, "{}", text.len());
    assert_eq!(sc["truncated"], true);
    let last = sc["entries"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(last["dropped"].as_u64(), Some(s.dropped));
    assert!(last["message"].as_str().unwrap().contains("lines dropped"));

    // following within a budget moves the cursor back to the last row kept
    let (p1, _, _) = flog(
        &t,
        json!({"view": "logs", "filter": {"since": 0}, "limit": 200, "max_bytes": 4000}),
    );
    assert_eq!(p1["more"], true);
    let c1 = p1["cursor"].as_u64().unwrap();
    // FT-360: `more` comes with `next_since`, the cursor to send as since
    assert_eq!(p1["next_since"].as_u64(), Some(c1));
    let (p2, _, _) = flog(
        &t,
        json!({"view": "logs", "filter": {"since": c1}, "limit": 200, "max_bytes": 4000}),
    );
    let first2 = p2["entries"][0]["seq"].as_u64().unwrap();
    let last1 = p1["entries"].as_array().unwrap().last().unwrap()["seq"]
        .as_u64()
        .unwrap();
    assert_eq!(first2, last1 + 1);
}

#[test]
fn get_at_logs_counts_per_source_and_level() {
    let t = t(false);
    t.bus.log("usb", Level::Info, "a", &[]);
    t.bus.log("usb", Level::Info, "a", &[]);
    t.bus.log("tron", Level::Error, "b", &[]);
    t.bus.log("tron", Level::Debug, "c", &[]);
    let (sc, err, text) = t.call("get", json!({"ids": ["@logs"]}));
    assert!(!err, "{text}");
    assert_eq!(sc["items"][0]["id"], "@logs");
    let r = &sc["items"][0]["fields"];
    assert_eq!(r["unacked"], 1);
    assert_eq!(r["lines"], json!({"info": 2, "error": 1}));
    // FT-953: lines and retained are told apart
    assert!(
        r["lines_note"].as_str().unwrap().contains("retained"),
        "{r}"
    );
    let tron = r["sources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["source"] == "tron")
        .unwrap();
    assert_eq!(tron["below_floor"], 1);
    assert_eq!(tron["unacked"], 1);
    // an unknown registry is not found; beside an item id it is listed
    let (sc, err, _) = t.call("get", json!({"ids": ["@nope"]}));
    assert!(err);
    assert_eq!(sc["error"]["code"], "not_found");
    let (sc, err, text) = t.call("get", json!({"ids": ["@logs", "@nope", "AS-99"]}));
    assert!(!err, "{text}");
    assert_eq!(sc["items"][0]["id"], "@logs");
    let nf = sc["not_found"].as_array().unwrap();
    assert_eq!(nf.len(), 2, "{nf:?}");
    assert!(nf.contains(&json!("@nope")));
    // beside an item that exists, answers come in the order asked
    let (sc, _, _) = t.call(
        "plan",
        json!({"ops": [{"op": "create", "kind": "asset", "fields": {"name": "drill"}}]}),
    );
    let apply = sc["next_call"]["arguments"].clone();
    let (_, err, text) = t.call("apply", apply);
    assert!(!err, "{text}");
    let (sc, err, text) = t.call("get", json!({"ids": ["AS-1", "@logs"]}));
    assert!(!err, "{text}");
    assert_eq!(sc["items"][0]["id"], "AS-1");
    assert_eq!(sc["items"][1]["id"], "@logs");
}

#[test]
fn no_secret_leaves_through_the_log_reads() {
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
    let (_, err, text) = tail(&t, json!({}));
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
    let (_, _, text) = t.call("get", json!({"ids": ["@logs"]}));
    assert!(!text.contains("SYNTHETIC") && !text.contains("hunter2"));
}

#[test]
fn log_reads_work_read_only_and_refused_calls_reach_the_feed_without_arguments() {
    let t = t(true);
    let (_, err, _) = tail(&t, json!({}));
    assert!(!err);
    // a refused write lands as one mcp line: tool, agent, code
    let (_, err, _) = t.call(
        "comment",
        json!({"id": "AS-1", "body": "secret body text", "idempotency_key": "k-12345678"}),
    );
    assert!(err);
    let (sc, _, text) = tail(&t, json!({"source": "mcp"}));
    assert_eq!(messages(&sc), ["tool call refused"]);
    let f = &sc["entries"][0]["fields"];
    assert_eq!(f["tool"], "comment");
    assert_eq!(f["agent"], "a");
    assert_eq!(f["code"], "read_only");
    assert!(!text.contains("secret body text"));
}

#[test]
fn a_refused_call_with_a_problem_logs_its_argument_path_not_the_value() {
    let t = t(false);
    let (_, err, _) = t.call(
        "plan",
        json!({"ops": [{"op": "create", "kind": "task", "bogus_key": "SYNTHETIC-VAL"}]}),
    );
    assert!(err);
    let (sc, _, text) = tail(&t, json!({"source": "mcp"}));
    let f = &sc["entries"][0]["fields"];
    assert_eq!(f["tool"], "plan");
    assert!(
        f["path"].as_str().is_some_and(|p| p.starts_with("/ops")),
        "{f}"
    );
    assert!(!text.contains("SYNTHETIC-VAL"));
}

#[test]
fn a_failed_query_of_a_find_batch_and_the_session_reach_the_feed() {
    // FT-900: the call itself succeeds, one query of it does not
    let t = t(false);
    let (_, err, _) = t.call(
        "find",
        json!({
            "session": "s-test-1",
            "queries": [
                {"kinds": ["asset"]},
                {"filter": {"no_such_key": "SYNTHETIC-VAL"}}
            ]
        }),
    );
    assert!(!err, "the batch is answered");
    let (sc, _, text) = tail(&t, json!({"source": "mcp"}));
    let entries = sc["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1, "{sc}");
    let f = &entries[0]["fields"];
    assert_eq!(f["tool"], "find");
    assert_eq!(f["session"], "s-test-1");
    assert!(
        f["path"]
            .as_str()
            .is_some_and(|p| p.starts_with("/queries/1")),
        "{f}"
    );
    assert!(!text.contains("SYNTHETIC-VAL"));
    // FT-900: a short message with the problem, no value
    let m = f["message"].as_str().unwrap_or("");
    assert!(m.contains("unknown filter key"), "{f}");
    assert!(m.len() <= 100, "{f}");
}

#[test]
fn a_failed_kind_in_a_find_batch_is_logged_with_a_message_and_no_value() {
    // FT-900: find kinds ["Rule"] fails alone; the line says why, not what was sent
    let t = t(false);
    let (_, err, _) = t.call(
        "find",
        json!({"queries": [{"kinds": ["SYNTHETIC-KIND"]}, {"kinds": ["asset"]}]}),
    );
    assert!(!err);
    let (sc, _, text) = tail(&t, json!({"source": "mcp"}));
    let entries = sc["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1, "{sc}");
    let f = &entries[0]["fields"];
    assert_eq!(f["tool"], "find");
    assert!(
        f["path"]
            .as_str()
            .is_some_and(|p| p.starts_with("/queries/0/kinds")),
        "{f}"
    );
    assert!(
        f["message"]
            .as_str()
            .is_some_and(|m| m.contains("unknown kind")),
        "{f}"
    );
    assert!(!text.contains("SYNTHETIC-KIND"), "{text}");
}

#[test]
fn a_refused_write_logs_a_short_message() {
    let t = t(false);
    let (_, err, _) = t.call(
        "plan",
        json!({"ops": [{"op": "create", "kind": "task", "bogus_key": "SYNTHETIC-VAL"}]}),
    );
    assert!(err);
    let (sc, _, text) = tail(&t, json!({"source": "mcp"}));
    let m = sc["entries"][0]["fields"]["message"].as_str().unwrap_or("");
    assert!(!m.is_empty() && m.len() <= 100, "{sc}");
    assert!(!text.contains("SYNTHETIC-VAL"));
}

#[test]
fn no_new_tools() {
    let t = t(false);
    let names: Vec<&str> = t.core.catalog.iter().map(|d| d.name).collect();
    assert!(!names.iter().any(|n| n.starts_with("logs")), "{names:?}");
    let find = t.core.catalog.iter().find(|d| d.name == "find").unwrap();
    assert!(find.description.contains("view:logs"));
    let get = t.core.catalog.iter().find(|d| d.name == "get").unwrap();
    assert!(get.description.contains("@logs"));
}

#[test]
fn one_huge_entry_still_fits_max_bytes() {
    let t = t(false);
    let fields: Vec<(String, String)> = (0..20)
        .map(|i| (format!("f{i}"), "v".repeat(400)))
        .collect();
    let fr: Vec<(&str, &str)> = fields
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    t.bus.log("usb", Level::Warn, &"m".repeat(2000), &fr);
    for max in [900u64, 1500, 2500] {
        let (sc, err, text) = flog(&t, json!({"view": "logs", "max_bytes": max}));
        assert!(!err, "{max}: {text}");
        assert!(text.len() <= max as usize, "{max}: {}", text.len());
        assert_eq!(sc["truncated"], true);
        assert_eq!(sc["entries"].as_array().unwrap().len(), 1);
        assert_eq!(sc["entries"][0]["message_cut"], true);
        assert_eq!(sc["entries"][0]["fields_cut"], true);
    }
}

#[test]
fn a_big_row_loses_its_fields_before_its_message() {
    let t = t(false);
    let fields: Vec<(String, String)> = (0..20)
        .map(|i| (format!("f{i}"), "v".repeat(400)))
        .collect();
    let fr: Vec<(&str, &str)> = fields
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    t.bus
        .log("usb", Level::Warn, "short message kept whole", &fr);
    let (sc, err, text) = flog(&t, json!({"view": "logs", "max_bytes": 1500}));
    assert!(!err, "{text}");
    let row = &sc["entries"][0];
    assert_eq!(row["fields_cut"], true);
    assert_eq!(row["message"], "short message kept whole");
    assert!(row.get("message_cut").is_none());
}

#[test]
fn count_only_has_no_limit() {
    let t = t(false);
    for i in 0..1200 {
        t.bus
            .log(&format!("s{}", i % 3), Level::Info, &i.to_string(), &[]);
        t.clock.advance(100);
    }
    let (sc, err, _) = flog(&t, json!({"view": "logs", "count_only": true}));
    assert!(!err);
    assert_eq!(sc["count"], 1200);
}

#[test]
fn unknown_tools_and_schema_refusals_are_recorded_without_arguments() {
    let t = t(false);
    let (_, err, _) = t.call("nope_tool", json!({"password": "SYNTHETIC-PW"}));
    assert!(err);
    let (_, err, _) = t.call("get", json!({"ids": "AS-1", "secret": "SYNTHETIC-S"}));
    assert!(err);
    let (sc, _, text) = tail(&t, json!({"source": "mcp"}));
    assert_eq!(messages(&sc), ["tool call refused", "tool call refused"]);
    assert_eq!(sc["entries"][0]["fields"]["tool"], "nope_tool");
    assert_eq!(sc["entries"][1]["fields"]["tool"], "get");
    assert_eq!(sc["entries"][1]["fields"]["code"], "invalid_argument");
    assert!(!text.contains("SYNTHETIC"));
}

#[test]
fn review_leak_samples_do_not_leave_through_find() {
    let t = t(false);
    let samples = [
        "GET /cb?code=1&token=SYNTHETIC-A&state=2",
        "user=bob&password=SYNTHETIC-B&remember=1",
        r#"{"password" : "SYNTHETIC C"}"#,
        r#"body={\"token\":\"SYNTHETIC-D\"}"#,
        "Authorization:Bearer SYNTHETIC-E",
        "authorization=SYNTHETIC-F",
        "Authorization: Token SYNTHETIC-G",
        "mysql --password SYNTHETIC-H -pSYNTHETIC-I",
        "conf at /home/someuser/.config/app",
    ];
    for (i, m) in samples.iter().enumerate() {
        t.bus.log(&format!("s{i}"), Level::Info, m, &[]);
    }
    // a token format, built at run time (no token-shaped literal in source)
    let tok = format!("pushed {}{}", "ghp", "_SYNTHETICJabcdefghijklmnopqrstu");
    t.bus.log("s98", Level::Info, &tok, &[]);
    let long_key = format!("{}_password", "k".repeat(80));
    t.bus.log(
        "s99",
        Level::Info,
        "kv",
        &[(long_key.as_str(), "SYNTHETIC-K")],
    );
    let (_, err, text) = tail(&t, json!({}));
    assert!(!err);
    assert!(!text.contains("SYNTHETIC"), "{text}");
    assert!(!text.contains("someuser"), "{text}");
}

/// FT-648: a repeated line moves past its seq; the row shows the number
/// filter.since follows, and sending it returns only what came after.
#[test]
fn a_repeated_row_shows_the_touched_number_since_follows() {
    let t = t(false);
    t.bus.log("usb", Level::Info, "first", &[]);
    t.bus.log("tron", Level::Info, "second", &[]);
    t.clock.advance(1);
    t.bus.log("usb", Level::Info, "first", &[]);
    let (sc, _, _) = tail(&t, json!({}));
    let rows = sc["entries"].as_array().unwrap();
    let first = rows.iter().find(|r| r["message"] == "first").unwrap();
    let second = rows.iter().find(|r| r["message"] == "second").unwrap();
    assert!(second.get("touched").is_none(), "{sc}");
    let touched = first["touched"].as_u64().expect("touched shown");
    assert!(touched > first["seq"].as_u64().unwrap(), "{sc}");
    let (sc, _, _) = tail(&t, json!({"since": second["seq"]}));
    assert_eq!(messages(&sc), ["first"], "{sc}");
    let (sc, _, _) = tail(&t, json!({"since": touched}));
    assert!(messages(&sc).is_empty(), "{sc}");
}
