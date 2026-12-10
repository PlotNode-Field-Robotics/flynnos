//! Sensitive fields never show in reads, previews or history, and cannot be
//! used to search.

use disc_store_file::MemStore;
use flynnos_items::Schema;
use flynnos_items::model::Actor;
use flynnos_items::schema::{FieldSpec, FieldType, KindSpec, LinkType};
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core, Ident};
use flynnos_tron::{Plugins, Tron, TronConfig};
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
                "keys",
                FieldType::Sensitive(Box::new(FieldType::Checklist { max_items: 5 })),
                false,
                "",
            ),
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
    Core::new(
        Arc::new(tron),
        Config {
            read_only: false,
            human: false,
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
        door: flynnos_sextant::Door::Local,
        scopes: None,
    };
    // find takes only queries: one question is a one-item list, and that
    // query's result (or refusal) is what these tests look at
    let one = name == "find";
    let args = if one {
        json!({"queries": [args]})
    } else {
        args
    };
    let r = c.call(name, args.as_object().cloned(), &who);
    let text = serde_json::to_value(&r.content).unwrap()[0]["text"]
        .as_str()
        .unwrap_or("")
        .to_owned();
    let sc = r.structured_content.clone().unwrap_or(Value::Null);
    if one && !r.is_error.unwrap_or(false) {
        let q = sc["results"][0].clone();
        let refused = q.get("error").is_some();
        return (q, refused, text);
    }
    (sc, r.is_error.unwrap_or(false), text)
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
    // two writers plan against v:1; the first changes a different field:
    // the second is planned again under the lock and applies (F-021 #3),
    // and nothing in its result echoes the secret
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
    assert!(!err, "{text}");
    assert_eq!(
        sc["data"]["replanned"][0]["others_changed"],
        json!(["name"])
    );
    assert!(
        !sc.to_string().contains("SECRET") && !text.contains("SECRET"),
        "{text}"
    );
    // a version the item never had is still a conflict, with a safe re-plan
    let (sc, err, text) = call(
        &c,
        "plan",
        json!({"ops":[{"op":"update","id":"AS-1","expected_version":"v:9","set":{"serial":"SECRET-7"}}]}),
    );
    assert!(err);
    assert_eq!(sc["mws"]["code"], "conflict");
    let replan = &sc["error"]["replan"];
    assert_eq!(
        replan["tool"], "plan",
        "a safe re-plan is still offered: {sc}"
    );
    assert_eq!(replan["arguments"]["ops"][0]["expected_version"], "v:3");
    assert_eq!(
        replan["arguments"]["ops"][0]["set"]["serial"],
        "<sensitive>"
    );
    assert!(
        !sc.to_string().contains("SECRET") && !text.contains("SECRET"),
        "{text}"
    );
    // a real overlap names the field, its value masked
    let (pa, _, _) = call(
        &c,
        "plan",
        json!({"ops":[{"op":"update","id":"AS-1","expected_version":"v:3","set":{"serial":"SECRET-5"}}]}),
    );
    let (pb, _, _) = call(
        &c,
        "plan",
        json!({"ops":[{"op":"update","id":"AS-1","expected_version":"v:3","set":{"serial":"SECRET-6"}}]}),
    );
    call(
        &c,
        "apply",
        json!({"plan_id": pa["plan_id"], "idempotency_key": "key-sens-1004"}),
    );
    let (sc, err, text) = call(
        &c,
        "apply",
        json!({"plan_id": pb["plan_id"], "idempotency_key": "key-sens-1005"}),
    );
    assert!(err);
    assert_eq!(sc["error"]["conflicts"][0]["overlap"][0]["field"], "serial");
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

fn seed(c: &Core<MemStore>) {
    let (p, _, _) = call(
        c,
        "plan",
        json!({"ops":[{"op":"create","kind":"asset","fields":{"name":"gen","serial":"SECRET-1"}}]}),
    );
    call(
        c,
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "key-sens-3001"}),
    );
}

/// b plans `ops`, which name a version the item never had (v:9): a
/// conflict at plan time. (A stale version whose fields nobody touched is
/// planned again, not refused, F-021 #3.)
fn lose_to_rename(c: &Core<MemStore>, ops: Value) -> (Value, String) {
    let (sc, err, text) = call(c, "plan", json!({"ops": ops}));
    assert!(err, "{text}");
    assert_eq!(sc["error"]["code"], "conflict", "{sc}");
    (sc, text)
}

#[test]
fn a_for_each_template_in_a_conflict_replan_is_masked_and_listed() {
    let c = core();
    seed(&c);
    let (sc, text) = lose_to_rename(
        &c,
        json!([
            {"op":"update","id":"AS-1","expected_version":"v:9","set":{"serial":"SECRET-9"}},
            {"op":"for_each","values":["a"],"template":{"op":"create","kind":"asset","fields":{"name":"n-{value}","serial":"SECRET-T"}}}
        ]),
    );
    assert!(
        !sc.to_string().contains("SECRET") && !text.contains("SECRET"),
        "{text}"
    );
    let replan = &sc["error"]["replan"];
    assert_eq!(replan["tool"], "plan", "{sc}");
    assert_eq!(
        replan["needs_input"],
        json!(["/ops/0/set/serial", "/ops/1/template/fields/serial"])
    );
    assert_eq!(
        replan["arguments"]["ops"][1]["template"]["fields"]["serial"],
        "<sensitive>"
    );
}

#[test]
fn a_template_that_builds_a_sensitive_value_from_the_values_gets_no_replan() {
    let c = core();
    seed(&c);
    let (sc, text) = lose_to_rename(
        &c,
        json!([
            {"op":"update","id":"AS-1","expected_version":"v:9","set":{"serial":"SECRET-9"}},
            {"op":"for_each","values":["VSECRET"],"template":{"op":"create","kind":"asset","fields":{"name":"n","serial":"{value}"}}}
        ]),
    );
    assert!(
        !sc.to_string().contains("SECRET") && !text.contains("SECRET"),
        "{text}"
    );
    assert!(sc["error"]["replan"].is_null(), "{sc}");
    assert!(
        sc["error"]["replan_note"]
            .as_str()
            .unwrap()
            .contains("{value}")
    );
}

#[test]
fn plan_refuses_the_placeholder_and_the_read_mask_with_pointers() {
    let c = core();
    seed(&c);
    let mask = flynnos_items::schema::MASK;
    let (sc, err, text) = call(
        &c,
        "plan",
        json!({"ops":[
            {"op":"update","id":"AS-1","expected_version":"v:1","set":{"serial":"<sensitive>"}},
            {"op":"update","id":"AS-1","expected_version":"v:1","set":{"serial": mask}},
            {"op":"for_each","values":["ok", "<sensitive>"],"template":{"op":"create","kind":"asset","fields":{"name":"n","serial":"<sensitive>"},"set":{"serial": mask}}}
        ]}),
    );
    assert!(err, "{sc}");
    assert!(text.contains("supply the real value"), "{text}");
    let s = sc.to_string();
    for at in [
        "/ops/0/set/serial",
        "/ops/1/set/serial",
        "/ops/2/template/fields/serial",
        "/ops/2/template/set/serial",
        "/ops/2/values/1",
    ] {
        assert!(s.contains(at), "{at} missing: {s}");
    }
}

#[test]
fn brief_more_then_history_returns_the_whole_young_ledger() {
    let c = core();
    let values: Vec<String> = (0..15).map(|i| format!("a{i}")).collect();
    let (p, _, _) = call(
        &c,
        "plan",
        json!({"ops":[{"op":"for_each","values":values,"template":{"op":"create","kind":"asset","fields":{"name":"{value}"}}}]}),
    );
    let (_, err, _) = call(
        &c,
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "key-sens-4001"}),
    );
    assert!(!err);
    let (sc, _, _) = call(&c, "brief", json!({"limit": 5}));
    assert_eq!(sc["changes"]["total"], 15, "{sc}");
    assert_eq!(sc["changes"]["more"], true);
    let more = &sc["changes"]["more_call"];
    assert_eq!(more["tool"], "history");
    assert!(more["arguments"].get("since").is_none(), "{more}");
    let (h, err, _) = call(&c, "history", more["arguments"].clone());
    assert!(!err);
    assert_eq!(
        (h["total"].clone(), h["shown"].clone()),
        (json!(15), json!(15)),
        "{h}"
    );
    assert_eq!(h["entries"][0]["seq"], 0);
}

#[test]
fn a_substitution_inside_a_sensitive_compound_gets_no_replan() {
    let c = core();
    seed(&c);
    let (sc, text) = lose_to_rename(
        &c,
        json!([
            {"op":"update","id":"AS-1","expected_version":"v:9","set":{"serial":"SECRET-9"}},
            {"op":"for_each","values":["VSECRET"],"template":{"op":"create","kind":"asset","fields":{"name":"n","keys":[{"text":"{value}","done":false}]}}}
        ]),
    );
    assert!(
        !sc.to_string().contains("SECRET") && !text.contains("SECRET"),
        "{text}"
    );
    assert!(sc["error"]["replan"].is_null(), "{sc}");
}

#[test]
fn the_read_mask_is_refused_in_sensitive_fields_only_and_nested() {
    let c = core();
    seed(&c);
    let mask = flynnos_items::schema::MASK;
    // a normal field may hold bullets
    let (sc, err, _) = call(
        &c,
        "plan",
        json!({"ops":[{"op":"update","id":"AS-1","expected_version":"v:1","set":{"name": mask}}]}),
    );
    assert!(!err, "{sc}");
    // a Sensitive compound with a placeholder or the mask inside is refused, with a pointer
    for bad in ["<sensitive>", mask] {
        let (sc, err, _) = call(
            &c,
            "plan",
            json!({"ops":[{"op":"update","id":"AS-1","expected_version":"v:1","set":{"keys":[{"text": bad,"done":false}]}}]}),
        );
        assert!(err, "{sc}");
        assert!(sc.to_string().contains("/ops/0/set/keys"), "{sc}");
    }
}

#[test]
fn history_shows_the_writers_role_and_reason() {
    let c = core();
    let (p, err, _) = call(
        &c,
        "plan",
        json!({"ops":[{"op":"create","kind":"asset","fields":{"name":"gen"}}]}),
    );
    assert!(!err, "{p}");
    call(
        &c,
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "key-hist-0001"}),
    );
    let (p, err, _) = call(
        &c,
        "plan",
        json!({"ops":[{"op":"update","id":"AS-1","expected_version":"v:1","set":{"name":"genset"},"reason":"the label says genset"}]}),
    );
    assert!(!err, "{p}");
    call(
        &c,
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "key-hist-0002"}),
    );
    let (h, err, _) = call(&c, "history", json!({"id":"AS-1"}));
    assert!(!err, "{h}");
    let s = h.to_string();
    assert!(s.contains("\"role\":\"agent\""), "{h}");
    // one reasons shape everywhere (FT-372): a list, never a singular reason
    assert!(s.contains("\"reasons\":[\"the label says genset\"]"), "{h}");
    assert!(!s.contains("\"reason\":"), "{h}");
}

/// FT-343: one inline update keeps the sensitive-field checks: a placeholder
/// is refused, a stale version is a conflict whose answer holds no secret,
/// and a good update applies without echoing the value.
#[test]
fn an_inline_update_keeps_the_sensitive_field_checks() {
    let c = core();
    let (p, _, _) = call(
        &c,
        "plan",
        json!({"ops":[{"op":"create","kind":"asset","fields":{"name":"gen","serial":"SECRET-1"}}]}),
    );
    call(
        &c,
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "key-sens-2001"}),
    );
    // a read mask or the replan placeholder is not a value
    let (sc, err, _) = call(
        &c,
        "apply",
        json!({"ops":[{"op":"update","id":"AS-1","expected_version":"v:1","set":{"serial":"<sensitive>"}}],
            "idempotency_key": "key-sens-2002"}),
    );
    assert!(err);
    assert_eq!(sc["error"]["code"], "invalid_argument");
    // a good one applies in one call and the result holds no secret
    let (sc, err, text) = call(
        &c,
        "apply",
        json!({"ops":[{"op":"update","id":"AS-1","expected_version":"v:1","set":{"serial":"SECRET-2"}}],
            "idempotency_key": "key-sens-2003"}),
    );
    assert!(!err, "{text}");
    assert_eq!(sc["mws"]["items"][0]["version"], "v:2");
    assert!(!text.contains("SECRET"), "{text}");
    // the same stale version again overlaps: a conflict with a masked value
    let (sc, err, text) = call(
        &c,
        "apply",
        json!({"ops":[{"op":"update","id":"AS-1","expected_version":"v:1","set":{"serial":"SECRET-3"}}],
            "idempotency_key": "key-sens-2004"}),
    );
    assert!(err);
    assert_eq!(sc["error"]["code"], "conflict", "{text}");
    assert_eq!(sc["error"]["conflicts"][0]["overlap"][0]["field"], "serial");
    assert!(!text.contains("SECRET"), "{text}");
}
