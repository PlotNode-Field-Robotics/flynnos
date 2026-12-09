//! Session plumbing in the tool core (Stage 2 WP-D): the `session` argument on
//! every tool, write stamping, foreign and unknown handles, the failure line
//! for a gated write, the read log and `get @sessions`.

use disc_store_file::MemStore;
use flynnos_items::TestSchema;
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core, Ident, tools};
use flynnos_platform::HomeZone;
use flynnos_sextant::{Door, MemOpStore, Sextant, SextantConfig};
use flynnos_tron::{Plugins, Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;

struct T {
    core: Core<MemStore>,
    sx: Arc<Sextant>,
    ops: MemOpStore,
}

fn t(with_sextant: bool) -> T {
    let clock = Arc::new(ManualClock::new(10_000_000));
    let tron = Tron::boot(
        MemStore::new(),
        Plugins::schema_only(Arc::new(TestSchema::default())),
        TronConfig::default(),
        clock.clone(),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    let ops = MemOpStore::new(clock.clone());
    let sx = Arc::new(
        Sextant::open(
            Box::new(ops.clone()),
            clock,
            Arc::new(CounterRng::default()),
            SextantConfig::default(),
        )
        .unwrap(),
    );
    let mut core = Core::new(
        Arc::new(tron),
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: HomeZone::default(),
        },
    );
    if with_sextant {
        core = core.with_sextant(sx.clone());
    }
    T { core, sx, ops }
}

fn who(n: &str) -> Ident {
    Ident {
        actor: Some(Actor {
            agent: n.into(),
            session: format!("{n}-conn"),
        }),
        door: Door::Local,
        scopes: None,
    }
}

impl T {
    fn call(&self, name: &str, args: Value, w: &Ident) -> (Value, bool) {
        let r = self.core.call(name, args.as_object().cloned(), w);
        (
            r.structured_content.clone().unwrap_or(Value::Null),
            r.is_error.unwrap_or(false),
        )
    }
    fn ok(&self, name: &str, args: Value, w: &Ident) -> Value {
        let (sc, err) = self.call(name, args, w);
        assert!(!err, "{name} failed: {sc}");
        sc
    }
    fn capture(&self, subject: &str, key: &str, session: Option<&str>, w: &Ident) -> Value {
        let mut a = json!({"ops":[{"op":"capture","subject":subject}],"idempotency_key":key});
        if let Some(s) = session {
            a["session"] = json!(s);
        }
        self.ok("apply", a, w)
    }
    /// The session on the newest change of every item.
    fn stamped(&self) -> Vec<String> {
        self.core.store.read(|v, _| {
            v.items
                .values()
                .map(|i| i.updated.session.clone())
                .collect()
        })
    }
    fn lines(&self, k: &str) -> usize {
        self.ops
            .lines()
            .iter()
            .filter(|l| l.contains(&format!("\"k\":\"{k}\"")))
            .count()
    }
}

#[test]
fn every_tool_accepts_session() {
    for d in tools::catalog() {
        assert_eq!(
            d.schema["properties"]["session"],
            json!({"type":"string"}),
            "{}",
            d.name
        );
    }
    let t = t(true);
    let a = who("desk-a");
    for (name, args) in [
        ("brief", json!({"session":"s-1-zzzz"})),
        ("find", json!({"queries":[{}],"session":"s-1-zzzz"})),
        ("get", json!({"ids":["@kinds"],"session":"s-1-zzzz"})),
        ("history", json!({"session":"s-1-zzzz"})),
    ] {
        t.ok(name, args, &a);
    }
    // a non-string session is refused by the schema
    let (_, err) = t.call("brief", json!({"session": 3}), &a);
    assert!(err);
}

#[test]
fn a_write_with_a_good_session_carries_it() {
    let t = t(true);
    let a = who("desk-a");
    let s = t.sx.mint("desk-a", Door::Local, "desk-a-conn");
    t.capture("one", "key-session-01", Some(&s.id), &a);
    assert_eq!(t.stamped(), vec![s.id.clone()]);
    // the write was counted on the session
    assert_eq!(t.sx.session(&s.id).unwrap().writes, 1);
    // plan and apply must carry the same session
    let p = t.ok(
        "plan",
        json!({"ops":[{"op":"capture","subject":"two"}],"session":s.id}),
        &a,
    );
    let (_, err) = t.call(
        "apply",
        json!({"plan_id":p["plan_id"],"idempotency_key":"key-session-02"}),
        &a,
    );
    assert!(err, "a plan made with a session is not the plain caller's");
    t.ok(
        "apply",
        json!({"plan_id":p["plan_id"],"idempotency_key":"key-session-02","session":s.id}),
        &a,
    );
}

#[test]
fn no_session_changes_nothing() {
    let t = t(true);
    let a = who("desk-a");
    t.capture("one", "key-nosess-01", None, &a);
    assert_eq!(t.stamped(), vec!["desk-a-conn".to_string()]);
    // no sextant at all: a session argument is accepted and ignored
    let t2 = self::t(false);
    t2.capture("one", "key-nosess-02", Some("s-1-abcd"), &a);
    assert_eq!(t2.stamped(), vec!["desk-a-conn".to_string()]);
}

#[test]
fn foreign_and_unknown_sessions_are_treated_as_missing() {
    let t = t(true);
    let a = who("desk-a");
    let b = who("desk-b");
    let sb = t.sx.mint("desk-b", Door::Local, "x");
    // desk-a sends desk-b's handle
    t.capture("one", "key-foreign-1", Some(&sb.id), &a);
    t.capture("two", "key-unknown-1", Some("s-99-zzzz"), &a);
    assert!(t.stamped().iter().all(|s| s == "desk-a-conn"));
    assert_eq!(t.sx.session(&sb.id).unwrap().writes, 0);
    // two gated writes without a usable session: two `f` lines, two counters
    assert_eq!(t.lines("f"), 2);
    assert_eq!(t.sx.counters().writes_no_session, 2);
    let f = t
        .ops
        .lines()
        .into_iter()
        .filter(|l| l.contains("\"k\":\"f\""))
        .collect::<Vec<_>>();
    assert!(f[0].contains("foreign_session") && f[1].contains("unknown_session"));
    // desk-b still works with its own handle
    t.capture("three", "key-foreign-2", Some(&sb.id), &b);
    assert!(t.stamped().contains(&sb.id));
}

#[test]
fn a_gated_write_without_a_session_writes_an_f_line_and_a_tower_line() {
    let t = t(true);
    let a = who("desk-a");
    t.capture("one", "key-gated-001", None, &a);
    assert_eq!(t.lines("f"), 1);
    assert_eq!(t.sx.counters().writes_no_session, 1);
    let tail = t.core.logs.tail(&iotower::Filter::default(), None, 50);
    let hits: Vec<_> = tail
        .entries
        .iter()
        .filter(|e| e.source.to_string() == "sextant")
        .collect();
    assert_eq!(hits.len(), 1);
    // reads, release and seen markers are not gated
    t.ok("find", json!({"queries":[{}]}), &a);
    t.ok(
        "apply",
        json!({"ops":[{"op":"mark_seen","ids":["FT-1"]}],"idempotency_key":"key-gated-002"}),
        &a,
    );
    assert_eq!(t.lines("f"), 1);
}

#[test]
fn reads_are_logged_for_a_session() {
    let t = t(true);
    let a = who("desk-a");
    let s = t.sx.mint("desk-a", Door::Local, "c");
    t.capture("one", "key-readlog-1", None, &a);
    t.capture("two", "key-readlog-2", None, &a);
    for (name, args) in [
        ("find", json!({"queries":[{}],"session":s.id})),
        ("get", json!({"ids":["FT-1"],"session":s.id})),
        ("history", json!({"id":"FT-2","session":s.id})),
    ] {
        t.ok(name, args, &a);
    }
    let shown = t.sx.shown(&s.id);
    assert_eq!(shown.len(), 2, "{shown:?}");
    // a registry is not an item
    t.ok("get", json!({"ids":["@sessions"],"session":s.id}), &a);
    assert_eq!(t.sx.shown(&s.id).len(), 2);
    // a read without a session logs nothing for anybody
    let s2 = t.sx.mint("desk-a", Door::Local, "c2");
    t.ok("find", json!({"queries":[{}]}), &a);
    assert!(t.sx.shown(&s2.id).is_empty());
    // brief rows too
    t.ok("brief", json!({"session":s2.id}), &a);
    assert!(!t.sx.shown(&s2.id).is_empty());
    // only changed (item, v) pairs reach the disk
    let r = t.lines("r");
    t.ok("find", json!({"queries":[{}],"session":s.id}), &a);
    assert_eq!(t.lines("r"), r);
}

#[test]
fn get_sessions_lists_live_and_idle_sessions() {
    let t = t(true);
    let a = who("desk-a");
    let s = t.sx.mint("desk-a", Door::Ssh, "c");
    t.sx.record_brief(&s.id, 7, Some("wp-d"), None);
    let sc = t.ok("get", json!({"ids":["@sessions"]}), &a);
    let f = &sc["items"][0]["fields"];
    assert_eq!(f["enabled"], true);
    let row = &f["sessions"][0];
    assert_eq!(row["id"], json!(s.id));
    assert_eq!(row["agent"], "desk-a");
    assert_eq!(row["door"], "ssh");
    assert_eq!(row["status"], "live");
    assert_eq!(row["cursor"], "m:7");
    assert_eq!(row["focus"], "wp-d");
    assert_eq!(f["counters"]["minted"], 1);
    // no sextant: the registry is there and says so
    let sc = self::t(false).ok("get", json!({"ids":["@sessions"]}), &a);
    assert_eq!(sc["items"][0]["fields"]["enabled"], false);
}
