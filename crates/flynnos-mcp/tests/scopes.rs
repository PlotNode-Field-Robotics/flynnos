//! Remote callers: scopes on the identity are checked on every call, the
//! tool list follows them, and the `remote-` agent prefix is reserved.

use disc_store_file::MemStore;
use flynnos_auth::ScopeSet;
use flynnos_items::TestSchema;
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::core::RemoteIdentity;
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_tron::{Plugins, Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;

fn core() -> Core<MemStore> {
    let tron = Tron::boot(
        MemStore::new(),
        Plugins::schema_only(Arc::new(TestSchema::default())),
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

fn remote(scopes: ScopeSet) -> Ident {
    Ident {
        actor: Some(Actor {
            agent: "remote-claude".into(),
            session: "g0123456789ab.s1".into(),
        }),
        door: flynnos_sextant::Door::Local,
        scopes: Some(scopes),
    }
}

fn call(c: &Core<MemStore>, name: &str, args: Value, w: &Ident) -> (Value, bool) {
    let r = c.call(name, args.as_object().cloned(), w);
    (
        r.structured_content.unwrap_or(Value::Null),
        r.is_error.unwrap_or(false),
    )
}

fn plan_ops() -> Value {
    json!({"ops": [{"op":"create","kind":"epic","as":"$e","fields":{"title":"Ship it"}}]})
}

fn total(c: &Core<MemStore>) -> u64 {
    let local = Ident::local(Some(Actor {
        agent: "local".into(),
        session: "s".into(),
    }));
    let (sc, err) = call(
        c,
        "find",
        json!({"queries": [{"count_only": true}]}),
        &local,
    );
    assert!(!err, "{sc}");
    sc["results"][0]["counts"]["total"]
        .as_u64()
        .or_else(|| sc["counts"]["total"].as_u64())
        .unwrap_or(0)
}

#[test]
fn a_read_only_grant_is_refused_on_every_write_tool_and_writes_nothing() {
    let c = core();
    let ro = remote(ScopeSet::read_only());
    let full = remote(ScopeSet::full_agent());
    // a real plan, made by a full grant, so apply has something to apply
    let (p, err) = call(&c, "plan", plan_ops(), &full);
    assert!(!err, "{p}");
    let writes: Vec<&str> = c
        .catalog
        .iter()
        .filter(|t| t.write)
        .map(|t| t.name)
        .collect();
    assert_eq!(writes.len(), 10, "{writes:?}");
    for name in &writes {
        let args = match *name {
            "apply" => json!({"plan_id": p["plan_id"], "idempotency_key": "key-scope-0001"}),
            "upload" => json!({"files": [{"base64": "aGk=", "filename": "hi.txt"}],
                "idempotency_key": "key-scope-0003"}),
            "device_copy" => json!({"device": "x", "to": "arcade", "path": "/x", "why": "x"}),
            "home_assistant" => json!({"do": "ws", "name": "call_service", "why": "x"}),
            "screen" => json!({"do": "power", "press": "power", "why": "x"}),
            "tv" => json!({"do": "show", "text": "x", "why": "x"}),
            "device" => json!({"do": "run", "device": "x", "command": "true", "why": "x"}),
            _ => {
                json!({"ids": ["FT-1"], "id": "FT-1", "text": "x", "idempotency_key": "key-scope-0002"})
            }
        };
        let (sc, err) = call(&c, name, args, &ro);
        assert!(err, "{name}: {sc}");
        assert_eq!(sc["error"]["code"], "not_permitted", "{name}: {sc}");
        assert_eq!(sc["error"]["needs_scope"], "flynnos:write", "{name}: {sc}");
    }
    assert_eq!(total(&c), 0, "nothing was written");
    // every read tool still works for it
    for (name, args) in [
        ("brief", json!({})),
        ("find", json!({"queries": [{"count_only": true}]})),
        ("plan", plan_ops()),
    ] {
        let (sc, err) = call(&c, name, args, &ro);
        assert!(!err, "{name}: {sc}");
    }
    // and the full grant can apply
    let (sc, err) = call(
        &c,
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "key-scope-0003"}),
        &full,
    );
    assert!(!err, "{sc}");
    assert_eq!(total(&c), 1);
}

#[test]
fn every_write_form_is_refused_for_a_read_only_grant() {
    let c = core();
    let ro = remote(ScopeSet::read_only());
    let k = |n: u32| format!("key-form-{n:04}");
    for (name, args) in [
        // apply with inline ops: capture, tag, comments, mark_seen
        (
            "apply",
            json!({"ops": [{"op":"capture","subject":"x"}], "idempotency_key": k(1)}),
        ),
        (
            "apply",
            json!({"ops": [{"op":"tag","id":"FT-1","tag":"x"}], "idempotency_key": k(2)}),
        ),
        (
            "apply",
            json!({"ops": [{"op":"comment","id":"FT-1","text":"x"}], "idempotency_key": k(3)}),
        ),
        (
            "apply",
            json!({"ops": [{"op":"mark_seen","ids":["FT-1"]}], "idempotency_key": k(4)}),
        ),
        // the batch forms
        (
            "claim",
            json!({"ids": ["FT-1", "FT-2"], "idempotency_key": k(5)}),
        ),
        (
            "release",
            json!({"disposition":"done","claims": [{"id":"FT-1","claim_key":"c"}], "idempotency_key": k(6)}),
        ),
        (
            "comment",
            json!({"comments": [{"id":"FT-1","text":"x"}], "idempotency_key": k(7)}),
        ),
    ] {
        let (sc, err) = call(&c, name, args.clone(), &ro);
        assert!(err, "{name} {args}: {sc}");
        assert_eq!(sc["error"]["code"], "not_permitted", "{name} {args}: {sc}");
    }
    assert_eq!(total(&c), 0, "nothing was written");
}

#[test]
fn a_grant_with_no_scopes_can_do_nothing() {
    let c = core();
    let none = remote(ScopeSet::new());
    for t in &c.catalog {
        let (sc, err) = call(&c, t.name, json!({}), &none);
        assert!(err, "{}: {sc}", t.name);
        assert_eq!(sc["error"]["code"], "not_permitted", "{}: {sc}", t.name);
    }
}

#[test]
fn local_callers_are_unchanged() {
    let c = core();
    let local = Ident::local(Some(Actor {
        agent: "claude".into(),
        session: "s".into(),
    }));
    assert!(c.catalog.iter().all(|t| local.may_use(t)));
    let (p, err) = call(&c, "plan", plan_ops(), &local);
    assert!(!err, "{p}");
    let (sc, err) = call(
        &c,
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "key-local-0001"}),
        &local,
    );
    assert!(!err, "{sc}");
}

#[test]
fn the_tool_list_follows_the_scopes() {
    let c = core();
    let names = |w: &Ident| -> Vec<&str> {
        c.catalog
            .iter()
            .filter(|t| w.may_use(t))
            .map(|t| t.name)
            .collect()
    };
    assert_eq!(
        names(&remote(ScopeSet::read_only())),
        ["brief", "find", "get", "history", "recall", "plan"]
    );
    assert_eq!(
        names(&remote(ScopeSet::full_agent())).len(),
        c.catalog.len()
    );
    assert!(names(&remote(ScopeSet::new())).is_empty());
}

fn parts_with(headers: &[(&str, &str)], remote: Option<RemoteIdentity>) -> rmcp::model::Extensions {
    let mut b = http::Request::builder().uri("/mcp");
    for (k, v) in headers {
        b = b.header(*k, *v);
    }
    let mut req = b.body(()).unwrap();
    if let Some(r) = remote {
        req.extensions_mut().insert(r);
    }
    let (parts, ()) = req.into_parts();
    let mut ext = rmcp::model::Extensions::new();
    ext.insert(parts);
    ext
}

#[test]
fn the_grant_identity_beats_headers_and_remote_names_cannot_be_claimed() {
    use flynnos_mcp::server::ident_of;
    // a remote identity: headers are ignored
    let ext = parts_with(
        &[("x-flynnos-agent", "someone-else")],
        Some(RemoteIdentity {
            agent: "remote-claude".into(),
            session: "g1.s1".into(),
            scopes: ScopeSet::read_only(),
        }),
    );
    let w = ident_of(&None, &ext);
    assert_eq!(w.actor.as_ref().unwrap().agent, "remote-claude");
    assert_eq!(w.scopes, Some(ScopeSet::read_only()));
    // a local HTTP client may not claim a remote name
    let ext = parts_with(&[("x-flynnos-agent", "remote-claude")], None);
    let w = ident_of(&None, &ext);
    assert!(w.actor.is_none());
    assert!(w.scopes.is_none());
    // an ordinary header name still works locally
    let ext = parts_with(&[("x-flynnos-agent", "claude")], None);
    assert_eq!(ident_of(&None, &ext).actor.unwrap().agent, "claude");
}

#[test]
fn the_hub_hello_refuses_remote_names() {
    let h = |agent: &str| {
        flynnos_mcp::hub::Hello::parse(
            &json!({"flynnos_hub": 1, "agent": agent, "session": "s"}).to_string(),
        )
    };
    assert!(h("claude").is_ok());
    assert!(h("remote-claude").unwrap_err().contains("remote-"));
}
