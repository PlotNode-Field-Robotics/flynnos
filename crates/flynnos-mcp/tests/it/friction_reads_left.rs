//! Get and find answer size and field fixes (MCP friction, FT-336): the
//! leftovers of the read batches, on the tickets plugin. Synthetic data only.

use crate::common::{RecordingDoor, agent, first_created};
use disc_store_file::MemStore;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core};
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

fn cap(d: &RecordingDoor<'_>, subject: &str, key: &str) -> String {
    first_created(&d.ok(
        "apply",
        json!({"ops":[{"op":"capture","subject":subject}],"idempotency_key":key}),
    ))
}

fn set_body(d: &RecordingDoor<'_>, id: &str, body: &str, key: &str) {
    let g = d.ok("get", json!({"ids": [id]}));
    let v = g["items"][0]["v"].clone();
    d.ok(
        "apply",
        json!({"ops":[{"op":"update","id":id,"expected_version":v,"set":{"body":body}}],"idempotency_key":key}),
    );
}

fn len(v: &Value) -> usize {
    v.to_string().len()
}

/// FT-577: `get @gem` over its budget trims the page list to fit and says
/// how many were shown of how many, instead of sending 100 KB.
#[test]
fn the_gem_index_is_cut_to_the_budget() {
    let c = core();
    let d = RecordingDoor::new(&c, agent("desk"));
    let r = d.ok("get", json!({"ids": ["@gem"], "max_bytes": 2000}));
    assert!(len(&r) <= 2000 + 400, "{} bytes", len(&r));
    let it = &r["items"][0];
    let pages = it["fields"]["pages"].as_array().unwrap();
    assert!(!pages.is_empty(), "some pages are still shown");
    let total = it["fields"]["count"].as_u64().unwrap() as usize;
    assert_eq!(it["cut"]["pages"]["shown"], json!(pages.len()));
    assert_eq!(it["cut"]["pages"]["total"], json!(total));
    assert!(pages.len() < total);
    assert_eq!(r["truncated"], true);
    assert_eq!(r["partial_ids"], json!(["@gem"]));
    assert_eq!(r["omitted_ids"], json!([]));
    let hint = r["narrow"]["hint"].as_str().unwrap();
    assert!(!hint.contains("omitted_ids"), "{hint}");
    // with room for it all, nothing is cut
    let r = d.ok("get", json!({"ids": ["@gem"], "max_bytes": 200_000}));
    assert!(r["items"][0].get("cut").is_none());
    assert!(r.get("truncated").is_none());
}

/// An epic with `n` child tasks, each with a longish subject; the epic's id.
fn epic_with(d: &RecordingDoor<'_>, n: usize, key: &str) -> String {
    let vals: Vec<String> = (0..n).map(|i| format!("{i:02}")).collect();
    let p = d.ok(
        "plan",
        json!({"ops":[
            {"op":"create","kind":"epic","as":"$e","fields":{"subject":"A big epic"}},
            {"op":"for_each","values":vals,"template":{"op":"create","kind":"task","parent":"$e",
                "fields":{"subject":"Child task number {value} with a subject long enough to count"}}}
        ]}),
    );
    let r = d.ok(
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": key}),
    );
    first_created(&r)
}

/// FT-630: the work view lists at most 20 children, open first, with the
/// total and a find that lists them all; under a small max_bytes the item
/// is cut to fit rather than sent whole.
#[test]
fn the_work_view_caps_children_and_holds_max_bytes() {
    let c = core();
    let d = RecordingDoor::new(&c, agent("desk"));
    let e = epic_with(&d, 25, "k-rl-0630");
    let r = d.ok("get", json!({"ids": [e], "view": "work"}));
    let it = &r["items"][0];
    assert_eq!(it["children"].as_array().unwrap().len(), 20, "{it}");
    assert_eq!(it["children_total"], 25);
    let more = &it["children_more"];
    assert_eq!(more["tool"], "find");
    let f = d.ok("find", more["arguments"].clone());
    assert_eq!(f["results"][0]["counts"]["total"], 25);
    // a few children: no cap, no total
    let small = epic_with(&d, 3, "k-rl-0631");
    let r = d.ok("get", json!({"ids": [small], "view": "work"}));
    assert_eq!(r["items"][0]["children"].as_array().unwrap().len(), 3);
    assert!(r["items"][0].get("children_total").is_none());
    // a budget smaller than the item: its children are cut to fit
    let r = d.ok(
        "get",
        json!({"ids": [e], "view": "work", "max_bytes": 1500}),
    );
    assert!(len(&r) <= 1500 + 400, "{} bytes", len(&r));
    let it = &r["items"][0];
    let shown = it["children"].as_array().unwrap().len();
    assert!(shown < 20, "{shown}");
    assert_eq!(it["cut"]["children"]["shown"], json!(shown));
    assert_eq!(r["partial_ids"], json!([e]));
}

/// FT-590: computed names in get's fields come back in the summary view
/// (under computed, as in work), and names only the work view has say so.
#[test]
fn get_returns_computed_fields_in_the_summary_view() {
    let c = core();
    let d = RecordingDoor::new(&c, agent("desk"));
    let id = cap(&d, "a scratch item", "k-rl-0590");
    let r = d.ok(
        "get",
        json!({"ids": [id], "fields": ["ready", "urgency", "lane", "blocked", "links", "claim"]}),
    );
    let it = &r["items"][0];
    let comp = it["computed"].as_object().expect("computed");
    for k in ["urgency", "lane", "blocked"] {
        assert!(comp.contains_key(k), "{k} in {it}");
    }
    assert_eq!(comp["blocked"], false);
    // the same names as the work view gives
    let w = d.ok(
        "get",
        json!({"ids": [id], "view": "work", "fields": ["urgency"]}),
    );
    assert_eq!(w["items"][0]["computed"]["urgency"], comp["urgency"]);
    let warns = r["warnings"].as_array().expect("warnings");
    for k in ["links", "claim"] {
        assert!(
            warns.iter().any(|x| x
                .as_str()
                .unwrap()
                .starts_with(&format!("{k} comes with view work"))),
            "{warns:?}"
        );
    }
    assert!(
        !warns
            .iter()
            .any(|x| x.as_str().unwrap().contains("unknown")),
        "{warns:?}"
    );
}

/// FT-574: find's cost hint names the field that names the rows' kind
/// (subject for tickets), and following it returns that field.
#[test]
fn the_cost_hint_names_a_field_the_rows_have() {
    let c = core();
    let d = RecordingDoor::new(&c, agent("desk"));
    cap(&d, "a cheap row", "k-rl-0574");
    let r = d.ok(
        "find",
        json!({"queries": [{"state": "any"}], "cost_hint": true}),
    );
    let cheaper = r["cost"]["cheaper"].as_array().unwrap();
    let fields = cheaper.iter().find(|x| x["argument"] == "fields").unwrap()["value"].clone();
    assert_eq!(fields, json!(["subject"]), "{cheaper:?}");
    let f = d.ok(
        "find",
        json!({"queries": [{"state": "any", "fields": fields}]}),
    );
    assert_eq!(f["results"][0]["rows"][0]["subject"], "a cheap row");
}

/// FT-556: an item whose body does not fit is sent with its body cut short
/// (and says so) rather than left out, the second of two too.
#[test]
fn a_long_body_is_cut_rather_than_the_item_left_out() {
    let c = core();
    let d = RecordingDoor::new(&c, agent("desk"));
    let a = cap(&d, "first", "k-rl-0556a");
    let b = cap(&d, "second", "k-rl-0556b");
    let long = "a fairly long line of synthetic text. ".repeat(100);
    set_body(&d, &a, &long, "k-rl-0556c");
    set_body(&d, &b, &long, "k-rl-0556d");
    let r = d.ok(
        "get",
        json!({"ids": [a, b], "view": "full", "max_bytes": 3000}),
    );
    assert!(len(&r) <= 3000 + 400, "{} bytes", len(&r));
    let items = r["items"].as_array().unwrap();
    assert_eq!(items.len(), 2, "both items come back: {r}");
    for it in items {
        let body = it["fields"]["body"].as_str().unwrap();
        assert!(body.len() < long.len());
        assert!(long.starts_with(body));
        assert_eq!(it["cut"]["body"]["total_chars"], json!(long.len()));
        assert_eq!(it["cut"]["body"]["shown_chars"], json!(body.len()));
    }
    assert_eq!(r["partial_ids"], json!([a, b]));
    assert_eq!(r["omitted_ids"], json!([]));
}

// FT-1187: the work view shows the last comment only, and now says what
// reads the others
#[test]
fn an_item_with_more_comments_names_the_call_that_reads_them() {
    let c = core();
    let d = RecordingDoor::new(&c, agent("desk"));
    let id = cap(&d, "many comments", "k-rl-1187");
    d.ok(
        "comment",
        json!({"id": id, "body": "first", "idempotency_key": "k-rl-1187a"}),
    );
    let one = d.ok("get", json!({"ids": [id], "view": "work"}));
    assert!(
        one["items"][0]["comments"].get("read_all").is_none(),
        "{one}"
    );
    d.ok(
        "comment",
        json!({"id": id, "body": "second", "idempotency_key": "k-rl-1187b"}),
    );
    let two = d.ok("get", json!({"ids": [id], "view": "work"}));
    assert_eq!(
        two["items"][0]["comments"]["read_all"]["arguments"]["id"],
        json!(id),
        "{two}"
    );
}

/// FT-575: a small answer fits the smallest budget; when a row does not
/// fit, the query still sends its counts, and one query's hint does not
/// say to send it again alone.
#[test]
fn the_smallest_budget_answers_a_small_find() {
    let c = core();
    let d = RecordingDoor::new(&c, agent("desk"));
    cap(&d, "tiny", "k-rl-0575a");
    let q = json!({"queries": [{"limit": 1, "state": "any"}]});
    let whole = d.ok("find", q.clone());
    assert!(len(&whole) < 500, "{} bytes", len(&whole));
    let mut small = q.clone();
    small["max_bytes"] = json!(500);
    let r = d.ok("find", small);
    assert_eq!(r, whole, "the whole answer fits 500 bytes");
    // a row too big for the budget: the counts still come back
    let big = cap(&d, "big", "k-rl-0575b");
    set_body(&d, &big, &"long body words ".repeat(40), "k-rl-0575c");
    let r = d.ok(
        "find",
        json!({"queries": [{"state": "any", "order": "-id", "limit": 1, "fields": ["body"]}], "max_bytes": 500}),
    );
    assert!(len(&r) <= 500, "{} bytes: {r}", len(&r));
    let q0 = &r["results"][0];
    assert_eq!(q0["counts"]["total"], 2, "{r}");
    assert_eq!(q0["truncated"], true);
    assert!(r.get("skipped_queries").is_none(), "{r}");
    let hint = r["narrow"]["hint"].as_str().unwrap();
    assert!(!hint.contains("alone"), "{hint}");
}

/// FT-571: find warns about names in fields the rows cannot have, as get
/// does; get's warning lists the fields of the item's kind only, and a
/// misspelt title on a ticket points at subject.
#[test]
fn unknown_fields_are_named_by_find_and_get_alike() {
    let c = core();
    let d = RecordingDoor::new(&c, agent("desk"));
    let id = cap(&d, "fields check", "k-rl-0571");
    let f = d.ok(
        "find",
        json!({"queries": [{"state": "any", "limit": 1, "fields": ["updated", "nonexistent", "titel"]}]}),
    );
    let w: Vec<&str> = f["results"][0]["warnings"]
        .as_array()
        .expect("find warns")
        .iter()
        .map(|x| x.as_str().unwrap())
        .collect();
    assert_eq!(w.len(), 2, "{w:?}");
    assert!(
        w.iter().any(|m| m.starts_with("unknown field nonexistent")),
        "{w:?}"
    );
    assert!(
        w.iter()
            .any(|m| m.contains("titel") && m.contains("did you mean subject")),
        "{w:?}"
    );
    let g = d.ok(
        "get",
        json!({"ids": [id], "fields": ["subject", "nonexistent", "titel"]}),
    );
    let w: Vec<&str> = g["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap())
        .collect();
    assert_eq!(w.len(), 2, "{w:?}");
    let long = w.iter().find(|m| m.contains("nonexistent")).unwrap();
    let kind = g["items"][0]["kind"].as_str().unwrap();
    assert!(long.contains(&format!("fields of {kind}:")), "{long}");
    // only that kind's fields: an asset's serial is not among them
    assert!(!long.contains("serial"), "{long}");
    assert!(long.len() < 1000, "{} chars: {long}", long.len());
    assert!(
        w.iter()
            .any(|m| m.contains("titel") && m.contains("did you mean subject"))
    );
    // known names: no warnings in either
    let f = d.ok(
        "find",
        json!({"queries": [{"fields": ["subject", "urgency"]}]}),
    );
    assert!(f["results"][0].get("warnings").is_none());
}

// FT-336: `v` is on every row, and an unknown field without kinds does not
// list every field there is
#[test]
fn asking_for_v_is_no_mistake_and_the_warning_stays_short() {
    let c = core();
    let d = RecordingDoor::new(&c, agent("desk"));
    cap(&d, "short warning", "k-rl-0336");
    let r = d.ok("find", json!({"queries": [{"fields": ["v", "nonesuch"]}]}));
    let said = r["results"][0]["warnings"].to_string();
    assert!(!said.contains("unknown field v"), "{r}");
    assert!(said.contains("unknown field nonesuch"), "{r}");
    assert!(said.len() < 200, "{said}");
}
