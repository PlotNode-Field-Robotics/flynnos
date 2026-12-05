//! Sensitive fields never show in reads, previews or history, and cannot be
//! used to search.

use disc_store_file::MemStore;
use flynnos_items::Schema;
use flynnos_items::model::Actor;
use flynnos_items::schema::{FieldSpec, FieldType, KindSpec, LinkType};
use flynnos_items::store::{CounterRng, ItemStore, ManualClock};
use flynnos_mcp::{Config, Core, Ident};
use serde_json::{Value, json};
use std::sync::Arc;

struct Assets(Vec<KindSpec>);

impl Schema for Assets {
    fn name(&self) -> &str {
        "assets-test/1"
    }
    fn kinds(&self) -> &[KindSpec] {
        &self.0
    }
    fn link_types(&self) -> &[LinkType] {
        &[]
    }
    fn summary_fields(&self) -> &[&str] {
        &["name", "serial"]
    }
}

fn core() -> Core<MemStore> {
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
    let store = ItemStore::open(
        MemStore::new(),
        Arc::new(Assets(vec![kind])),
        Arc::new(ManualClock::new(10_000_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    Core::new(
        store,
        Config {
            read_only: false,
            default_actor: None,
            time_zone: flynnos_platform::HomeZone::default(),
        },
    )
}

fn call(c: &Core<MemStore>, name: &str, args: Value) -> (Value, bool, String) {
    let who = Ident {
        actor: Some(Actor {
            agent: "a".into(),
            session: "s".into(),
        }),
    };
    let r = c.call(name, args.as_object().cloned(), &who);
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

#[test]
fn sensitive_values_never_leave_through_a_read_a_preview_history_or_the_text_mirror() {
    let c = core();
    let (p, err, _) = call(
        &c,
        "plan",
        json!({"ops":[{"op":"create","kind":"asset","fields":{"name":"gen","serial":"SECRET-1"}}]}),
    );
    assert!(!err);
    assert!(!p.to_string().contains("SECRET"), "preview: {p}");
    let (_, err, _) = call(
        &c,
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "key-sens-0001"}),
    );
    assert!(!err);
    let (p, _, _) = call(
        &c,
        "plan",
        json!({"ops":[{"op":"update","id":"AS-1","expected_version":"v:1","set":{"serial":"SECRET-2"}}]}),
    );
    assert!(!p.to_string().contains("SECRET"), "preview: {p}");
    call(
        &c,
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "key-sens-0002"}),
    );
    for (tool, args) in [
        ("get", json!({"ids":["AS-1"],"view":"full"})),
        ("get", json!({"ids":["AS-1"],"view":"history"})),
        ("get", json!({"ids":["AS-1"],"fields":["serial"]})),
        ("find", json!({})),
        ("find", json!({"fields":["name","serial"]})),
        ("history", json!({"id":"AS-1"})),
        ("history", json!({"ids":["AS-1"]})),
        ("history", json!({"since":"m:0"})),
        ("brief", json!({})),
    ] {
        let (sc, err, text) = call(&c, tool, args.clone());
        assert!(!err, "{tool} {args}: {text}");
        assert!(
            !sc.to_string().contains("SECRET") && !text.contains("SECRET"),
            "{tool}: {text}"
        );
    }
    // the read shows the mask where the value would be
    let (sc, _, _) = call(&c, "get", json!({"ids":["AS-1"],"view":"full"}));
    assert_eq!(
        sc["items"][0]["fields"]["serial"],
        flynnos_items::schema::MASK
    );
}

#[test]
fn a_sensitive_field_cannot_be_filtered_or_found_by_text() {
    let c = core();
    let (p, _, _) = call(
        &c,
        "plan",
        json!({"ops":[{"op":"create","kind":"asset","fields":{"name":"gen","serial":"SECRET-1"}}]}),
    );
    call(
        &c,
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "key-sens-0003"}),
    );
    let (sc, err, _) = call(&c, "find", json!({"filter":{"serial":"SECRET-1"}}));
    assert!(err);
    assert_eq!(sc["error"]["code"], "not_permitted");
    // text search skips it: the guess finds nothing
    let (sc, err, _) = call(&c, "find", json!({"text":"SECRET"}));
    assert!(!err);
    assert_eq!(sc["counts"]["total"], 0);
    let (sc, _, _) = call(&c, "find", json!({"text":"gen"}));
    assert_eq!(sc["counts"]["total"], 1);
}

#[test]
fn a_conflict_replan_masks_sensitive_values_in_the_json_and_the_text_mirror() {
    let c = core();
    let (p, _, _) = call(
        &c,
        "plan",
        json!({"ops":[{"op":"create","kind":"asset","fields":{"name":"gen","serial":"SECRET-1"}}]}),
    );
    call(
        &c,
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "key-sens-1001"}),
    );
    // two writers plan against v:1; the first changes a different field
    let (pa, _, _) = call(
        &c,
        "plan",
        json!({"ops":[{"op":"update","id":"AS-1","expected_version":"v:1","set":{"name":"gen2"}}]}),
    );
    let (pb, _, _) = call(
        &c,
        "plan",
        json!({"ops":[{"op":"update","id":"AS-1","expected_version":"v:1","set":{"serial":"SECRET-9"}}]}),
    );
    let (_, err, _) = call(
        &c,
        "apply",
        json!({"plan_id": pa["plan_id"], "idempotency_key": "key-sens-1002"}),
    );
    assert!(!err);
    let (sc, err, text) = call(
        &c,
        "apply",
        json!({"plan_id": pb["plan_id"], "idempotency_key": "key-sens-1003"}),
    );
    assert!(err);
    assert_eq!(sc["mws"]["code"], "conflict");
    let replan = &sc["error"]["replan"];
    assert_eq!(
        replan["tool"], "plan",
        "a safe re-plan is still offered: {sc}"
    );
    assert_eq!(replan["arguments"]["ops"][0]["expected_version"], "v:2");
    assert_eq!(
        replan["arguments"]["ops"][0]["set"]["serial"],
        "<sensitive>"
    );
    assert!(
        !sc.to_string().contains("SECRET") && !text.contains("SECRET"),
        "{text}"
    );
}

#[test]
fn brief_without_since_shows_the_first_event_of_a_single_item_ledger() {
    let c = core();
    let (p, _, _) = call(
        &c,
        "plan",
        json!({"ops":[{"op":"create","kind":"asset","fields":{"name":"gen"}}]}),
    );
    call(
        &c,
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "key-sens-2001"}),
    );
    let (sc, err, text) = call(&c, "brief", json!({}));
    assert!(!err, "{text}");
    assert_eq!(sc["changes"]["total"], 1, "{sc}");
    assert_eq!(sc["changes"]["recent"].as_array().unwrap().len(), 1);
    assert_eq!(sc["changes"]["recent"][0]["seq"], 0);
}
