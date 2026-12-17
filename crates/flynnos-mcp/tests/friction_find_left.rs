//! Find and get leftovers (MCP friction batch 14, FT-336): link filters,
//! pull request lookups, did-you-mean on filter keys, local times in rows,
//! `@kinds` rows for every kind and the work view's child totals. Through
//! the MCP surface with the default plugins. Synthetic data only.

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

fn core() -> Core<MemStore> {
    let zone = HomeZone::default();
    let plugins = flynnos_mcp::default_plugins(&zone).unwrap();
    let tron = Tron::boot(
        MemStore::new(),
        plugins,
        TronConfig::default(),
        Arc::new(ManualClock::new(T0)),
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

/// The first argument error's message of a refused query.
fn refusal(c: &Core<MemStore>, q: Value) -> String {
    let one = query(c, q.clone());
    one["error"]["argument_errors"][0]["message"]
        .as_str()
        .unwrap_or_else(|| panic!("{q} was not refused: {one}"))
        .to_owned()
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

/// An import by a connector straight through TRON: the agent that later
/// assesses and confirms it did not suggest it (AS-011, FT-958).
fn connector_import(c: &Core<MemStore>, ops: Value, key: &str) {
    let p = flynnos_tron::Principal::connector("ha-import", "c1");
    let plan = c.tron.plan(&p, &ops, None).expect("plan");
    c.tron.apply(&p, plan.n, key).expect("apply");
}

fn task(subject: &str) -> Value {
    json!({"op": "create", "kind": "task", "fields": {"subject": subject, "status": "todo"}})
}

/// FT-1 blocks FT-2, FT-3 duplicates FT-2, FT-4 references a pull request,
/// FT-5 has no links.
fn linked() -> Core<MemStore> {
    let c = core();
    plan_apply(
        &c,
        json!([
            task("one"),
            task("two"),
            task("three"),
            task("four"),
            task("five")
        ]),
        "k-ff14-0001",
    );
    plan_apply(
        &c,
        json!([
            {"op":"link","from":"FT-1","type":"blocks","to":"FT-2"},
            {"op":"link","from":"FT-3","type":"duplicates","to":"FT-2"},
            {"op":"link","from":"FT-4","type":"references","to":"gh:example-org/widgets#572"}
        ]),
        "k-ff14-0002",
    );
    c
}

/// FT-646: link filters, out and in, by type and far end, and none at all.
#[test]
fn find_filters_on_links() {
    let c = linked();
    let r = find(&c, json!({"filter": {"link": {"type": "blocks"}}}));
    assert_eq!(ids(&r), ["FT-1"], "{r}");
    let r = find(&c, json!({"filter": {"link": "FT-2"}}));
    assert_eq!(ids(&r), ["FT-1", "FT-3"], "{r}");
    let r = find(
        &c,
        json!({"filter": {"link": {"type": "duplicates", "to": "FT-2"}}}),
    );
    assert_eq!(ids(&r), ["FT-3"], "{r}");
    // what blocks FT-2, and what FT-1 blocks
    let r = find(
        &c,
        json!({"filter": {"linked_from": {"type": "blocks", "from": "FT-1"}}}),
    );
    assert_eq!(ids(&r), ["FT-2"], "{r}");
    let r = find(&c, json!({"filter": {"link": {"exists": true}}}));
    assert_eq!(ids(&r), ["FT-1", "FT-3", "FT-4"], "{r}");
    let r = find(
        &c,
        json!({"filter": {"link": {"exists": false}, "linked_from": {"exists": false}}}),
    );
    assert_eq!(ids(&r), ["FT-5"], "{r}");
    // an external end works as any other
    let r = find(
        &c,
        json!({"filter": {"link": "gh:example-org/widgets#572"}}),
    );
    assert_eq!(ids(&r), ["FT-4"], "{r}");
    // a link type named as a key points at the link filter
    let m = refusal(&c, json!({"filter": {"blocks": {"exists": true}}}));
    assert!(m.contains("\"link\":{\"type\":\"blocks\"}"), "{m}");
    // an unknown link type and a bad shape are refused
    let m = refusal(&c, json!({"filter": {"link": {"type": "blcoks"}}}));
    assert!(m.contains("unknown link type blcoks"), "{m}");
    let m = refusal(&c, json!({"filter": {"linked_from": {"to": "FT-1"}}}));
    assert!(m.contains("\"from\""), "{m}");
    // the same filter selects in a plan's where
    let p = ok(
        &c,
        "plan",
        json!({"ops": [{"op": "tag", "where": {"filter": {"link": {"type": "duplicates"}}}, "tags": ["dupe"]}]}),
    );
    let applied = ok(
        &c,
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "k-ff14-0003"}),
    );
    assert!(applied.to_string().contains("FT-3"), "{applied}");
    let r = find(&c, json!({"filter": {"tags": "dupe"}}));
    assert_eq!(ids(&r), ["FT-3"], "{r}");
}

/// FT-661: a ticket is found by the pull request it links to, by number
/// alone or with its repo.
#[test]
fn find_a_ticket_by_pull_request() {
    let c = linked();
    for pr in [
        json!(572),
        json!("#572"),
        json!("gh:example-org/widgets#572"),
    ] {
        let r = find(&c, json!({"filter": {"pr": pr}}));
        assert_eq!(ids(&r), ["FT-4"], "{pr}: {r}");
    }
    let r = find(&c, json!({"filter": {"pr": "gh:other-org/widgets#572"}}));
    assert!(ids(&r).is_empty(), "{r}");
    let r = find(&c, json!({"filter": {"pr": 573}}));
    assert!(ids(&r).is_empty(), "{r}");
    let r = find(&c, json!({"filter": {"pr": {"exists": true}}}));
    assert_eq!(ids(&r), ["FT-4"], "{r}");
    let m = refusal(&c, json!({"filter": {"pr": "soon"}}));
    assert!(m.contains("pull request number"), "{m}");
}

/// FT-573: a misspelt filter key gets a did-you-mean and no key list, and
/// legal_next does not repeat the message.
#[test]
fn an_unknown_filter_key_suggests_the_near_one() {
    let c = core();
    let one = query(
        &c,
        json!({"filter": {"stauts": "todo"}, "count_only": true}),
    );
    let m = one["error"]["argument_errors"][0]["message"]
        .as_str()
        .unwrap();
    assert_eq!(
        m, "unknown filter key stauts; did you mean status?",
        "{one}"
    );
    let why = one["error"]["legal_next"][0]["why"].as_str().unwrap();
    assert!(!why.contains("stauts"), "{why}");
    assert!(
        one.to_string().len() < 600,
        "{} bytes: {one}",
        one.to_string().len()
    );
    // nothing near: the keys of the kinds asked
    let m = refusal(&c, json!({"filter": {"zzzzzzzz": 1}, "kinds": ["task"]}));
    assert!(m.contains("keys: ") && m.contains("subject"), "{m}");
}

/// FT-605: rows show updated and created as home-zone local times, which
/// a filter takes back.
#[test]
fn rows_show_local_times_that_filter_back() {
    let c = core();
    plan_apply(&c, json!([task("one")]), "k-ff14-0605");
    let r = find(&c, json!({"fields": ["updated", "created"]}));
    let row = &r["rows"][0];
    let t = row["updated"].as_str().expect("a local time");
    assert!(t.starts_with("2026-12-0") && t.contains('T'), "{row}");
    assert_eq!(row["created"], row["updated"], "{row}");
    let g = ok(&c, "get", json!({"ids": ["FT-1"], "view": "full"}));
    assert_eq!(g["items"][0]["updated"]["t_local"], json!(t), "{g}");
    for op in ["eq", "gte", "lte"] {
        let r = find(&c, json!({"filter": {"updated": {op: t}}}));
        assert_eq!(ids(&r), ["FT-1"], "{op} {t}: {r}");
    }
    let r = find(&c, json!({"filter": {"updated": {"gt": t}}}));
    assert!(ids(&r).is_empty(), "{r}");
}

/// FT-627: @kinds has a row for each kind find takes.
#[test]
fn kinds_lists_every_kind() {
    let c = core();
    let g = ok(&c, "get", json!({"ids": ["@kinds"]}));
    let rows = g["items"][0]["fields"]["kinds"].as_array().unwrap();
    let named: Vec<&str> = rows.iter().filter_map(|r| r["kind"].as_str()).collect();
    for k in [
        "task", "rule", "asset", "place", "reading", "article", "project", "stage", "step",
        "category",
    ] {
        assert!(named.contains(&k), "no @kinds row for {k}: {named:?}");
    }
    let mut seen = named.clone();
    seen.sort_unstable();
    seen.dedup();
    assert_eq!(seen.len(), named.len(), "one row per kind: {named:?}");
    let stage = rows.iter().find(|r| r["kind"] == "stage").unwrap();
    assert_eq!(stage["prefix"], "ST", "{stage}");
    assert!(
        stage["statuses"]
            .as_array()
            .unwrap()
            .contains(&json!("in_design")),
        "{stage}"
    );
    assert!(
        stage["fields"]
            .as_array()
            .unwrap()
            .contains(&json!("name*")),
        "{stage}"
    );
    assert_eq!(stage["parents"], json!(["project"]), "{stage}");
    let article = rows.iter().find(|r| r["kind"] == "article").unwrap();
    assert!(
        article["fields"]
            .as_array()
            .unwrap()
            .contains(&json!("title*")),
        "{article}"
    );
}

/// FT-778: a capped child list that is cut again keeps the real total, the
/// children_more find names every kind, and a cut find with no next page
/// does not point at a next_cursor.
#[test]
fn child_totals_agree_and_hints_are_true() {
    let c = core();
    let vals: Vec<String> = (0..25).map(|i| format!("{i:02}")).collect();
    plan_apply(
        &c,
        json!([
            {"op":"create","kind":"epic","as":"$e","fields":{"subject":"A big epic"}},
            {"op":"for_each","values":vals,"template":{"op":"create","kind":"task","parent":"$e",
                "fields":{"subject":"Child task number {value} with a subject long enough to count","status":"todo"}}}
        ]),
        "k-ff14-0778",
    );
    let r = ok(
        &c,
        "get",
        json!({"ids": ["FT-1"], "view": "work", "max_bytes": 1500}),
    );
    let it = &r["items"][0];
    assert_eq!(it["children_total"], 25, "{it}");
    assert_eq!(it["cut"]["children"]["total"], 25, "{it}");
    // the find names the children's kinds, so none is left out
    assert_eq!(
        it["children_more"]["arguments"]["queries"][0]["kinds"],
        json!(["task"]),
        "{it}"
    );
    let f = ok(&c, "find", it["children_more"]["arguments"].clone());
    assert_eq!(f["results"][0]["counts"]["total"], 25, "{f}");
    // a find whose one row does not fit sends only counts: no cursor, and
    // the hint does not point at one
    plan_apply(
        &c,
        json!([{"op":"create","kind":"task","fields":{"subject":"long","status":"todo","body":"word ".repeat(200)}}]),
        "k-ff14-0779",
    );
    let r = ok(
        &c,
        "find",
        json!({"queries": [{"filter": {"subject": "long"}, "fields": ["body"], "limit": 1}], "max_bytes": 500}),
    );
    assert_eq!(r["truncated"], true, "{r}");
    assert_eq!(r["results"][0]["shown"], 0, "{r}");
    assert!(r["results"][0].get("next_cursor").is_none(), "{r}");
    let hint = r["narrow"]["hint"].as_str().unwrap();
    assert!(!hint.contains("next_cursor"), "{hint}");
}

/// FT-780: a link filter does not count a link to an item find hides (an
/// unconfirmed import), so it cannot tell that such a link exists; once
/// the item shows, the link counts.
#[test]
fn link_filters_do_not_see_hidden_items() {
    let c = core();
    connector_import(
        &c,
        json!([{"op":"import_asset","source":"ha","external_id":"dev-0780",
             "fields":{"name":"Test pump","type":"appliance"}}]),
        "k-ff15-0001",
    );
    plan_apply(&c, json!([task("one")]), "k-ff15-0001t");
    plan_apply(
        &c,
        json!([{"op":"link","from":"FT-1","type":"references","to":"AS-1"}]),
        "k-ff15-0002",
    );
    for q in [
        json!({"filter": {"link": "AS-1"}}),
        json!({"filter": {"link": {"type": "references"}}}),
        json!({"filter": {"link": {"exists": true}}}),
    ] {
        let r = find(&c, q.clone());
        assert!(ids(&r).is_empty(), "{q}: {r}");
    }
    let r = find(&c, json!({"filter": {"link": {"exists": false}}}));
    assert_eq!(ids(&r), ["FT-1"], "{r}");
    plan_apply(
        &c,
        json!([
            {"op":"assess","id":"AS-1","confidence":0.95,"reason":"synthetic test match"},
            {"op":"confirm","id":"AS-1"}
        ]),
        "k-ff15-0003",
    );
    let r = find(&c, json!({"filter": {"link": "AS-1"}}));
    assert_eq!(ids(&r), ["FT-1"], "{r}");
    let r = find(
        &c,
        json!({"kinds": ["asset"], "filter": {"linked_from": "FT-1"}}),
    );
    assert_eq!(ids(&r), ["AS-1"], "{r}");
}

/// FT-780: a time filter refuses an offset with a stray sign or the wrong
/// number of digits, and says what an offset looks like.
#[test]
fn time_filters_refuse_odd_offsets() {
    let c = core();
    plan_apply(&c, json!([task("one")]), "k-ff15-0101");
    for bad in [
        "2026-12-01T09:30--5:00",
        "2026-12-01T09:30+-05:00",
        "2026-12-01T09:30-05:0",
        "2026-12-01T09:30-005:00",
    ] {
        let m = refusal(&c, json!({"filter": {"updated": {"gte": bad}}}));
        assert!(m.contains("offset") && m.contains("-07:00"), "{bad}: {m}");
    }
    for good in [
        "2026-12-01T09:30-07:00",
        "2026-12-01T09:30+05:30",
        "2026-12-01T09:30Z",
        "2026-12-01T09:30-7",
    ] {
        find(&c, json!({"filter": {"updated": {"gte": good}}}));
    }
}
