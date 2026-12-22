//! The tickets plugin through the MCP surface (WP-4 bootstrap): one-call
//! capture with `apply` and inline ops (F-012 #1, F-023: no new tool), the
//! `@kinds`/`@categories`/`@tags` registries in `get`, computed fields in
//! `find` and `get`, and the brief's ticket sections. Synthetic data only.

use disc_store_file::MemStore;
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_tron::{Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;

fn core() -> Core<MemStore> {
    let zone = HomeZone::default();
    let z = zone.clone();
    let plugins = flynnos_tickets::default_plugins(Arc::new(move |ms| z.date(ms))).unwrap();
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

fn call(c: &Core<MemStore>, name: &str, args: Value) -> (Value, bool) {
    let r = c.call(name, args.as_object().cloned(), &who());
    (
        r.structured_content.clone().unwrap_or(Value::Null),
        r.is_error.unwrap_or(false),
    )
}

fn ok(c: &Core<MemStore>, name: &str, args: Value) -> Value {
    let (sc, err) = call(c, name, args.clone());
    assert!(!err, "{name} {args} failed: {sc}");
    sc
}

/// One find query (find takes only `queries`): that query's result.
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

#[test]
fn capture_in_one_apply_call_returns_the_new_ids() {
    let c = core();
    let ops: Vec<Value> = (0..200)
        .map(|i| json!({"op":"capture","subject":format!("pasted idea {i}")}))
        .collect();
    let r = ok(
        &c,
        "apply",
        json!({"ops": ops, "idempotency_key": "k-paste-0001"}),
    );
    let ids = r["data"]["created_ids"].as_array().unwrap();
    assert_eq!(ids.len(), 200);
    assert_eq!(ids[0], json!("FT-1"));
    assert_eq!(ids[199], json!("FT-200"));
    // a retry with the same key writes nothing new
    let (again, err) = call(
        &c,
        "apply",
        json!({"ops": ops, "idempotency_key": "k-paste-0001"}),
    );
    assert!(!err, "{again}");
    let n = find(&c, json!({"kinds":["idea"],"count_only":true}));
    assert_eq!(n["counts"]["total"], json!(200));
    // not merge-safe: refused, naming the op
    let (r, err) = call(
        &c,
        "apply",
        json!({"ops":[{"op":"void","id":"FT-1","expected_version":"v:1"}],"idempotency_key":"k-paste-0002"}),
    );
    assert!(err);
    assert_eq!(r["error"]["code"], json!("not_supported"));
    assert_eq!(r["error"]["problems"][0]["path"], json!("/ops/0/op"));
    // plan_id and ops together, or neither, are refused
    let (_, err) = call(
        &c,
        "apply",
        json!({"plan_id":"pl-1","ops":[{"op":"capture","subject":"x"}],"idempotency_key":"k-paste-0003"}),
    );
    assert!(err);
    let (_, err) = call(&c, "apply", json!({"idempotency_key":"k-paste-0004"}));
    assert!(err);
}

/// FT-344, FT-346 and FT-371 through the tools: a comment op in a plan names
/// the comment call in `legal_next`; an already-fixed issue is logged in one
/// plan; tag takes add and remove.
#[test]
fn plan_ergonomics_through_the_tools() {
    let c = core();
    let (r, err) = call(
        &c,
        "plan",
        json!({"ops":[{"op":"comment","id":"FT-4","body":"seen it"}]}),
    );
    assert!(err);
    // apply with the same ops first (FT-1040), then the comment call
    assert_eq!(r["error"]["legal_next"][0]["tool"], json!("apply"), "{r}");
    let next = &r["error"]["legal_next"][1];
    assert_eq!(next["tool"], json!("comment"), "{r}");
    assert_eq!(next["args"]["id"], json!("FT-4"));
    assert_eq!(next["args"]["body"], json!("seen it"));
    // log a fixed issue: created closed, tagged and noted in one plan
    let r = plan_apply(
        &c,
        json!([
            {"op":"create","kind":"bug","as":"$b","fields":{"subject":"gauge read zero","status":"fixed"}},
            {"op":"tag","id":"$b","add":["gauge"]}
        ]),
        "k-fixed-0001",
    );
    let id = r["data"]["created_ids"][0].as_str().unwrap().to_owned();
    let g = ok(&c, "get", json!({"ids":[id],"view":"full"}));
    let row = g["items"][0].to_string();
    assert!(row.contains("gauge"), "{row}");
    // the summary view shows tags too (FT-379)
    let g = ok(&c, "get", json!({"ids":[id]}));
    assert_eq!(g["items"][0]["fields"]["tags"], json!(["gauge"]), "{g}");
    let f = find(&c, json!({"state":"closed","count_only":true}));
    assert_eq!(f["counts"]["total"], json!(1), "{f}");
}

#[test]
fn registries_computed_fields_and_brief() {
    let c = core();
    plan_apply(
        &c,
        json!([
            {"op":"create","kind":"task","as":"$a","fields":{"subject":"wire the shed","status":"todo","tags":["solar"]}},
            {"op":"ask","fields":{"subject":"which breaker?","choices":["20A","30A"]}},
            {"op":"create","kind":"bug","as":"$b","fields":{"subject":"gauge reads zero","status":"confirmed","priority":"urgent"}},
            {"op":"link","from":"$b","type":"blocks","to":"$a"}
        ]),
        "k-setup-0001",
    );
    // registries through get, beside @system
    let g = ok(&c, "get", json!({"ids":["@kinds","@categories","@tags"]}));
    let items = g["items"].as_array().unwrap();
    assert_eq!(items.len(), 3, "{g}");
    // the ten ticket kinds, and the category kind from its spec (FT-627)
    let rows = items[0]["fields"]["kinds"].as_array().unwrap();
    assert_eq!(
        rows.iter().filter(|r| r["type"] == json!("ticket")).count(),
        10
    );
    assert!(rows.iter().any(|r| r["kind"] == json!("category")), "{g}");
    assert_eq!(items[1]["fields"]["default"], json!("unsorted"));
    assert_eq!(items[2]["fields"]["tags"][0], json!(["solar", 1]));
    // computed fields filter, show and order
    let f = find(
        &c,
        json!({"filter":{"lane":"needs_flynn"},"fields":["subject","lane"]}),
    );
    assert_eq!(f["counts"]["total"], json!(1));
    assert_eq!(f["rows"][0]["lane"], json!("needs_flynn"));
    let f = find(
        &c,
        json!({"order":"-urgency","fields":["subject","urgency","ready"]}),
    );
    assert_eq!(f["rows"][0]["id"], json!("FT-3"), "{f}");
    assert_eq!(f["rows"][0]["ready"], json!(true));
    let f = find(&c, json!({"order":"urgency","fields":["urgency"]}));
    assert_eq!(f["rows"][2]["id"], json!("FT-3"), "{f}");
    let f = find(&c, json!({"filter":{"ready":true},"count_only":true}));
    assert_eq!(f["counts"]["total"], json!(1));
    // get work shows the computed fields
    let g = ok(&c, "get", json!({"ids":["FT-1"],"view":"work"}));
    assert_eq!(g["items"][0]["computed"]["lane"], json!("blocked_waiting"));
    // the brief carries the ticket sections, and ranks next by urgency
    let b = ok(&c, "brief", json!({}));
    assert_eq!(b["needs_flynn_total"], json!(1));
    assert_eq!(b["unsorted"], json!(3));
    assert_eq!(b["next"][0]["id"], json!("FT-3"));
    assert!(b["model"].as_str().unwrap().contains("tickets/1"));
}

/// FT-981: next offers only work someone could start: not a ticket already
/// under way, waiting, or waiting on Flynn.
#[test]
fn next_leaves_out_work_under_way_or_waiting() {
    let c = core();
    plan_apply(
        &c,
        json!([
            {"op":"create","kind":"task","fields":{"subject":"doing it","status":"doing","priority":"urgent"}},
            {"op":"create","kind":"task","fields":{"subject":"on a part","status":"waiting","waiting_on":"part","priority":"urgent"}},
            {"op":"create","kind":"task","fields":{"subject":"his pick","status":"waiting","waiting_on":"owner","priority":"urgent"}},
            {"op":"create","kind":"task","fields":{"subject":"start me","status":"todo"}},
            {"op":"create","kind":"task","fields":{"subject":"later"}}
        ]),
        "k-next-0981",
    );
    let b = ok(&c, "brief", json!({}));
    let ids: Vec<&str> = b["next"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["id"].as_str())
        .collect();
    assert_eq!(ids, ["FT-4", "FT-5"], "{b}");
}

/// FT-1049: next agrees with `find ready:true`: a ready ticket comes before
/// a more urgent one that is not ready, and that one says `ready: false`.
#[test]
fn next_puts_ready_work_first_and_marks_the_rest() {
    let c = core();
    plan_apply(
        &c,
        json!([
            {"op":"create","kind":"bug","fields":{"subject":"urgent but new","status":"new","priority":"urgent"}},
            {"op":"create","kind":"task","fields":{"subject":"plain todo","status":"todo"}}
        ]),
        "k-next-1049",
    );
    let f = find(&c, json!({"filter":{"ready":true},"order":"-urgency"}));
    assert_eq!(f["rows"][0]["id"], json!("FT-2"), "{f}");
    let b = ok(&c, "brief", json!({}));
    let next = b["next"].as_array().unwrap();
    assert_eq!(next[0]["id"], json!("FT-2"), "{b}");
    assert!(next[0].get("ready").is_none(), "{b}");
    assert_eq!(next[1]["id"], json!("FT-1"), "{b}");
    assert_eq!(next[1]["ready"], json!(false), "{b}");
}

#[test]
fn categories_stay_out_of_plain_finds() {
    let c = core();
    // an agent may not add an area: CLU TK-010
    let p = call(
        &c,
        "plan",
        json!({"ops":[{"op":"add_category","code":"home","label":"Home"}]}),
    );
    assert!(p.1);
    assert_eq!(p.0["error"]["code"], json!("not_permitted"), "{}", p.0);
    plan_apply(
        &c,
        json!([{"op":"capture","subject":"an idea"}]),
        "k-cat-0001",
    );
    let f = find(&c, json!({"count_only":true}));
    assert_eq!(f["counts"]["total"], json!(1));
}

/// FT-342: a plan preview shows long text as a compact diff by default,
/// the full from/to with `preview:"full"`; the digest does not change.
#[test]
fn plan_preview_is_compact_for_long_text_and_full_on_request() {
    let c = core();
    let body = "x".repeat(900);
    plan_apply(
        &c,
        json!([{"op":"create","kind":"task","fields":{"subject":"long one","status":"todo","body":body}}]),
        "k-prev-0001",
    );
    let got = ok(&c, "get", json!({"ids":["FT-1"]}));
    let v = got["items"][0]["v"].clone();
    let longer = format!("{body}\nnote one\nnote two");
    let ops = json!([{"op":"update","id":"FT-1","expected_version":v,"set":{"body":longer,"subject":"renamed"}}]);

    let compact = ok(&c, "plan", json!({"ops": ops}));
    let rows = compact["preview"][0]["changes"].as_array().unwrap();
    let b = rows.iter().find(|r| r["field"] == "body").unwrap();
    assert_eq!(b["from_len"], 900);
    assert_eq!(b["to_len"], 918);
    assert_eq!(b["appended"], "\nnote one\nnote two");
    assert!(b.get("from").is_none() && b.get("to").is_none());
    let s = rows.iter().find(|r| r["field"] == "subject").unwrap();
    assert_eq!(
        (s["from"].as_str(), s["to"].as_str()),
        (Some("long one"), Some("renamed"))
    );

    let full = ok(&c, "plan", json!({"ops": ops, "preview": "full"}));
    let b = full["preview"][0]["changes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["field"] == "body")
        .unwrap();
    assert_eq!(b["from"].as_str().unwrap().len(), 900);
    assert_eq!(b["to"].as_str().unwrap().len(), 918);
    // the same plan either way: the suggested key carries its digest
    let key = |p: &Value| {
        p["next_call"]["arguments"]["idempotency_key"]
            .as_str()
            .unwrap()
            .rsplit('-')
            .next()
            .unwrap()
            .to_owned()
    };
    assert_eq!(key(&compact), key(&full));
}

/// FT-1012: a field that does not apply to a row's kind is said in find,
/// not left out in silence (not only computed names).
#[test]
fn find_says_a_field_the_rows_kind_does_not_have() {
    let c = core();
    plan_apply(
        &c,
        json!([
            {"op":"create","kind":"task","fields":{"subject":"wire the shed","status":"todo"}},
            {"op":"create","kind":"purchase","fields":{"subject":"a crimper","status":"wanted","vendor":"Acme"}}
        ]),
        "k-fw-0001",
    );
    let f = find(
        &c,
        json!({"kinds":["task","purchase"],"fields":["subject","vendor"]}),
    );
    let w = f["warnings"].to_string();
    assert!(w.contains("vendor does not apply to task"), "{f}");
    // a field every row's kind has is not warned about
    let g = find(
        &c,
        json!({"kinds":["task","purchase"],"fields":["subject"]}),
    );
    assert!(g.get("warnings").is_none(), "{g}");
}
