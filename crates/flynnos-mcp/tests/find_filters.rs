//! The find filter and paging batch (MCP friction batch 1): FT-569, FT-570,
//! FT-645, FT-560, FT-572, FT-576, FT-620, FT-604. Through the MCP surface
//! with the default plugins. Synthetic data only.

use disc_store_file::MemStore;
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_tron::{Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;

/// 2026-12-05, mid-morning or later in any US zone.
const T0: i64 = 1_796_472_000_000;
const DAY: i64 = 86_400_000;

fn core() -> (Core<MemStore>, Arc<ManualClock>) {
    let zone = HomeZone::default();
    let plugins = flynnos_mcp::default_plugins(&zone).unwrap();
    let clock = Arc::new(ManualClock::new(T0));
    let tron = Tron::boot(
        MemStore::new(),
        plugins,
        TronConfig::default(),
        clock.clone(),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    let c = Core::new(
        Arc::new(tron),
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: zone,
        },
    );
    (c, clock)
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

fn ok(c: &Core<MemStore>, name: &str, args: Value) -> Value {
    let r = c.call(name, args.as_object().cloned(), &who());
    let sc = r.structured_content.clone().unwrap_or(Value::Null);
    assert!(!r.is_error.unwrap_or(false), "{name} {args} failed: {sc}");
    sc
}

/// One query's result (it may hold `error`).
fn query(c: &Core<MemStore>, q: Value) -> Value {
    ok(c, "find", json!({"queries": [q]}))["results"][0].clone()
}

fn find(c: &Core<MemStore>, q: Value) -> Value {
    let one = query(c, q.clone());
    assert!(one.get("error").is_none(), "{q}: {one}");
    one
}

fn ids(r: &Value) -> Vec<String> {
    r["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["id"].as_str().unwrap().to_owned())
        .collect()
}

fn plan_apply(c: &Core<MemStore>, ops: Value, key: &str) -> Value {
    let p = ok(c, "plan", json!({"ops": ops}));
    ok(
        c,
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": key}),
    )
}

fn task(subject: &str, extra: Value) -> Value {
    let mut f = json!({"subject": subject, "status": "todo"});
    for (k, v) in extra.as_object().unwrap() {
        f[k] = v.clone();
    }
    json!({"op": "create", "kind": "task", "fields": f})
}

fn version(c: &Core<MemStore>, id: &str) -> Value {
    ok(c, "get", json!({"ids": [id]}))["items"][0]["v"].clone()
}

/// FT-569: ids compare by number within a prefix, priority by its rank.
#[test]
fn lt_and_gt_order_ids_by_number_and_priority_by_rank() {
    let (c, _) = core();
    let p = ["none", "low", "normal", "high", "urgent"];
    let ops: Vec<Value> = (0..12)
        .map(|i| task(&format!("t{i}"), json!({"priority": p[i % 5]})))
        .collect();
    plan_apply(&c, json!(ops), "k-ft569-0001");
    let r = find(
        &c,
        json!({"filter": {"id": {"gt": "FT-9"}}, "state": "any"}),
    );
    assert_eq!(ids(&r), ["FT-10", "FT-11", "FT-12"], "{r}");
    let r = find(&c, json!({"filter": {"id": {"lte": "FT-2"}}}));
    assert_eq!(ids(&r), ["FT-1", "FT-2"], "{r}");
    // high (i 3, 8) and urgent (i 4, 9)
    let r = find(
        &c,
        json!({"filter": {"priority": {"gte": "high"}}, "fields": ["priority"]}),
    );
    assert_eq!(ids(&r), ["FT-4", "FT-5", "FT-9", "FT-10"], "{r}");
    let r = find(
        &c,
        json!({"filter": {"priority": {"lt": "normal"}}, "count_only": true}),
    );
    assert_eq!(r["counts"]["total"], json!(6), "{r}");
}

/// FT-570: a bare date with eq, ne or alone means that whole home-zone day.
#[test]
fn a_date_with_eq_or_ne_is_the_whole_day() {
    let (c, clock) = core();
    plan_apply(&c, json!([task("day one", json!({}))]), "k-ft570-0001");
    clock.advance(DAY);
    plan_apply(&c, json!([task("day two", json!({}))]), "k-ft570-0002");
    let r = find(&c, json!({"filter": {"updated": {"eq": "2026-12-05"}}}));
    assert_eq!(ids(&r), ["FT-1"], "{r}");
    let r = find(&c, json!({"filter": {"updated": "2026-12-06"}}));
    assert_eq!(ids(&r), ["FT-2"], "{r}");
    let r = find(&c, json!({"filter": {"updated": {"ne": "2026-12-05"}}}));
    assert_eq!(ids(&r), ["FT-2"], "{r}");
    // the reader's own day operators are not for callers
    let r = query(&c, json!({"filter": {"subject": {"_within": [0, 1]}}}));
    assert_eq!(r["error"]["code"], json!("invalid_argument"), "{r}");
}

/// FT-645: a value of the wrong type is refused; a list on a list field
/// means has all.
#[test]
fn wrong_typed_values_are_refused_and_a_list_means_has_all() {
    let (c, _) = core();
    plan_apply(
        &c,
        json!([
            task("both", json!({"tags": ["mcp-friction", "plan"]})),
            task("one", json!({"tags": ["plan"]}))
        ]),
        "k-ft645-0001",
    );
    let r = find(&c, json!({"filter": {"tags": ["plan", "mcp-friction"]}}));
    assert_eq!(ids(&r), ["FT-1"], "{r}");
    let r = find(&c, json!({"filter": {"tags": {"contains": ["plan"]}}}));
    assert_eq!(ids(&r), ["FT-1", "FT-2"], "{r}");
    for (f, at) in [
        (json!({"blocked": "yes"}), "/queries/0/filter/blocked"),
        (
            json!({"closed": {"eq": "true"}}),
            "/queries/0/filter/closed/eq",
        ),
        (json!({"priority": 3}), "/queries/0/filter/priority"),
        (
            json!({"priority": {"in": ["high", 3]}}),
            "/queries/0/filter/priority/in/1",
        ),
        (
            json!({"subject": {"exists": "yes"}}),
            "/queries/0/filter/subject/exists",
        ),
    ] {
        let r = query(&c, json!({"filter": f.clone()}));
        let e = &r["error"];
        assert_eq!(e["code"], json!("invalid_argument"), "{f}: {r}");
        assert_eq!(e["argument_errors"][0]["argument"], json!(at), "{f}: {r}");
    }
    let r = query(&c, json!({"filter": {"priority": "3"}}));
    let msg = r["error"]["argument_errors"][0]["message"]
        .as_str()
        .unwrap();
    assert!(msg.contains("none, low, normal, high, urgent"), "{msg}");
}

/// FT-560: waiting_on is a ticket's own field, though the projects plugin
/// computes a field of that name for stages.
#[test]
fn waiting_on_filters_and_shows_on_tickets() {
    let (c, _) = core();
    plan_apply(
        &c,
        json!([
            task(
                "needs the owner",
                json!({"status": "waiting", "waiting_on": "owner"})
            ),
            task("plain", json!({}))
        ]),
        "k-ft560-0001",
    );
    let r = find(
        &c,
        json!({"filter": {"waiting_on": "owner"}, "fields": ["waiting_on"]}),
    );
    assert_eq!(ids(&r), ["FT-1"], "{r}");
    assert_eq!(r["rows"][0]["waiting_on"], json!("owner"), "{r}");
    let r = find(&c, json!({"filter": {"waiting_on": {"exists": true}}}));
    assert_eq!(ids(&r), ["FT-1"], "{r}");
    // a plan where selects the same
    plan_apply(
        &c,
        json!([{"op": "update", "where": {"filter": {"waiting_on": "owner"}}, "set": {"priority": "high"}}]),
        "k-ft560-0002",
    );
    let r = find(&c, json!({"filter": {"priority": "high"}}));
    assert_eq!(ids(&r), ["FT-1"], "{r}");
}

/// FT-572: contains on a list matches an element in any case.
#[test]
fn contains_on_a_list_ignores_case() {
    let (c, _) = core();
    plan_apply(
        &c,
        json!([task("a", json!({"tags": ["mcp-friction"]}))]),
        "k-ft572-0001",
    );
    let r = find(
        &c,
        json!({"filter": {"tags": {"contains": "MCP-Friction"}}}),
    );
    assert_eq!(ids(&r), ["FT-1"], "{r}");
    let r = find(&c, json!({"filter": {"tags": "MCP-FRICTION"}}));
    assert_eq!(ids(&r), ["FT-1"], "{r}");
    let r = find(&c, json!({"filter": {"subject": {"contains": "A"}}}));
    assert_eq!(ids(&r), ["FT-1"], "{r}");
}

/// FT-576: a find that hides unconfirmed imports says how many and how to
/// see them.
#[test]
fn hidden_imports_are_counted() {
    let (c, _) = core();
    plan_apply(
        &c,
        json!([
            {"op":"import_asset","source":"ha","external_id":"dev-0001",
             "fields":{"name":"Test freezer","type":"appliance"}}
        ]),
        "k-ft576-0001",
    );
    let r = find(&c, json!({"kinds": ["asset"], "state": "any"}));
    assert_eq!(r["counts"]["total"], json!(0), "{r}");
    assert_eq!(r["hidden"]["count"], json!(1), "{r}");
    let show = r["hidden"]["show"].clone();
    assert_eq!(
        show,
        json!({"filter": {"confirm": {"exists": true}}}),
        "{r}"
    );
    let r = find(
        &c,
        json!({"kinds": ["asset"], "state": "any", "filter": show["filter"]}),
    );
    assert_eq!(r["counts"]["total"], json!(1), "{r}");
    assert!(r.get("hidden").is_none(), "{r}");
    // a filter that would not match it anyway counts nothing
    let r = find(&c, json!({"kinds": ["asset"], "text": "nothing-like-it"}));
    assert!(r.get("hidden").is_none(), "{r}");
}

/// FT-620: a cursor resumes after the last row sent, so writes between
/// pages neither repeat nor skip rows.
#[test]
fn the_cursor_survives_writes_between_pages() {
    let (c, clock) = core();
    for i in 1..=5 {
        clock.advance(1000);
        plan_apply(
            &c,
            json!([task(&format!("t{i}"), json!({}))]),
            &format!("k-ft620-000{i}"),
        );
    }
    let q = json!({"order": "-updated", "limit": 2});
    let p1 = find(&c, q.clone());
    assert_eq!(ids(&p1), ["FT-5", "FT-4"], "{p1}");
    // newer items arrive between pages
    clock.advance(1000);
    plan_apply(
        &c,
        json!([task("t6", json!({})), task("t7", json!({}))]),
        "k-ft620-0006",
    );
    let mut q2 = q.clone();
    q2["cursor"] = p1["next_cursor"].clone();
    let p2 = find(&c, q2);
    assert_eq!(ids(&p2), ["FT-3", "FT-2"], "{p2}");

    // order id, state open: closing a row of page one skips nothing
    let q = json!({"limit": 2});
    let p1 = find(&c, q.clone());
    assert_eq!(ids(&p1), ["FT-1", "FT-2"], "{p1}");
    let v = version(&c, "FT-1");
    plan_apply(
        &c,
        json!([{"op":"close","id":"FT-1","expected_version":v}]),
        "k-ft620-0007",
    );
    let mut q2 = q.clone();
    q2["cursor"] = p1["next_cursor"].clone();
    let p2 = find(&c, q2);
    assert_eq!(ids(&p2), ["FT-3", "FT-4"], "{p2}");
    // an old offset cursor is refused, not misread
    let mut q3 = q.clone();
    let h = p1["next_cursor"]
        .as_str()
        .unwrap()
        .rsplit(':')
        .next()
        .unwrap()
        .to_owned();
    q3["cursor"] = json!(format!("cur:2:{h}"));
    assert_eq!(query(&c, q3)["error"]["code"], json!("cursor_invalid"));
}

/// FT-604: created filters, shows and orders like updated.
#[test]
fn created_filters_shows_and_orders() {
    let (c, clock) = core();
    plan_apply(&c, json!([task("old", json!({}))]), "k-ft604-0001");
    clock.advance(DAY);
    plan_apply(&c, json!([task("new", json!({}))]), "k-ft604-0002");
    // the old one changes today, so updated no longer tells them apart
    clock.advance(1000);
    let v = version(&c, "FT-1");
    plan_apply(
        &c,
        json!([{"op":"update","id":"FT-1","expected_version":v,"set":{"subject":"old, edited"}}]),
        "k-ft604-0003",
    );
    let r = find(
        &c,
        json!({"filter": {"created": "2026-12-05"}, "fields": ["created"]}),
    );
    assert_eq!(ids(&r), ["FT-1"], "{r}");
    // a row's time is the home-zone local time, not epoch ms (FT-605)
    let t = r["rows"][0]["created"].as_str().expect("a local time");
    assert!(t.starts_with("2026-12-05T"), "{r}");
    // ... and goes back in as a filter unchanged
    let again = find(&c, json!({"filter": {"created": {"lte": t}}}));
    assert_eq!(ids(&again), ["FT-1"], "{again}");
    let r = find(&c, json!({"filter": {"created": {"gte": "2026-12-06"}}}));
    assert_eq!(ids(&r), ["FT-2"], "{r}");
    let r = find(&c, json!({"order": "-created"}));
    assert_eq!(ids(&r), ["FT-2", "FT-1"], "{r}");
    let r = find(&c, json!({"order": "-updated"}));
    assert_eq!(ids(&r), ["FT-1", "FT-2"], "{r}");
}

/// FT-652: len_gt and len_lt filter on the length of a text or a list.
#[test]
fn len_gt_and_len_lt_filter_on_text_length() {
    let (c, _) = core();
    plan_apply(
        &c,
        json!([
            task("short", json!({})),
            task(
                "a subject that goes on and on and on for quite a while",
                json!({})
            ),
            task("mid length one", json!({"tags": ["a", "b", "c"]})),
        ]),
        "k-ft652-0001",
    );
    let r = find(&c, json!({"filter": {"subject": {"len_gt": 20}}}));
    assert_eq!(ids(&r), ["FT-2"], "{r}");
    let r = find(&c, json!({"filter": {"subject": {"len_lt": 10}}}));
    assert_eq!(ids(&r), ["FT-1"], "{r}");
    let r = find(&c, json!({"filter": {"tags": {"len_gt": 2}}}));
    assert_eq!(ids(&r), ["FT-3"], "{r}");
    let r = query(&c, json!({"filter": {"subject": {"len_gt": "x"}}}));
    assert!(r.get("error").is_some(), "{r}");
}
