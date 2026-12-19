//! The assets plugin through the MCP surface (WP-5), with no new tool
//! (F-023): assets, places and readings through `find`, `get`, `plan` and
//! `apply`; readings in one `apply` call (F-012 #1); unconfirmed imports
//! hidden until a query asks for `confirm`; sensitive fields masked in the
//! structured result and in the text mirror; `@places` and `@meters`; the
//! brief's `review`. The last test runs the real `flynnos-mcp` binary over
//! stdio. Synthetic data only.

use disc_store_file::MemStore;
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_tron::{Tron, TronConfig};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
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

fn who() -> Ident {
    Ident {
        actor: Some(Actor {
            agent: "claude".into(),
            session: "s1".into(),
        }),
        door: flynnos_sextant::Door::Local,
        scopes: None,
    }
}

/// (structured, is_error, text mirror)
fn call(c: &Core<MemStore>, name: &str, args: Value) -> (Value, bool, String) {
    let r = c.call(name, args.as_object().cloned(), &who());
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

fn ok(c: &Core<MemStore>, name: &str, args: Value) -> Value {
    let (sc, err, _) = call(c, name, args.clone());
    assert!(!err, "{name} {args} failed: {sc}");
    sc
}

fn find(c: &Core<MemStore>, q: Value) -> Value {
    let r = ok(c, "find", json!({"queries": [q]}));
    let one = r["results"][0].clone();
    assert!(one.get("error").is_none(), "{q}: {one}");
    one
}

fn plan_apply(c: &Core<MemStore>, ops: Value, key: &str) -> Value {
    let p = ok(c, "plan", json!({"ops": ops}));
    ok(
        c,
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": key}),
    )
}

/// An import by a connector straight through TRON: the agent that later
/// assesses and confirms it did not suggest it (AS-011, FT-958).
fn connector_import(c: &Core<MemStore>, ops: Value, key: &str) {
    let p = flynnos_tron::Principal::connector("ha-import", "c1");
    let plan = c.tron.plan(&p, &ops, None).expect("plan");
    c.tron.apply(&p, plan.n, key).expect("apply");
}

const SERIAL: &str = "SN-TEST-0000-SYNTH";

#[test]
fn assets_work_through_the_five_tools() {
    let c = core();
    // an import (unconfirmed) with a serial and an external id
    connector_import(
        &c,
        json!([
            {"op":"import_asset","source":"ha","external_id":"dev-0001",
             "fields":{"name":"Test freezer","type":"appliance","serial":SERIAL,
                       "external_ids":{"ha_device":"dev-0001"}}}
        ]),
        "k-as-0001",
    );
    plan_apply(
        &c,
        json!([{"op":"create","kind":"place","fields":{"name":"Test kitchen","type":"room"}}]),
        "k-as-0001p",
    );
    // hidden from a plain find; shown when the query asks for confirm
    let f = find(&c, json!({"kinds":["asset"]}));
    assert_eq!(f["counts"]["total"], json!(0), "{f}");
    let f = find(&c, json!({"filter":{"confirm":"unconfirmed"}}));
    assert_eq!(f["counts"]["total"], json!(1), "{f}");
    assert_eq!(f["rows"][0]["id"], json!("AS-1"));
    assert_eq!(f["rows"][0]["name"], json!("Test freezer"));
    // places are read through @places, not plain finds
    assert_eq!(find(&c, json!({}))["counts"]["total"], json!(0));
    let g = ok(&c, "get", json!({"ids":["@places","@meters"]}));
    assert_eq!(
        g["items"][0]["fields"]["places"][0]["name"],
        json!("Test kitchen"),
        "{g}"
    );
    assert_eq!(g["items"][1]["fields"]["auto_confirm_min"], json!(0.9));
    // the brief lists it for review
    let b = ok(&c, "brief", json!({}));
    assert_eq!(b["review"]["count"], json!(1), "{b}");
    assert!(b["model"].as_str().unwrap().contains("assets/1"));
    // assess, confirm, a meter, readings in one apply call, a location
    plan_apply(
        &c,
        json!([
            {"op":"assess","id":"AS-1","confidence":0.95,"reason":"synthetic test match"},
            {"op":"confirm","id":"AS-1"},
            {"op":"add_meter","id":"AS-1","name":"temp","unit":"°C","kind":"gauge"}
        ]),
        "k-as-0002",
    );
    let r = ok(
        &c,
        "apply",
        json!({"ops":[
            {"op":"record_meter","asset":"AS-1","meter":"temp","value":-18.5},
            {"op":"locate","asset":"AS-1","place":"PL-1"}
        ],"idempotency_key":"k-as-0003"}),
    );
    assert_eq!(r["data"]["created_ids"], json!(["RD-1", "RD-2"]), "{r}");
    // a ticket about it
    plan_apply(
        &c,
        json!([{"op":"create","kind":"maintenance","fields":{"subject":"defrost"},"links":[{"type":"about","to":"AS-1"}]}]),
        "k-as-0004",
    );
    // get: computed meters, location and log; sensitive values masked in
    // the structured result and the text mirror
    let (g, err, text) = call(&c, "get", json!({"ids":["AS-1"],"view":"full"}));
    assert!(!err, "{g}");
    let it = &g["items"][0];
    assert_eq!(
        it["computed"]["meters"]["temp"]["value"],
        json!(-18.5),
        "{g}"
    );
    assert_eq!(it["computed"]["location"]["place"], json!("PL-1"));
    assert_eq!(it["computed"]["log"], json!(["FT-1"]));
    assert_eq!(it["fields"]["serial"], json!("\u{2022}\u{2022}\u{2022}"));
    let all = format!("{g}{text}");
    assert!(!all.contains(SERIAL), "serial leaked: {all}");
    assert!(!all.contains("dev-0001"), "external id leaked: {all}");
    // a sensitive field cannot be filtered on
    let (r, _, _) = call(
        &c,
        "find",
        json!({"queries":[{"kinds":["asset"],"filter":{"serial":SERIAL}}]}),
    );
    assert_eq!(
        r["results"][0]["error"]["code"],
        json!("not_permitted"),
        "{r}"
    );
    // readings: find with kinds, rows show the reading's own columns
    let f = find(&c, json!({"kinds":["reading"],"filter":{"asset":"AS-1"}}));
    assert_eq!(f["counts"]["total"], json!(2));
    assert_eq!(f["rows"][0]["meter"], json!("temp"));
    // a confirmed asset shows in a plain find, never in the brief's next
    assert_eq!(
        find(&c, json!({"kinds":["asset"]}))["counts"]["total"],
        json!(1)
    );
    let b = ok(&c, "brief", json!({}));
    assert!(
        b["next"]
            .as_array()
            .unwrap()
            .iter()
            .all(|n| n["id"].as_str().unwrap().starts_with("FT-")),
        "{b}"
    );
}

/// The real binary over stdio: plan and apply an asset, one-call readings,
/// and get it back.
#[test]
fn the_real_binary_serves_assets() {
    let dir = std::env::temp_dir().join(format!("fma-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let ledger = dir.join("disc.seg");
    let mut child = Command::new(env!("CARGO_BIN_EXE_flynnos-mcp"))
        .args([
            "--data",
            ledger.to_str().unwrap(),
            "--agent",
            "claude",
            "--session",
            "s-assets",
            "--hub-idle",
            "1",
        ])
        .env_remove("FLYNNOS_AGENT")
        .env_remove("FLYNNOS_SESSION")
        .env_remove("FLYNNOS_READ_ONLY")
        .env_remove("FLYNNOS_TIME_ZONE")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let mut next = 0u64;
    let mut req = |method: &str, params: Value| -> Value {
        next += 1;
        let id = next;
        writeln!(
            stdin,
            "{}",
            json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})
        )
        .unwrap();
        stdin.flush().unwrap();
        loop {
            let mut line = String::new();
            assert!(out.read_line(&mut line).unwrap() > 0, "closed on {method}");
            let v: Value = serde_json::from_str(&line).unwrap();
            if v["id"] == json!(id) {
                if method == "initialize" {
                    let n = json!({"jsonrpc":"2.0","method":"notifications/initialized"});
                    writeln!(stdin, "{n}").unwrap();
                    stdin.flush().unwrap();
                }
                return v;
            }
        }
    };
    let r = req(
        "initialize",
        json!({"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"1"}}),
    );
    assert_eq!(r["result"]["serverInfo"]["name"], "flynnos-mcp", "{r}");
    let mut tool = |name: &str, args: Value| -> Value {
        let r = req("tools/call", json!({"name": name, "arguments": args}));
        assert!(r.get("error").is_none(), "{name}: {r}");
        let sc = r["result"]["structuredContent"].clone();
        assert_ne!(r["result"]["isError"], json!(true), "{name}: {sc}");
        sc
    };
    let p = tool(
        "plan",
        json!({"ops":[{"op":"create","kind":"asset","fields":{"name":"Test generator","type":"generator",
            "meter_defs":[{"name":"runtime","unit":"h","kind":"counter"}]}}]}),
    );
    tool(
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "k-bin-0001"}),
    );
    let r = tool(
        "apply",
        json!({"ops":[{"op":"record_meter","asset":"AS-1","meter":"runtime","value":412}],
               "idempotency_key":"k-bin-0002"}),
    );
    assert_eq!(r["data"]["created_ids"], json!(["RD-1"]), "{r}");
    let g = tool("get", json!({"ids":["AS-1"],"view":"work"}));
    assert_eq!(
        g["items"][0]["computed"]["meters"]["runtime"]["value"],
        json!(412),
        "{g}"
    );
    drop(stdin);
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&dir);
}

/// FT-1019: a meter or a place that is not there is named as that in
/// legal_next, not "check AS-1 exists".
#[test]
fn legal_next_for_a_missing_meter_or_place_names_it() {
    let c = core();
    plan_apply(
        &c,
        json!([{"op":"create","kind":"asset","fields":{"name":"Test generator","type":"generator",
            "meter_defs":[{"name":"runtime","unit":"h","kind":"counter"}]}}]),
        "k-as-1019a",
    );
    let (sc, err, _) = call(
        &c,
        "plan",
        json!({"ops":[{"op":"record_meter","asset":"AS-1","meter":"nonesuch","value":3}]}),
    );
    assert!(err, "{sc}");
    let next = sc["error"]["legal_next"].to_string();
    assert!(!next.contains("check AS-1 exists"), "{sc}");
    assert!(next.contains("no such meter"), "{sc}");
    assert!(next.contains("add_meter"), "{sc}");
    let (sc, err, _) = call(
        &c,
        "plan",
        json!({"ops":[{"op":"locate","asset":"AS-1","place":"PL-99"}]}),
    );
    assert!(err, "{sc}");
    let next = sc["error"]["legal_next"].to_string();
    assert!(next.contains("no such place"), "{sc}");
    assert!(next.contains("@places"), "{sc}");
}

/// FT-1019 (live check): every asset op names the asset `asset` or `id`
/// (record_meter, locate, add_meter, confirm, ignore, assess), and the meter
/// `meter` or `name` where one applies. One plan per op and shape.
#[test]
fn every_asset_op_takes_asset_or_id_and_meter_or_name() {
    let c = core();
    connector_import(
        &c,
        json!([{"op":"import_asset","source":"ha","external_id":"dev-0002",
                "fields":{"name":"Test pump","type":"appliance","external_ids":{"ha_device":"dev-0002"}}}]),
        "k-as-1019a",
    );
    plan_apply(
        &c,
        json!([{"op":"create","kind":"place","fields":{"name":"Test shed","type":"room"}}]),
        "k-as-1019b",
    );
    plan_apply(
        &c,
        json!([
            {"op":"assess","id":"AS-1","confidence":0.95,"reason":"synthetic test match"},
            {"op":"add_meter","id":"AS-1","name":"temp","unit":"°C","kind":"gauge"}
        ]),
        "k-as-1019c",
    );
    let both = |a: Value, b: Value| {
        for (label, op) in [("asset", a), ("id", b)] {
            let p = ok(&c, "plan", json!({"ops": [op.clone()]}));
            assert!(p["plan_id"].is_string(), "{label} {op}: {p}");
        }
    };
    both(
        json!({"op":"record_meter","asset":"AS-1","meter":"temp","value":3}),
        json!({"op":"record_meter","id":"AS-1","name":"temp","value":3}),
    );
    both(
        json!({"op":"locate","asset":"AS-1","place":"PL-1"}),
        json!({"op":"locate","id":"AS-1","place":"PL-1"}),
    );
    both(
        json!({"op":"add_meter","asset":"AS-1","meter":"inside","unit":"°C","kind":"gauge"}),
        json!({"op":"add_meter","id":"AS-1","name":"inside","unit":"°C","kind":"gauge"}),
    );
    both(
        json!({"op":"assess","asset":"AS-1","confidence":0.5,"reason":"synthetic"}),
        json!({"op":"assess","id":"AS-1","confidence":0.5,"reason":"synthetic"}),
    );
    both(
        json!({"op":"confirm","asset":"AS-1"}),
        json!({"op":"confirm","id":"AS-1"}),
    );
    both(
        json!({"op":"ignore","asset":"AS-1","reason":"synthetic test"}),
        json!({"op":"ignore","id":"AS-1","reason":"synthetic test"}),
    );
    // and the reading is really written through the id shape
    let r = ok(
        &c,
        "apply",
        json!({"ops":[{"op":"record_meter","id":"AS-1","name":"temp","value":4}],
               "idempotency_key":"k-as-1019d"}),
    );
    assert_eq!(r["data"]["created_ids"], json!(["RD-1"]), "{r}");
}
