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
use flynnos_tron::{Plugin, Plugins, RulePack, Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;

struct T {
    clock: Arc<ManualClock>,
    core: Core<MemStore>,
    sx: Arc<Sextant>,
    ops: MemOpStore,
}

fn t(with_sextant: bool) -> T {
    t_on(
        with_sextant,
        Plugins::schema_only(Arc::new(TestSchema::default())),
    )
}

/// The same box with the blob store plugin, which `upload` needs.
fn blob_plugins() -> Plugins {
    let mut b = Plugins::builder();
    b.add(Plugin {
        schema: Arc::new(TestSchema::default()),
        ops: vec![],
        rules: RulePack {
            plugin: "test",
            rules: vec![],
        },
    })
    .unwrap();
    b.add(flynnos_tickets::blobs_plugin()).unwrap();
    b.build()
}

fn t_on(with_sextant: bool, plugins: Plugins) -> T {
    let clock = Arc::new(ManualClock::new(10_000_000));
    let tron = Tron::boot(
        MemStore::new(),
        plugins,
        TronConfig::default(),
        clock.clone(),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    let ops = MemOpStore::new(clock.clone());
    let sx = Arc::new(
        Sextant::open(
            Box::new(ops.clone()),
            clock.clone(),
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
    T {
        clock,
        core,
        sx,
        ops,
    }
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
    /// Create one task: a plan and its apply, both under `session`.
    fn create(&self, title: &str, key: &str, session: Option<&str>, w: &Ident) {
        let mut p = json!({"ops":[{"op":"create","kind":"task","fields":{"title":title}}]});
        let mut a = json!({"idempotency_key":key});
        if let Some(s) = session {
            p["session"] = json!(s);
            a["session"] = json!(s);
        }
        let plan = self.ok("plan", p, w);
        a["plan_id"] = plan["plan_id"].clone();
        self.ok("apply", a, w);
    }
    /// Items made by a throwaway agent that has a session, so the counters of
    /// the agents under test start clean.
    fn seed(&self, n: usize) {
        let seed = who("seed");
        let s = self.sx.mint("seed", Door::Local, "seed-conn");
        for i in 0..n {
            self.create(
                &format!("seed {i}"),
                &format!("key-seed-{i:04}"),
                Some(&s.id),
                &seed,
            );
        }
    }
    fn comment(&self, id: &str, key: &str, session: Option<&str>, w: &Ident) {
        let mut a = json!({"id":id,"body":"x","idempotency_key":key});
        if let Some(s) = session {
            a["session"] = json!(s);
        }
        self.ok("comment", a, w);
    }
    /// The session each item was created under, by id order.
    fn stamped(&self) -> Vec<String> {
        self.core.store.read(|v, _| {
            v.items
                .values()
                .map(|i| i.created.session.clone())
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
        ("get", json!({"ids":["@sessions"],"session":"s-1-zzzz"})),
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
    t.create("one", "key-session-01", Some(&s.id), &a);
    assert_eq!(t.stamped(), vec![s.id.clone()]);
    // the apply was counted on the session as a write
    assert_eq!(t.sx.session(&s.id).unwrap().writes, 1);
    // plan and apply must carry the same session
    let p = t.ok(
        "plan",
        json!({"ops":[{"op":"create","kind":"task","fields":{"title":"two"}}],"session":s.id}),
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
    t.create("one", "key-nosess-01", None, &a);
    assert_eq!(t.stamped(), vec!["desk-a-conn".to_string()]);
    // no sextant at all: a session argument is accepted and ignored
    let t2 = self::t(false);
    t2.create("one", "key-nosess-02", Some("s-1-abcd"), &a);
    assert_eq!(t2.stamped(), vec!["desk-a-conn".to_string()]);
}

#[test]
fn foreign_and_unknown_sessions_are_treated_as_missing() {
    let t = t(true);
    t.seed(1);
    let a = who("desk-a");
    let b = who("desk-b");
    let sb = t.sx.mint("desk-b", Door::Local, "x");
    // desk-a sends desk-b's handle, then a handle nobody has
    t.comment("FT-1", "key-foreign-1", Some(&sb.id), &a);
    t.comment("FT-1", "key-unknown-1", Some("s-99-zzzz"), &a);
    assert_eq!(t.sx.session(&sb.id).unwrap().writes, 0);
    // two gated writes without a usable session: two `f` lines, two counts
    assert_eq!(t.lines("f"), 2);
    assert_eq!(t.sx.counters().writes_no_session, 2);
    let f: Vec<String> = t
        .ops
        .lines()
        .into_iter()
        .filter(|l| l.contains("\"k\":\"f\""))
        .collect();
    assert!(f[0].contains("foreign_session") && f[1].contains("unknown_session"));
    // desk-b still works with its own handle, and no new `f` line
    t.comment("FT-1", "key-foreign-2", Some(&sb.id), &b);
    assert_eq!(t.sx.session(&sb.id).unwrap().writes, 1);
    assert_eq!(t.lines("f"), 2);
}

/// FT-994: a handle that is not the caller's is said on the answer, reads
/// and writes alike, with the session the write was recorded under; a good
/// handle and no handle add nothing.
#[test]
fn a_bad_handle_is_said_on_the_answer() {
    let t = t(true);
    t.seed(1);
    let a = who("desk-a");
    let sb = t.sx.mint("desk-b", Door::Local, "x");
    let w = t.ok(
        "comment",
        json!({"id":"FT-1","body":"x","idempotency_key":"key-bad-1","session":"s-9999-zzzz"}),
        &a,
    );
    assert_eq!(
        w["session_warning"]["code"],
        json!("session_unknown"),
        "{w}"
    );
    assert_eq!(w["session_warning"]["sent"], json!("s-9999-zzzz"));
    assert_eq!(
        w["session_warning"]["recorded_session"],
        json!("desk-a-conn")
    );
    let r = t.ok(
        "find",
        json!({"queries":[{"limit":1}],"session": sb.id}),
        &a,
    );
    assert_eq!(
        r["session_warning"]["code"],
        json!("session_foreign"),
        "{r}"
    );
    // FT-1206: the warning says what to do
    let fix = r["session_warning"]["fix"].as_str().unwrap();
    assert!(
        fix.contains("different connection") && fix.contains("Call brief on THIS"),
        "{fix}"
    );
    let r = t.ok("find", json!({"queries":[{"limit":1}]}), &a);
    assert!(r.get("session_warning").is_none(), "{r}");
    let sa = t.sx.mint("desk-a", Door::Local, "desk-a-conn");
    let r = t.ok(
        "find",
        json!({"queries":[{"limit":1}],"session": sa.id}),
        &a,
    );
    assert!(r.get("session_warning").is_none(), "{r}");
}

/// FT-977: a footer that says something to act on is in the structured
/// answer too (clients show that one); a plain footer is not.
#[test]
fn a_footer_to_act_on_is_in_the_structured_answer() {
    let t = t(true);
    t.seed(1);
    let a = who("desk-a");
    let w = t.ok(
        "comment",
        json!({"id":"FT-1","body":"x","idempotency_key":"key-footer-1"}),
        &a,
    );
    let f = w["_footer"].as_str().unwrap_or_default();
    assert!(f.contains("call brief"), "{w}");
    let s = t.sx.mint("desk-a", Door::Local, "desk-a-conn");
    t.ok("brief", json!({"session": s.id}), &a);
    let r = t.ok("find", json!({"queries":[{"limit":1}],"session": s.id}), &a);
    assert!(r.get("_footer").is_none(), "{r}");
}

#[test]
fn a_gated_write_without_a_session_writes_an_f_line_and_a_tower_line() {
    let t = t(true);
    t.seed(1);
    let a = who("desk-a");
    t.comment("FT-1", "key-gated-001", None, &a);
    assert_eq!(t.lines("f"), 1);
    assert_eq!(t.sx.counters().writes_no_session, 1);
    let tail = t.core.logs.tail(&iotower::Filter::default(), None, 50);
    let hits = tail
        .entries
        .iter()
        .filter(|e| {
            e.source.to_string() == "sextant" && e.message == "write without a usable session"
        })
        .count();
    assert_eq!(hits, 1);
    // reads and seen markers are not gated
    t.ok("find", json!({"queries":[{}]}), &a);
    let _ = t.call(
        "apply",
        json!({"ops":[{"op":"mark_seen","ids":["FT-1"]}],"idempotency_key":"key-gated-002"}),
        &a,
    );
    assert_eq!(t.lines("f"), 1);
}

#[test]
fn reads_are_logged_for_a_session() {
    let t = t(true);
    t.seed(2);
    let a = who("desk-a");
    let s = t.sx.mint("desk-a", Door::Local, "c");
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

/// FT-952: a row leaves out a key that holds nothing (null, false or an
/// empty list): a session with no brief has no cursor and no focus.
#[test]
fn session_rows_carry_no_empty_keys() {
    let t = t(true);
    let a = who("desk-a");
    let fresh = t.sx.mint("desk-a", Door::Ssh, "c");
    let briefed = t.sx.mint("desk-b", Door::Ssh, "c");
    t.sx.record_brief(&briefed.id, 7, Some("wp-d"), None);
    for id in ["@sessions", "@sessions/live"] {
        let sc = t.ok("get", json!({"ids":[id]}), &a);
        let rows = sc["items"][0]["fields"]["sessions"].as_array().unwrap();
        assert_eq!(rows.len(), 2, "{id}: {sc}");
        for row in rows {
            for (k, v) in row.as_object().unwrap() {
                assert!(
                    !(v.is_null() || *v == json!(false) || v.as_array().is_some_and(Vec::is_empty)),
                    "{id}: {k} holds nothing in {row}"
                );
            }
        }
        let bare = rows.iter().find(|r| r["id"] == json!(fresh.id)).unwrap();
        assert!(
            bare.get("cursor").is_none() && bare.get("focus").is_none(),
            "{bare}"
        );
        let kept = rows.iter().find(|r| r["id"] == json!(briefed.id)).unwrap();
        assert_eq!(kept["cursor"], "m:7", "{kept}");
        assert_eq!(kept["focus"], "wp-d", "{kept}");
    }
}

/// FT-952: `@sessions/live` lists only the live sessions and counts the
/// rest as `not_live`, and so does plain `@sessions` (FT-1658);
/// `@sessions/all` lists them all and has no such count.
#[test]
fn sessions_live_lists_only_live_ones_and_counts_the_rest() {
    let t = t(true);
    let a = who("desk-a");
    let old = t.sx.mint("desk-old", Door::Ssh, "c");
    // nothing left out yet: no hint
    let none = t.ok("get", json!({"ids":["@sessions"]}), &a);
    let f = &none["items"][0]["fields"];
    assert!(f.get("not_live_more").is_none(), "{none}");
    // 31 minutes on: the first is idle, the second is live
    t.clock.advance(31 * 60_000);
    let now = t.sx.mint("desk-new", Door::Ssh, "c");
    let all = t.ok("get", json!({"ids":["@sessions/all"]}), &a);
    let f = &all["items"][0]["fields"];
    assert_eq!(f["sessions"].as_array().unwrap().len(), 2, "{all}");
    assert!(f.get("not_live").is_none(), "{all}");
    // FT-1658: the plain name leaves the idle one out too
    let plain = t.ok("get", json!({"ids":["@sessions"]}), &a);
    assert_eq!(plain["items"][0]["fields"]["not_live"], 1, "{plain}");
    let live = t.ok("get", json!({"ids":["@sessions/live"]}), &a);
    let f = &live["items"][0]["fields"];
    let rows = f["sessions"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{live}");
    assert_eq!(rows[0]["id"], json!(now.id), "{live}");
    assert_eq!(rows[0]["status"], "live", "{live}");
    assert_eq!(f["not_live"], 1, "{live}");
    let more = &f["not_live_more"]["arguments"]["ids"];
    assert_eq!(*more, json!(["@sessions/all"]), "{live}");
    assert!(rows.iter().all(|r| r["id"] != json!(old.id)), "{live}");
}

// FT-440 (owner decision FT-458): a release always needs its token. No
// session, not even the holder's own handle, releases without it, and the
// token is never shown.
#[test]
fn release_without_the_token_is_refused_even_for_the_holding_session() {
    let t = t(true);
    let a = who("desk-a");
    let b = who("desk-b");
    let s1 = t.sx.mint("desk-a", Door::Local, "c1");
    let s2 = t.sx.mint("desk-a", Door::Local, "c2");
    let sb = t.sx.mint("desk-b", Door::Local, "c3");
    t.create("held", "key-ft440-0001", Some(&s1.id), &a);
    let r = t.ok(
        "claim",
        json!({"ids":["FT-1"],"ttl_s":60,"idempotency_key":"key-ft440-0002","session":s1.id}),
        &a,
    );
    let token = r["data"]["token"].as_str().unwrap().to_owned();
    let code = |sc: &Value| sc["mws"]["code"].clone();
    let try_release = |who: &Ident, session: Option<&str>, key: &str| {
        let mut args = json!({"claim":"cl-1","disposition":"done","idempotency_key":key});
        if let Some(s) = session {
            args["session"] = json!(s);
        }
        t.call("release", args, who).0
    };
    // no session, another session of the same agent, another agent
    assert_eq!(
        code(&try_release(&a, None, "key-ft440-0003")),
        "not_permitted"
    );
    assert_eq!(
        code(&try_release(&a, Some(&s2.id), "key-ft440-0004")),
        "not_permitted"
    );
    assert_eq!(
        code(&try_release(&b, Some(&sb.id), "key-ft440-0005")),
        "not_permitted"
    );
    // another agent passing the holder's handle is treated as no session
    assert_eq!(
        code(&try_release(&b, Some(&s1.id), "key-ft440-0006")),
        "not_permitted"
    );
    // the claim is still held, and get does not show the token
    let got = t.ok(
        "get",
        json!({"ids":["FT-1"],"view":"work","session":s1.id}),
        &a,
    );
    assert!(got["items"][0]["claim"].is_object(), "{got}");
    assert!(!got.to_string().contains(&token));
    // the holding session's own handle is refused too: handles are visible
    assert_eq!(
        code(&try_release(&a, Some(&s1.id), "key-ft440-0007")),
        "not_permitted"
    );
    let got = t.ok("get", json!({"ids":["FT-1"],"view":"work"}), &a);
    assert!(got["items"][0]["claim"].is_object(), "{got}");
}

// ------------------------------------------------------- model on a session (RL-77)

impl T {
    /// The `model` of the newest journal record.
    fn journal_model(&self) -> Option<String> {
        self.core.store.read(|v, _| {
            let j = v.journal.values().next_back().unwrap();
            j.blob.at("model").as_str().map(str::to_owned)
        })
    }
}

#[test]
fn ft1913_the_model_brief_names_is_on_the_session_and_on_its_writes() {
    let t = t(true);
    let a = who("desk-a");
    let brief = t.ok("brief", json!({"model":"test-model-1"}), &a);
    let s = brief["session"].as_str().unwrap().to_owned();
    assert_eq!(
        t.sx.session(&s).unwrap().model.as_deref(),
        Some("test-model-1")
    );
    t.create("one", "key-model-0001", Some(&s), &a);
    assert_eq!(t.journal_model().as_deref(), Some("test-model-1"));
    let r = t.ok(
        "comment",
        json!({"id":"FT-1","body":"x","idempotency_key":"key-model-0002","session":s}),
        &a,
    );
    assert!(r.get("model_warning").is_none(), "{r}");
    assert_eq!(t.journal_model().as_deref(), Some("test-model-1"));
    let reg = t.ok("get", json!({"ids":["@sessions"],"session":s}), &a);
    assert!(
        reg.to_string()
            .contains(r#""model_claimed":"test-model-1""#),
        "{reg}"
    );
    // a later brief without one keeps it; the store replays to the same
    t.ok("brief", json!({"session":s}), &a);
    let again = Sextant::open(
        Box::new(t.ops.clone()),
        t.clock.clone(),
        Arc::new(CounterRng::default()),
        SextantConfig::default(),
    )
    .unwrap();
    assert_eq!(
        again.session(&s).unwrap().model.as_deref(),
        Some("test-model-1")
    );
    assert_eq!(t.lines("m"), 1, "written only when it changes");
}

fn new_session(t: &T, args: Value, who: &Ident) -> String {
    t.ok("brief", args, who)["session"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn name_model(t: &T, session: &str, model: &str, who: &Ident) {
    t.ok(
        "brief",
        json!({"mode":"session","session":session,"model":model}),
        who,
    );
}

#[test]
fn ft1913_a_model_named_between_a_write_and_its_retry_still_replays() {
    let t = t(true);
    let a = who("desk-a");
    let s = new_session(&t, json!({}), &a);
    let plan = t.ok(
        "plan",
        json!({"ops":[{"op":"create","kind":"task","fields":{"title":"one"}}],"session":s}),
        &a,
    );
    let apply = json!({"plan_id":plan["plan_id"],"idempotency_key":"key-retry-0001","session":s});
    t.ok("apply", apply.clone(), &a);
    let comment = json!({"id":"FT-1","body":"x","idempotency_key":"key-retry-0002","session":s});
    t.ok("comment", comment.clone(), &a);
    name_model(&t, &s, "test-model-1", &a);
    for (tool, args) in [("apply", apply), ("comment", comment)] {
        let r = t.ok(tool, args, &a);
        assert_eq!(r["mws"]["replayed"], true, "{tool}: {r}");
    }
}

#[test]
fn ft1913_claim_and_release_carry_the_latest_model_and_a_foreign_handle_none() {
    let t = t(true);
    let a = who("desk-a");
    let s = new_session(&t, json!({"model":"test-model-1"}), &a);
    t.create("one", "key-carry-0001", Some(&s), &a);
    let claim = t.ok(
        "claim",
        json!({"ids":["FT-1"],"idempotency_key":"key-carry-0002","session":s}),
        &a,
    );
    assert_eq!(t.journal_model().as_deref(), Some("test-model-1"));
    name_model(&t, &s, "test-model-2", &a);
    let out = t.ok(
        "release",
        json!({"claim":claim["data"]["claim"],"token":claim["data"]["token"],
            "disposition":"done","idempotency_key":"key-carry-0003","session":s}),
        &a,
    );
    assert_eq!(t.journal_model().as_deref(), Some("test-model-2"));
    // the receipt reads it back
    let rc = out["data"]["ledger"]["receipt"].clone();
    let got = t.ok("get", json!({"ids":[rc],"session":s}), &a);
    assert_eq!(got["items"][0]["model"], "test-model-2", "{got}");
    // another agent naming this handle is not stamped with its model
    let b = who("desk-b");
    t.create("two", "key-carry-0004", Some(&s), &b);
    assert_eq!(t.journal_model(), None);
}

#[test]
fn ft1913_a_call_that_wrote_nothing_keeps_the_warning_for_one_that_does() {
    let t = t(true);
    let a = who("desk-a");
    let s = new_session(&t, json!({}), &a);
    t.create("one", "key-quiet-0001", Some(&s), &a);
    let claim = t.ok(
        "claim",
        json!({"ids":["FT-1"],"idempotency_key":"key-quiet-0002","session":s}),
        &a,
    );
    let release = |key: &str| {
        t.ok(
            "release",
            json!({"claim":claim["data"]["claim"],"token":claim["data"]["token"],
                "disposition":"done","idempotency_key":key,"session":s}),
            &a,
        )
    };
    let comment = |key: &str| {
        t.ok(
            "comment",
            json!({"id":"FT-1","body":"x","idempotency_key":key,"session":s}),
            &a,
        )
    };
    release("key-quiet-0003");
    comment("key-quiet-0004");
    // a full brief arms the warning again
    t.ok("brief", json!({"session":s}), &a);
    let replay = comment("key-quiet-0004");
    assert_eq!(replay["mws"]["replayed"], true, "{replay}");
    assert!(replay.get("model_warning").is_none(), "{replay}");
    let again = release("key-quiet-0005");
    assert_eq!(again["mws"]["outcome"], "no_change", "{again}");
    assert!(again.get("model_warning").is_none(), "{again}");
    let fresh = comment("key-quiet-0006");
    assert_eq!(fresh["model_warning"]["rule"], "RL-77", "{fresh}");
}

#[test]
fn ft1913_an_upload_record_carries_the_model() {
    use flynnos_mcp::blobs::{DEFAULT_QUOTA, Uploads};
    let dir = std::env::temp_dir().join(format!("fmsx-up-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut t = t_on(true, blob_plugins());
    t.core = t
        .core
        .with_uploads(Uploads::new(dir.join("blobs"), &[], None, DEFAULT_QUOTA).unwrap());
    let a = who("desk-a");
    let s = new_session(&t, json!({"model":"test-model-1"}), &a);
    t.ok(
        "upload",
        json!({"files":[{"text":"synthetic","filename":"a.md"}],
            "idempotency_key":"key-upload-001","session":s}),
        &a,
    );
    assert_eq!(t.journal_model().as_deref(), Some("test-model-1"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ft1913_a_write_with_no_model_on_record_is_warned_not_refused() {
    let t = t(true);
    let a = who("desk-a");
    let s = t.ok("brief", json!({}), &a)["session"]
        .as_str()
        .unwrap()
        .to_owned();
    let plan = t.ok(
        "plan",
        json!({"ops":[{"op":"create","kind":"task","fields":{"title":"one"}}],"session":s}),
        &a,
    );
    assert!(
        plan.get("model_warning").is_none(),
        "a dry run writes nothing"
    );
    // naming the model between plan and apply leaves the plan the caller's
    let out = t.ok(
        "apply",
        json!({"plan_id":plan["plan_id"],"idempotency_key":"key-nomodel-01","session":s}),
        &a,
    );
    assert_eq!(out["model_warning"]["rule"], "RL-77", "{out}");
    assert_eq!(t.journal_model(), None);
    // told once: the next write says nothing
    let write = |key: &str| {
        t.ok(
            "comment",
            json!({"id":"FT-1","body":"x","idempotency_key":key,"session":s}),
            &a,
        )
    };
    let out = write("key-nomodel-03");
    assert!(out.get("model_warning").is_none(), "{out}");
    // until the session takes another brief
    t.ok("brief", json!({"session":s}), &a);
    let out = write("key-nomodel-04");
    assert_eq!(out["model_warning"]["rule"], "RL-77", "{out}");
    let out = write("key-nomodel-05");
    assert!(out.get("model_warning").is_none(), "{out}");
    // or the service restarts
    let again = Sextant::open(
        Box::new(t.ops.clone()),
        t.clock.clone(),
        Arc::new(CounterRng::default()),
        SextantConfig::default(),
    )
    .unwrap();
    assert!(again.tell_no_model(&s));
    assert!(!again.tell_no_model(&s));
    let plan = t.ok(
        "plan",
        json!({"ops":[{"op":"create","kind":"task","fields":{"title":"two"}}],"session":s}),
        &a,
    );
    // the call the warning asks for
    t.ok(
        "brief",
        json!({"mode":"session","session":s,"model":"test model 2"}),
        &a,
    );
    let out = t.ok(
        "apply",
        json!({"plan_id":plan["plan_id"],"idempotency_key":"key-nomodel-02","session":s}),
        &a,
    );
    assert!(out.get("model_warning").is_none(), "{out}");
    assert_eq!(t.journal_model().as_deref(), Some("test model 2"));
}

#[test]
fn ft1913_a_badly_shaped_model_is_refused_before_a_session_is_made() {
    let t = t(true);
    let a = who("desk-a");
    let long = "m".repeat(81);
    for bad in [
        "",
        " x",
        "x ",
        "a  b",
        "a\tb",
        "a\nb",
        "modèle",
        long.as_str(),
    ] {
        for args in [json!({"model":bad}), json!({"mode":"session","model":bad})] {
            let (sc, err) = t.call("brief", args, &a);
            assert!(err, "{bad:?}: {sc}");
        }
    }
    assert_eq!(t.lines("s"), 0);
    t.ok("brief", json!({"model":"m".repeat(80)}), &a);
}
