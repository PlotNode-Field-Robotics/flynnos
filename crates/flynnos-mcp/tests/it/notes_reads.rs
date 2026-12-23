//! FT-861 (Notes N2): the MCP reads of notes. `find` filters `about` and
//! `author` (mine, agents or a name), every `get` of an item carries the
//! notes about it with their authors, and `capture` makes a note with
//! `"as":"note"`. Through the MCP surface with the default plugins.
//! Synthetic data only.

use disc_store_file::MemStore;
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_tron::{Done, Principal, Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;

const T0: i64 = 1_796_472_000_000;

fn core() -> (Core<MemStore>, Arc<Tron<MemStore>>) {
    let zone = HomeZone::default();
    let plugins = flynnos_mcp::default_plugins(&zone).unwrap();
    let tron = Arc::new(
        Tron::boot(
            MemStore::new(),
            plugins,
            TronConfig::default(),
            Arc::new(ManualClock::new(T0)),
            Arc::new(CounterRng::default()),
        )
        .unwrap(),
    );
    let c = Core::new(
        tron.clone(),
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: zone,
        },
    );
    (c, tron)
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

fn call(c: &Core<MemStore>, name: &str, args: Value) -> (bool, Value) {
    let r = c.call(name, args.as_object().cloned(), &who());
    (
        r.is_error.unwrap_or(false),
        r.structured_content.clone().unwrap_or(Value::Null),
    )
}

fn ok(c: &Core<MemStore>, name: &str, args: Value) -> Value {
    let (err, sc) = call(c, name, args.clone());
    assert!(!err, "{name} {args} failed: {sc}");
    sc
}

fn query(c: &Core<MemStore>, q: Value) -> Value {
    ok(c, "find", json!({"queries": [q]}))["results"][0].clone()
}

fn ids(r: &Value) -> Vec<String> {
    r["rows"]
        .as_array()
        .unwrap_or(&Vec::new())
        .iter()
        .map(|x| x["id"].as_str().unwrap_or("").to_owned())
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

/// Flynn, signed in on the Portal, writes a note about `about`.
fn flynn_note(t: &Tron<MemStore>, body: &str, about: &str, key: &str) {
    let flynn = Principal::web_human("flynn", "portal:s1");
    let ops = json!([{"op": "create", "kind": "note", "fields": {"body": body},
        "links": [{"type": "about", "to": about}]}]);
    let p = t.plan(&flynn, &ops, None).expect("plan");
    assert!(matches!(
        t.apply(&flynn, p.n, key).expect("apply"),
        Done::Applied(_)
    ));
}

#[test]
fn get_shows_the_notes_about_an_item_and_find_filters_them() {
    let (c, t) = core();
    plan_apply(
        &c,
        json!([{"op": "create", "kind": "task", "fields": {"subject": "fix the shed door", "status": "backlog"}},
               {"op": "create", "kind": "task", "fields": {"subject": "other work", "status": "backlog"}}]),
        "k-ft861-0001",
    );
    flynn_note(&t, "Shed door\n- [ ] new hinge", "FT-1", "k-ft861-0002");
    plan_apply(
        &c,
        json!([{"op": "create", "kind": "note", "fields": {"title": "Hinge sizes", "body": "The hinge is 3 inch.", "for": "flynn", "source": "mcp"},
                "links": [{"type": "about", "to": "FT-1"}]}]),
        "k-ft861-0003",
    );

    // every view of get carries the notes, with their authors
    for view in ["summary", "work", "full"] {
        let g = ok(&c, "get", json!({"ids": ["FT-1"], "view": view}));
        let notes = &g["items"][0]["notes"];
        assert_eq!(
            notes,
            &json!([{"id": "NT-1", "title": "Shed door", "author": "flynn"},
                    {"id": "NT-2", "title": "Hinge sizes", "author": "claude", "for": "flynn"}]),
            "{view}: {g}"
        );
    }
    // an item with no notes has no notes key
    let g = ok(&c, "get", json!({"ids": ["FT-2"]}));
    assert!(g["items"][0].get("notes").is_none(), "{g}");
    // a note's own read names its author
    let g = ok(&c, "get", json!({"ids": ["NT-1"]}));
    assert_eq!(g["items"][0]["author"], "flynn", "{g}");

    // find: about (any case), author mine / agents / a name
    let r = query(&c, json!({"kinds": ["note"], "filter": {"about": "ft-1"}}));
    assert_eq!(ids(&r), ["NT-1", "NT-2"], "{r}");
    assert_eq!(r["rows"][0]["author"], "flynn", "{r}");
    assert_eq!(r["rows"][1]["author"], "claude", "{r}");
    let r = query(&c, json!({"kinds": ["note"], "filter": {"about": "FT-2"}}));
    assert!(ids(&r).is_empty(), "{r}");
    let r = query(&c, json!({"kinds": ["note"], "filter": {"author": "mine"}}));
    assert_eq!(ids(&r), ["NT-1"], "{r}");
    let r = query(
        &c,
        json!({"kinds": ["note"], "filter": {"author": "agents"}}),
    );
    assert_eq!(ids(&r), ["NT-2"], "{r}");
    // agents never matches an item with no author (a ticket)
    let r = query(&c, json!({"filter": {"author": "agents"}}));
    assert!(ids(&r).iter().all(|i| i.starts_with("NT-")), "{r}");
    let r = query(
        &c,
        json!({"kinds": ["note"], "filter": {"author": "claude"}}),
    );
    assert_eq!(ids(&r), ["NT-2"], "{r}");
    let r = query(
        &c,
        json!({"kinds": ["note"], "filter": {"about": {"exists": false}}}),
    );
    assert!(ids(&r).is_empty(), "{r}");

    // a bad about is a clear refusal
    let (_, sc) = call(
        &c,
        "find",
        json!({"queries": [{"kinds": ["note"], "filter": {"about": 5}}]}),
    );
    assert!(sc.to_string().contains("about takes an id"), "{sc}");
}

#[test]
fn capture_as_note_makes_a_note_in_one_call() {
    let (c, _) = core();
    let a = ok(
        &c,
        "apply",
        json!({"ops": [{"op": "capture", "as": "note", "subject": "buy hooks", "for": "flynn"}],
               "idempotency_key": "k-ft861-0101"}),
    );
    assert!(a.to_string().contains("NT-1"), "{a}");
    let g = ok(&c, "get", json!({"ids": ["NT-1"], "view": "full"}));
    let it = &g["items"][0];
    assert_eq!(it["fields"]["body"], "buy hooks", "{g}");
    assert_eq!(it["fields"]["for"], "flynn", "{g}");
    assert_eq!(it["author"], "claude", "{g}");
    // a body and a title are taken as they are
    ok(
        &c,
        "apply",
        json!({"ops": [{"op": "capture", "kind": "note", "title": "Paint", "body": "two coats", "tags": ["shed"]}],
               "idempotency_key": "k-ft861-0102"}),
    );
    let g = ok(&c, "get", json!({"ids": ["NT-2"], "view": "full"}));
    assert_eq!(g["items"][0]["fields"]["title"], "Paint", "{g}");
    // the default capture is still an idea
    ok(
        &c,
        "apply",
        json!({"ops": [{"op": "capture", "subject": "an idea"}], "idempotency_key": "k-ft861-0103"}),
    );
    let g = ok(&c, "get", json!({"ids": ["FT-1"]}));
    assert_eq!(g["items"][0]["kind"], "idea", "{g}");
    // kind and as that disagree are refused
    let (err, sc) = call(
        &c,
        "apply",
        json!({"ops": [{"op": "capture", "kind": "idea", "as": "note", "subject": "x"}],
               "idempotency_key": "k-ft861-0104"}),
    );
    assert!(err, "{sc}");
}
