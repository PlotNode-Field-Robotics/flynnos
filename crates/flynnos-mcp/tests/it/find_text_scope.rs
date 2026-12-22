//! find text looks in comments, link targets and file names, and says
//! which kinds it searched (FT-944, FT-990). Through the MCP surface with the
//! default plugins. Synthetic data only.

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

#[test]
fn text_finds_comments_links_and_says_what_it_left_out() {
    let (c, _) = core();
    plan_apply(
        &c,
        json!([
            task("alpha", json!({})),
            task("beta", json!({})),
            {"op": "create", "kind": "project", "fields": {"name": "quasar rig"}},
        ]),
        "k-ft990-0001",
    );
    ok(
        &c,
        "comment",
        json!({"id": "FT-1", "body": "done in zebra-77", "idempotency_key": "k-ft990-0002"}),
    );
    plan_apply(
        &c,
        json!([{"op": "link", "from": "FT-2", "to": "https://example.com/qa", "type": "references"}]),
        "k-ft990-0003",
    );
    let r = find(&c, json!({"text": "zebra-77"}));
    assert_eq!(ids(&r), ["FT-1"], "{r}");
    assert_eq!(r["rows"][0]["matched_in"], json!(["comment"]), "{r}");
    let r = find(&c, json!({"text": "example.com/qa"}));
    assert_eq!(ids(&r), ["FT-2"], "{r}");
    assert_eq!(r["rows"][0]["matched_in"], json!(["link"]), "{r}");
    // a field match carries no matched_in
    let r = find(&c, json!({"text": "alpha"}));
    assert!(r["rows"][0].get("matched_in").is_none(), "{r}");
    // the project is not a listed kind: counted, named, not shown
    let r = find(&c, json!({"text": "quasar"}));
    assert!(ids(&r).is_empty(), "{r}");
    assert_eq!(r["other_kinds"], json!({"project": 1}), "{r}");
    assert!(
        r["searched_kinds"]
            .as_array()
            .unwrap()
            .contains(&json!("task")),
        "{r}"
    );
    // a filter narrows: no count of records it would not show
    let r = find(&c, json!({"text": "quasar", "filter": {"status": "todo"}}));
    assert!(r.get("other_kinds").is_none(), "{r}");
    let r = find(&c, json!({"text": "quasar", "kinds": ["project"]}));
    assert_eq!(ids(&r), ["PJ-1"], "{r}");
}

/// FT-1053: an id filter alone that names ids of kinds a plain find leaves
/// out (here a project) says so, as a text search does.
#[test]
fn an_id_filter_names_the_kinds_it_left_out() {
    let (c, _) = core();
    plan_apply(
        &c,
        json!([
            task("alpha", json!({})),
            {"op": "create", "kind": "project", "fields": {"name": "quasar rig"}},
        ]),
        "k-ft1053-0001",
    );
    let r = find(&c, json!({"filter": {"id": {"in": ["FT-1", "PJ-1"]}}}));
    assert_eq!(ids(&r), ["FT-1"], "{r}");
    assert_eq!(r["other_kinds"], json!({"project": 1}), "{r}");
    let r = find(&c, json!({"filter": {"id": "FT-1"}}));
    assert!(r.get("other_kinds").is_none(), "{r}");
}
