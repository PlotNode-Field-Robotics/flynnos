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
        scopes: None,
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
    call(&c, "find", json!({"queries":[{}]}));

    let evs = c.activity.snapshot();
    let got: Vec<Event> = sub.drain().iter().map(|e| Event::clone(e)).collect();
    assert_eq!(got, evs, "the subscriber sees the ring, in order");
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
        next.calls[0].text.contains("results"),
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
    call(
        &c,
        "find",
        json!({"queries":[{"filter":{"serial":"SECRET-1"}}]}),
    );
    call(&c, "find", json!({"queries":[{"text":"SECRET"}]}));
    call(&c, "get", json!({"ids":["AS-1"],"view":"full"}));
    call(&c, "get", json!({"ids":["AS-1"],"view":"history"}));
    call(&c, "history", json!({"id":"AS-1"}));
    // markers, keys and argument names are caller text: never echoed
    call(&c, "history", json!({"since":"SECRET-SINCE-abc"}));
    call(&c, "brief", json!({"since":"SECRET-BRIEF-abc"}));
    call(&c, "find", json!({"SECRET-ARG": 1}));
    call(
        &c,
        "plan",
        json!({"ops":[{"op":"update","id":"AS-1","SECRET-OPKEY":"x"}]}),
    );
    let (p1, _) = call(
        &c,
        "plan",
        json!({"ops":[{"op":"create","kind":"asset","fields":{"name":"a"}}]}),
    );
    call(
        &c,
        "apply",
        json!({"plan_id": p1["plan_id"], "idempotency_key": "SECRET-KEY-0001"}),
    );
    let (p2, _) = call(
        &c,
        "plan",
        json!({"ops":[{"op":"create","kind":"asset","fields":{"name":"b"}}]}),
    );
    let (reused, err) = call(
        &c,
        "apply",
        json!({"plan_id": p2["plan_id"], "idempotency_key": "SECRET-KEY-0001"}),
    );
    assert!(err, "{reused}");
    // a Sensitive value under for_each values, spliced in by the template
    call(
        &c,
        "plan",
        json!({"ops":[{"op":"for_each","values":["SECRET-FE-1","SECRET-FE-2"],"template":{"op":"create","kind":"asset","fields":{"name":"n{i}","serial":"{value}"}}}]}),
    );
    let evs = c.activity.snapshot();
    assert!(evs.len() >= 36, "{}", evs.len());
    let codes: Vec<String> = evs
        .iter()
        .filter_map(|e| match &e.kind {
            Kind::CallFailed { code, .. } => Some(code.clone()),
            _ => None,
        })
        .collect();
    assert!(
        codes.iter().any(|c| c == "idempotency_key_reused"),
        "{codes:?}"
    );
    let all = format!("{evs:?}");
    assert!(
        !all.contains("SECRET"),
        "caller text reached an event: {all}"
    );
}

#[test]
fn a_failure_message_never_carries_tool_text() {
    let c = core();
    // what a store error rendered with Debug could look like
    let sc = json!({"error":{"code":"internal_error",
        "message":"store failed: Io(\"SECRET-DEBUG /home/x\")",
        "argument":"/ops/0/set/SECRET-FIELD/1"}});
    let (code, message) = c.failure_of(Some(&sc));
    assert_eq!(code, "internal_error");
    assert_eq!(message, "internal error at /ops/0/set/?/?");
    let sc = json!({"error":{"code":"conflict","message":"x",
        "problems":[{"path":"ops[2].set.serial","message":"SECRET-3"}]}});
    let (_, message) = c.failure_of(Some(&sc));
    assert_eq!(
        message,
        "something changed since it was read at /ops/2/set/serial"
    );
    // digit-only client keys are not indexes outside an array argument
    for (ptr, want) in [
        ("/ops/0/fields/482193", "/ops/0/fields/?"),
        ("/filter/731942", "/filter/?"),
        ("/482193", "/?"),
        ("/ops/1/targets/999111", "/ops/1/targets/?"),
        ("/ids/12", "/ids/12"),
        ("/queries/3/filter/7", "/queries/3/filter/?"),
    ] {
        let sc = json!({"error":{"code":"invalid_argument","message":"x","argument":ptr}});
        let (_, message) = c.failure_of(Some(&sc));
        assert_eq!(
            message,
            format!("an argument was refused at {want}"),
            "{ptr}"
        );
    }
    let sc = json!({"error":{"code":"SECRET-CODE","message":"x"}});
    assert_eq!(c.failure_of(Some(&sc)).0, "tool_error");
}

#[test]
fn the_core_takes_activity_settings() {
    let tron = core().tron.clone();
    let c = Core::with_activity(
        tron,
        Config {
            read_only: false,
            default_actor: None,
            time_zone: flynnos_platform::HomeZone::default(),
        },
        lightcycle::FeedConfig::new(3, lightcycle::TurnConfig::new(0, 8)),
    );
    for _ in 0..3 {
        c.call("brief", json!({}).as_object().cloned(), &who("a"));
    }
    let st = c.activity.stats();
    assert_eq!((st.len, st.evicted), (3, 3));
    assert_eq!(lightcycle::DEFAULT_IDLE_GAP_MS, 20_000);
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
                    c.call(
                        "find",
                        json!({"queries":[{}]}).as_object().cloned(),
                        &who(agent),
                    );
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
        mcp_session_hash: None,
    };
    let args = || json!({}).as_object().cloned();
    c.call_with(
        "find",
        json!({"queries":[{}]}).as_object().cloned(),
        &who("a"),
        &m("turn-1"),
    );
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

#[test]
fn get_activity_serves_the_feed_as_shapes_with_the_agent() {
    let c = core();
    call(&c, "brief", json!({}));
    let (p, _) = call(
        &c,
        "plan",
        json!({"ops":[{"op":"create","kind":"asset","fields":{"name":"pump","serial":"SN-SECRET-77"}}]}),
    );
    call(
        &c,
        "apply",
        json!({"plan_id": p["plan_id"], "idempotency_key": "key-lc-0002"}),
    );
    let (r, err) = call(&c, "get", json!({"ids": ["@activity"]}));
    assert!(!err, "{r}");
    let f = &r["items"][0]["fields"];
    assert_eq!(r["items"][0]["id"], "@activity");
    assert_eq!(f["feed"], "LIGHTCYCLE");
    let evs = f["events"].as_array().unwrap();
    // the get itself has started (its start is the last event) but not finished
    let kinds: Vec<&str> = evs.iter().map(|e| e["k"].as_str().unwrap()).collect();
    assert_eq!(
        kinds,
        [
            "start", "done", "start", "plan", "done", "start", "apply", "done", "start"
        ]
    );
    assert_eq!(evs[0]["agent"], "a");
    assert_eq!(evs[0]["tool"], "brief");
    assert_eq!(evs[3]["ops"][0]["o"], "create");
    assert!(evs[6]["receipt"].is_string());
    assert_eq!(f["cursor"], evs.last().unwrap()["seq"]);
    // shape only: no field value, in particular no Sensitive one
    assert!(!r.to_string().contains("SN-SECRET-77"), "{r}");
    assert!(!r.to_string().contains("pump"), "{r}");
    // fields selects, like the other registries
    let (r, _) = call(
        &c,
        "get",
        json!({"ids": ["@activity"], "fields": ["cursor"]}),
    );
    let keys: Vec<&String> = r["items"][0]["fields"]
        .as_object()
        .unwrap()
        .keys()
        .collect();
    assert_eq!(keys, ["cursor"]);
}

#[test]
fn get_activity_is_bounded_to_the_window() {
    let c = core();
    for _ in 0..(flynnos_mcp::activity::ACTIVITY_WINDOW + 20) {
        call(&c, "brief", json!({}));
    }
    let (r, _) = call(
        &c,
        "get",
        json!({"ids": ["@activity"], "max_bytes": 200_000}),
    );
    let n = r["items"][0]["fields"]["events"].as_array().unwrap().len();
    assert_eq!(n, flynnos_mcp::activity::ACTIVITY_WINDOW);
}
