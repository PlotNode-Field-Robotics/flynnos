//! LIGHTCYCLE through the server: every tool call becomes events, plans and
//! applies carry their ghost ops and receipt, failures carry a code, and no
//! Sensitive value appears in any event. Synthetic data only.

use disc_store_file::MemStore;
use flynnos_items::Schema;
use flynnos_items::model::Actor;
use flynnos_items::schema::{FieldSpec, FieldType, KindSpec, LinkType};
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{CallMeta, Config, Core, Ident};
use flynnos_tron::{Plugins, Tron, TronConfig};
use lightcycle::view::{CallState, aggregate, reconstruct};
use lightcycle::{Event, Kind};
use serde_json::{Value, json};
use std::sync::Arc;

struct Assets(Vec<KindSpec>);

impl Schema for Assets {
    fn name(&self) -> &str {
        "lightcycle-test/1"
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
                FieldType::Sensitive(Box::new(FieldType::Text { max: 20 })),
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
            default_actor: None,
            time_zone: flynnos_platform::HomeZone::default(),
        },
    )
}

fn who(agent: &str) -> Ident {
    Ident {
        actor: Some(Actor {
            agent: agent.into(),
            session: "s".into(),
        }),
    }
}

fn call(c: &Core<MemStore>, name: &str, args: Value) -> (Value, bool) {
    let r = c.call(name, args.as_object().cloned(), &who("a"));
    (
        r.structured_content.clone().unwrap_or(Value::Null),
        r.is_error.unwrap_or(false),
    )
}

fn terminal(evs: &[Event]) -> Vec<&Event> {
    evs.iter().filter(|e| e.is_terminal()).collect()
}

#[test]
fn a_plan_and_apply_become_one_turn_with_ghost_ops_and_a_receipt() {
    let c = core();
    let sub = c.activity.subscribe();
    call(&c, "brief", json!({}));
    let (p, err) = call(
        &c,
        "plan",
        json!({"ops":[{"op":"create","kind":"asset","as":"$a","fields":{"name":"pump"}},{"op":"create","kind":"asset","fields":{"name":"valve"}}]}),
    );
    assert!(!err, "{p}");
    let (a, err) = call(
        &c,
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "key-lc-0001"}),
    );
    assert!(!err, "{a}");
    call(&c, "find", json!({}));

    let evs = c.activity.snapshot();
    assert_eq!(sub.drain(), evs, "the subscriber sees the ring, in order");
    let turns = c.activity.turns();
    assert_eq!(turns.len(), 2, "the apply closed the first turn");
    let t = reconstruct(&evs, turns[0]);
    let tools: Vec<&str> = t.calls.iter().filter_map(|s| s.tool.as_deref()).collect();
    assert_eq!(tools, ["brief", "plan", "apply"]);
    assert_eq!((t.ok, t.failed, t.running, t.partial), (3, 0, 0, false));
    assert_eq!(t.calls[0].group.as_deref(), Some("system"));
    let ghost = &t.plans[0];
    assert_eq!(ghost.plan_id, p["plan_id"].as_str().unwrap());
    let targets: Vec<&str> = ghost.ops.iter().map(|o| o.target.as_str()).collect();
    assert_eq!(targets, ["$a", "new asset"]);
    let receipt = a["data"]["ledger"]["receipt"].as_str().unwrap();
    assert_eq!(
        ghost.applied_by.as_ref().and_then(|(_, r)| r.as_deref()),
        Some(receipt)
    );
    assert_eq!(t.applies[0].applied_ops, 2);
    assert_eq!(t.applies[0].items_touched, 2);
    assert!(t.calls[2].text.starts_with(receipt));

    let next = reconstruct(&evs, turns[1]);
    assert_eq!(next.calls[0].tool.as_deref(), Some("find"));
    assert!(
        next.calls[0].text.contains("rows"),
        "{}",
        next.calls[0].text
    );

    let agg = aggregate(&evs);
    let groups: Vec<(&str, u32)> = agg.iter().map(|g| (g.group.as_str(), g.calls)).collect();
    assert_eq!(groups, [("items", 3), ("system", 1)]);
}

#[test]
fn failures_end_with_their_code() {
    let c = core();
    let (_, err) = call(
        &c,
        "apply",
        json!({"plan_id": "pl-999", "idempotency_key": "key-lc-0002"}),
    );
    assert!(err);
    call(&c, "nope", json!({}));
    call(&c, "get", json!({"ids": []}));
    let evs = c.activity.snapshot();
    let codes: Vec<String> = terminal(&evs)
        .iter()
        .map(|e| match &e.kind {
            Kind::CallFailed { code, .. } => code.clone(),
            k => panic!("expected a failure, got {k:?}"),
        })
        .collect();
    assert_eq!(
        codes,
        ["plan_not_found", "invalid_argument", "invalid_argument"]
    );
    // a failed apply does not close the turn and makes no ApplyResult
    assert_eq!(c.activity.turns().len(), 1);
    assert!(
        !evs.iter()
            .any(|e| matches!(e.kind, Kind::ApplyResult { .. }))
    );
    let t = reconstruct(&evs, evs[0].turn_id);
    assert!(matches!(t.calls[0].state, CallState::Failed { .. }));
}

#[test]
fn no_sensitive_value_reaches_any_event() {
    let c = core();
    let (p, err) = call(
        &c,
        "plan",
        json!({"ops":[{"op":"create","kind":"asset","fields":{"name":"gen","serial":"SECRET-1"}}]}),
    );
    assert!(!err);
    call(
        &c,
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "key-lc-0003"}),
    );
    // a value too long for the field: the refusal may name it
    call(
        &c,
        "plan",
        json!({"ops":[{"op":"update","id":"AS-1","expected_version":"v:1","set":{"serial":"SECRET-TOO-LONG-FOR-THE-FIELD-0123456789"}}]}),
    );
    // a stale version: a conflict
    call(
        &c,
        "plan",
        json!({"ops":[{"op":"update","id":"AS-1","expected_version":"v:9","set":{"serial":"SECRET-3"}}]}),
    );
    // a filter on a sensitive field is refused
    call(&c, "find", json!({"filter":{"serial":"SECRET-1"}}));
    call(&c, "find", json!({"text":"SECRET"}));
    call(&c, "get", json!({"ids":["AS-1"],"view":"full"}));
    call(&c, "get", json!({"ids":["AS-1"],"view":"history"}));
    call(&c, "history", json!({"id":"AS-1"}));
    let evs = c.activity.snapshot();
    assert!(evs.len() >= 18, "{}", evs.len());
    assert!(terminal(&evs).iter().any(|e| e.ok() == Some(false)));
    let all = format!("{evs:?}");
    // the search text itself is not a sensitive field, so it is not looked
    // for here; it does not reach events either, since args never do
    assert!(
        !all.contains("SECRET-"),
        "a sensitive value reached an event: {all}"
    );
}

#[test]
fn concurrent_calls_from_two_agents_stay_apart() {
    let c = Arc::new(core());
    let threads: Vec<_> = ["a", "b"]
        .into_iter()
        .map(|agent| {
            let c = c.clone();
            std::thread::spawn(move || {
                for _ in 0..20 {
                    c.call("find", json!({}).as_object().cloned(), &who(agent));
                }
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    let evs = c.activity.snapshot();
    assert_eq!(evs.len(), 80);
    assert!(evs.windows(2).all(|w| w[0].seq < w[1].seq));
    let turns = c.activity.turns();
    assert_eq!(turns.len(), 2, "one turn per agent session");
    for t in turns {
        let tl = reconstruct(&evs, t);
        assert_eq!((tl.calls.len(), tl.ok), (20, 20));
    }
}

#[test]
fn an_explicit_turn_key_from_the_transport_is_used() {
    let c = core();
    let m = |k: &str| CallMeta {
        turn: Some(k.into()),
        mcp_session: None,
    };
    let args = || json!({}).as_object().cloned();
    c.call_with("find", args(), &who("a"), &m("turn-1"));
    c.call_with("brief", args(), &who("a"), &m("turn-2"));
    c.call_with(
        "get",
        json!({"ids":["AS-1"]}).as_object().cloned(),
        &who("a"),
        &m("turn-1"),
    );
    let turns = c.activity.turns();
    assert_eq!(turns.len(), 2);
    let t1 = reconstruct(&c.activity.recent(turns[0]), turns[0]);
    let tools: Vec<&str> = t1.calls.iter().filter_map(|s| s.tool.as_deref()).collect();
    assert_eq!(tools, ["find", "get"]);
}
