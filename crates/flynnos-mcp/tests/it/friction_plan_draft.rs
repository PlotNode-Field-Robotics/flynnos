//! FT-1643: one bad value no longer costs a resend of every op. A refused
//! plan keeps its ops as a draft, `fix_draft` sends only the corrections,
//! and the fixed ops pass every check as if sent whole. Synthetic data.

use crate::common::{RecordingDoor, agent, core_of, first_created, rich_schema};
use disc_store_file::MemStore;
use flynnos_items::model::Actor;
use flynnos_items::schema::{FieldSpec, FieldType, KindSpec, LinkType};
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_items::{Schema, TestSchema};
use flynnos_mcp::hub::allow::AllowSpec;
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_tron::{Plugins, Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;

/// `n` creates, big enough to be worth keeping.
fn creates(n: usize) -> Vec<Value> {
    (0..n)
        .map(|i| {
            json!({"op":"create","kind":"task","fields":{"title":format!("item {i:02}"),
                "status":"todo","description":"a made-up line of text for this item"}})
        })
        .collect()
}

/// `n` creates, the one at `bad` with a status that is no status.
fn one_bad(n: usize, bad: usize) -> Value {
    let mut ops = creates(n);
    ops[bad]["fields"]["status"] = json!("nope");
    json!({ "ops": ops })
}

fn fix(draft: &Value, edits: Value) -> Value {
    json!({"ops":[{"op":"fix_draft","draft":draft,"edits":edits}]})
}

fn set_status(n: usize) -> Value {
    json!([{"at":format!("/ops/{n}/fields"),"set":{"status":"todo"}}])
}

fn refused(r: (Value, bool), code: &str) -> Value {
    assert!(r.1, "not refused: {}", r.0);
    assert_eq!(r.0["error"]["code"], code, "{}", r.0);
    r.0
}

fn apply(d: &RecordingDoor, plan: &Value, key: &str) -> Value {
    d.ok(
        "apply",
        json!({"plan_id":plan["plan_id"],"idempotency_key":key}),
    )
}

fn created(r: &Value) -> usize {
    r["data"]["created_ids"].as_array().map_or(0, Vec::len)
}

#[test]
fn only_the_fix_is_sent_again_until_the_plan_passes() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let sc = refused(a.call("plan", one_bad(19, 7)), "invalid_argument");
    let first = sc["error"]["draft"]["id"].clone();
    assert_eq!(sc["error"]["draft"]["ops"], 19, "{sc}");
    let next = &sc["error"]["legal_next"][0];
    assert_eq!(next["tool"], "plan", "{sc}");
    assert_eq!(next["args"]["ops"][0]["draft"], first, "{sc}");
    assert_eq!(
        next["args"]["ops"][0]["edits"][0]["at"], "/ops/7/fields",
        "{sc}"
    );
    assert!(!sc.to_string().contains("made-up line"), "{sc}");
    // a second mistake in the fix: the new draft holds the first fix
    let mut edits = set_status(7);
    edits
        .as_array_mut()
        .unwrap()
        .push(json!({"at":"/ops/3/fields","set":{"priority":9}}));
    let sc = refused(a.call("plan", fix(&first, edits)), "invalid_argument");
    let second = sc["error"]["draft"]["id"].clone();
    assert_ne!(first, second, "{sc}");
    assert!(sc.to_string().contains("/ops/3/fields/priority"), "{sc}");
    refused(a.call("plan", fix(&first, json!([]))), "plan_not_found");
    // a bad edit consumes nothing
    for bad in [
        json!([{"at":"/ops/99/fields","set":{"priority":1}}]),
        json!([{"at":"/ops/3/fields","sett":{"priority":1}}]),
        json!([{"at":"/ops/3/fields","unset":["no_such_key"]}]),
        json!([{"add":{"op":"fix_draft","draft":second}}]),
    ] {
        refused(a.call("plan", fix(&second, bad)), "invalid_argument");
    }
    let p = a.ok(
        "plan",
        fix(
            &second,
            json!([{"at":"/ops/3/fields","unset":["priority"]}]),
        ),
    );
    assert_eq!(created(&apply(&a, &p, "k-draft-0001")), 19);
    // used up
    refused(a.call("plan", fix(&second, json!([]))), "plan_not_found");
}

#[test]
fn for_each_and_handles_survive_drop_and_insert() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let long = "a made-up line of text. ".repeat(30);
    let sc = refused(
        a.call(
            "plan",
            json!({"ops":[
                {"op":"create","kind":"epic","as":"$e","fields":{"title":"shed","description":long}},
                {"op":"create","kind":"task","fields":{"title":"not wanted"}},
                {"op":"for_each","values":["roof","door"],"template":{"op":"create","kind":"task",
                    "parent":"$e","fields":{"title":"{i}: {value}","status":"nope"}}}
            ]}),
        ),
        "invalid_argument",
    );
    // every index is the one in the refused ops, whatever is dropped or added
    let p = a.ok(
        "plan",
        fix(
            &sc["error"]["draft"]["id"],
            json!([
                {"at":"/ops/1","drop":true},
                {"add":{"op":"create","kind":"task","parent":"$e","fields":{"title":"first"}},"at":"/ops/2"},
                {"at":"/ops/2/template/fields","set":{"status":"todo"}},
                {"at":"/ops/2","set":{"values":["roof","door","floor"]}},
                {"add":{"op":"create","kind":"task","parent":"$e","fields":{"title":"last"}}}
            ]),
        ),
    );
    // the epic, "first", three from the values, "last"
    assert_eq!(created(&apply(&a, &p, "k-draft-0101")), 6);
}

#[test]
fn a_draft_is_one_callers_and_is_not_kept_for_long() {
    let clock = Arc::new(ManualClock::new(10_000_000));
    let tron = Tron::boot(
        MemStore::new(),
        Plugins::schema_only(Arc::new(TestSchema::default())),
        TronConfig::default(),
        clock.clone(),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    let core = Core::new(
        Arc::new(tron),
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: HomeZone::default(),
        },
    );
    let a = RecordingDoor::new(&core, agent("a"));
    let draft = |d: &RecordingDoor| {
        refused(d.call("plan", one_bad(8, 0)), "invalid_argument")["error"]["draft"]["id"].clone()
    };
    let id = draft(&a);
    let mut elsewhere: Ident = agent("a");
    elsewhere.actor = Some(Actor {
        agent: "a".into(),
        session: "a-other".into(),
    });
    for who in [elsewhere, agent("b")] {
        let other = RecordingDoor::new(&core, who);
        refused(
            other.call("plan", fix(&id, set_status(0))),
            "plan_not_found",
        );
    }
    a.ok("plan", fix(&id, set_status(0)));
    // four per agent: the fifth pushes out the oldest
    let ids: Vec<Value> = (0..5).map(|_| draft(&a)).collect();
    refused(
        a.call("plan", fix(&ids[0], set_status(0))),
        "plan_not_found",
    );
    a.ok("plan", fix(&ids[1], set_status(0)));
    // ten minutes
    clock.advance(600_001);
    refused(
        a.call("plan", fix(&ids[4], set_status(0))),
        "plan_not_found",
    );
    // small ops are cheaper to send again than to keep
    let sc = refused(a.call("plan", one_bad(1, 0)), "invalid_argument");
    assert!(sc["error"].get("draft").is_none(), "{sc}");
}

#[test]
fn a_narrow_door_judges_the_fixed_ops() {
    let wide = core_of(rich_schema());
    let narrow = wide
        .for_client(wide.cfg.clone())
        .with_door_allow(Some(AllowSpec::parse("plan", Some("create")).unwrap()));
    let n = RecordingDoor::new(&narrow, agent("periscope"));
    let sc = refused(n.call("plan", one_bad(8, 0)), "invalid_argument");
    let id = sc["error"]["draft"]["id"].clone();
    for edits in [
        json!([{"add":{"op":"close","id":"FT-1"}}]),
        json!([{"at":"/ops/0","set":{"op":"close"}}]),
        json!([{"add":{"op":"for_each","values":["FT-1"],"template":{"op":"close","id":"{value}"}}}]),
    ] {
        refused(n.call("plan", fix(&id, edits)), "not_permitted");
    }
    n.ok("plan", fix(&id, set_status(0)));
}

#[test]
fn versions_and_claims_are_still_checked() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let b = RecordingDoor::new(&core, agent("b"));
    let id = a.make_item(
        "task",
        json!({"title":"gate","status":"todo"}),
        "k-draft-0201",
    );
    let mut ops = creates(8);
    ops.push(json!({"op":"update","id":id,"set":{"priority":1}}));

    // no version: the ready call holds it, and nothing else
    let sc = refused(a.call("plan", json!({ "ops": ops })), "version_required");
    let ready = sc["error"]["legal_next"][0]["args"].clone();
    assert_eq!(
        ready["ops"][0]["edits"],
        json!([{"at":"/ops/8","set":{"expected_version":"v:1"}}]),
        "{sc}"
    );
    a.ok("plan", ready);

    // a stale version stays stale through a draft, and is not filled in
    b.ok(
        "apply",
        json!({"ops":[{"op":"update","id":id,"expected_version":"v:1","set":{"priority":3}}],"idempotency_key":"k-draft-0202"}),
    );
    ops[8]["expected_version"] = json!("v:1");
    let sc = refused(a.call("plan", json!({ "ops": ops })), "conflict");
    assert!(sc["error"]["replan"].is_null(), "{sc}");
    let next = &sc["error"]["legal_next"][0]["args"]["ops"][0];
    assert_eq!(next["op"], "fix_draft", "{sc}");
    assert!(!next["edits"].to_string().contains("v:2"), "{sc}");
    let draft = sc["error"]["draft"]["id"].clone();
    refused(a.call("plan", fix(&draft, json!([]))), "conflict");

    // someone else's claim locks the fixed plan too
    b.ok(
        "claim",
        json!({"ids":[id],"ttl_s":600,"idempotency_key":"k-draft-0203"}),
    );
    ops[8]["expected_version"] = json!("v:2");
    let sc = refused(a.call("plan", json!({ "ops": ops })), "locked");
    let draft = sc["error"]["draft"]["id"].clone();
    refused(a.call("plan", fix(&draft, json!([]))), "locked");
}

#[test]
fn fix_draft_is_alone_and_only_for_plan() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let sc = refused(a.call("plan", one_bad(8, 0)), "invalid_argument");
    let id = sc["error"]["draft"]["id"].clone();
    let mut mixed = fix(&id, set_status(0));
    mixed["ops"]
        .as_array_mut()
        .unwrap()
        .push(creates(1)[0].clone());
    let sc = refused(a.call("plan", mixed), "invalid_argument");
    assert!(sc.to_string().contains("only op"), "{sc}");
    let mut inline = fix(&id, set_status(0));
    inline["idempotency_key"] = json!("k-draft-0301");
    let sc = refused(a.call("apply", inline), "invalid_argument");
    assert!(sc.to_string().contains("goes to plan"), "{sc}");
    // neither refusal used the draft
    let p = a.ok("plan", fix(&id, set_status(0)));
    first_created(&apply(&a, &p, "k-draft-0302"));
}

#[test]
fn a_ready_call_sent_back_unfilled_is_refused() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let id = a.make_item("task", json!({"title":"gate"}), "k-draft-0401");
    let mut ops = creates(8);
    ops.push(json!({"op":"update","id":id,"expected_version":"v:1",
        "set":{"description":"x".repeat(4001)}}));
    let sc = refused(a.call("plan", json!({ "ops": ops })), "invalid_argument");
    let draft = sc["error"]["draft"]["id"].clone();
    let unfilled = [
        sc["error"]["legal_next"][0]["args"].clone(),
        fix(&draft, json!("<your edits>")),
        fix(&draft, json!([{"at":"/ops/8/set","set":{"<key>":"text"}}])),
        fix(
            &draft,
            json!([{"at":"/ops/8","set":{"set":{"tags":["<fixed value>"]}}}]),
        ),
        fix(
            &draft,
            json!([{"add":{"op":"for_each","values":["<fixed value>"],
                "template":{"op":"create","kind":"task","fields":{"title":"{value}"}}}}]),
        ),
    ];
    for args in unfilled {
        let sc = refused(a.call("plan", args), "invalid_argument");
        assert!(sc.to_string().contains("hold a blank"), "{sc}");
        assert!(sc.get("plan_id").is_none(), "{sc}");
    }
    // real text that only quotes a blank is text
    a.ok(
        "plan",
        fix(
            &draft,
            json!([{"at":"/ops/8/set","set":{"description":"type <fixed value> here"}}]),
        ),
    );
}

#[test]
fn a_bad_list_element_offers_the_whole_list() {
    let core = core_of(rich_schema());
    let a = RecordingDoor::new(&core, agent("a"));
    let mut ops = creates(8);
    ops[2]["fields"]["tags"] = json!(["a", "b", "c", "x".repeat(50)]);
    let sc = refused(a.call("plan", json!({ "ops": ops })), "invalid_argument");
    let mut ready = sc["error"]["legal_next"][0]["args"].clone();
    assert_eq!(
        ready["ops"][0]["edits"],
        json!([{"at":"/ops/2/fields","set":{"tags":"<fixed value>"}}]),
        "{sc}"
    );
    ready["ops"][0]["edits"][0]["set"]["tags"] = json!(["a", "b"]);
    a.ok("plan", ready);
}

struct Secrets(Vec<KindSpec>);

impl Schema for Secrets {
    fn name(&self) -> &str {
        "secrets-test/1"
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

#[test]
fn a_kept_draft_echoes_no_value() {
    let core = core_of_secrets();
    let a = RecordingDoor::new(&core, agent("a"));
    let mut ops: Vec<Value> = (0..10)
        .map(|i| {
            json!({"op":"create","kind":"asset",
                "fields":{"name":format!("thing {i}"),"serial":format!("MADEUP-{i}")}})
        })
        .collect();
    ops[4]["fields"]["name"] = json!("x".repeat(80));
    let sc = refused(a.call("plan", json!({ "ops": ops })), "invalid_argument");
    assert!(!sc.to_string().contains("MADEUP"), "{sc}");
    let draft = sc["error"]["draft"]["id"].clone();
    a.ok(
        "plan",
        fix(
            &draft,
            json!([{"at":"/ops/4/fields","set":{"name":"thing 4"}}]),
        ),
    );
}

fn core_of_secrets() -> Core<MemStore> {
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
        Plugins::schema_only(Arc::new(Secrets(vec![kind]))),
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
            time_zone: HomeZone::default(),
        },
    )
}
