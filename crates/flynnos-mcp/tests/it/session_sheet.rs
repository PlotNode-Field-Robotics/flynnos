//! `get @session/<handle>` (ledger lane 2C): a session's writes, its live and
//! lapsed claims, what a restart of the service keeps, and its device jobs.
//! Synthetic data only.

use crate::common::rich_schema;
use disc_store_file::MemStore;
use flynnos_auth::ScopeSet;
use flynnos_devices::reach::{Carry, Raw, Reach};
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_sextant::{Door, MemOpStore, Sextant, SextantConfig};
use flynnos_tron::{Plugins, Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;

/// A device whose every job is still running.
struct Busy;

impl Carry for Busy {
    fn answers(&self, _: &str, _: u16) -> bool {
        true
    }
    fn ssh(&self, _: &[String], _: &[u8], _: Duration) -> Result<Raw, String> {
        Ok(Raw {
            status: 0,
            stdout: b"hydrap0id running - 0 0 0 0\n".to_vec(),
            stderr: String::new(),
        })
    }
}

struct Rig {
    core: Core<MemStore>,
    tron: Arc<Tron<MemStore>>,
    clock: Arc<ManualClock>,
    ops: MemOpStore,
}

fn core_over(
    tron: &Arc<Tron<MemStore>>,
    clock: &Arc<ManualClock>,
    ops: &MemOpStore,
) -> Core<MemStore> {
    let sx = Sextant::open(
        Box::new(ops.clone()),
        clock.clone(),
        Arc::new(CounterRng::default()),
        SextantConfig::default(),
    )
    .unwrap();
    let reach = Reach::with_carry(std::path::Path::new("/nowhere"), Arc::new(Busy));
    Core::new(
        tron.clone(),
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: HomeZone::default(),
        },
    )
    .with_sextant(Arc::new(sx))
    .with_reach(Some(Arc::new(reach)))
}

/// Tickets-free items, for writes and claims.
fn rig() -> Rig {
    rig_of(Plugins::schema_only(Arc::new(rich_schema())))
}

fn rig_of(plugins: Plugins) -> Rig {
    let clock = Arc::new(ManualClock::new(1_796_472_000_000));
    let tron = Arc::new(
        Tron::boot(
            MemStore::new(),
            plugins,
            TronConfig::default(),
            clock.clone(),
            Arc::new(CounterRng::default()),
        )
        .unwrap(),
    );
    let ops = MemOpStore::new(clock.clone());
    let core = core_over(&tron, &clock, &ops);
    Rig {
        core,
        tron,
        clock,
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

impl Rig {
    fn call(&self, w: &Ident, name: &str, args: Value) -> (Value, bool) {
        let r = self.core.call(name, args.as_object().cloned(), w);
        (
            r.structured_content.clone().unwrap_or(Value::Null),
            r.is_error.unwrap_or(false),
        )
    }
    fn ok(&self, w: &Ident, name: &str, args: Value) -> Value {
        let (v, err) = self.call(w, name, args);
        assert!(!err, "{name}: {v}");
        v
    }
    fn session(&self, w: &Ident) -> String {
        self.ok(w, "brief", json!({}))["session"]
            .as_str()
            .expect("a session")
            .to_owned()
    }
    fn plan(&self, w: &Ident, sid: &str, op: Value) -> String {
        self.ok(w, "plan", json!({"session": sid, "ops": [op]}))["plan_id"]
            .as_str()
            .expect("a plan")
            .to_owned()
    }
    fn write(&self, w: &Ident, sid: &str, op: Value, key: &str) -> String {
        let p = self.plan(w, sid, op);
        self.ok(
            w,
            "apply",
            json!({"session": sid, "plan_id": p, "idempotency_key": key}),
        );
        p
    }
    fn sheet(&self, w: &Ident, sid: &str) -> Value {
        let r = self.ok(w, "get", json!({"ids": [format!("@session/{sid}")]}));
        r["items"][0]["fields"].clone()
    }
}

fn task(title: &str) -> Value {
    json!({"op": "create", "kind": "task", "fields": {"title": title}})
}

#[test]
fn the_sheet_lists_writes_and_tells_a_live_claim_from_a_lapsed_one() {
    let r = rig();
    let (a, b) = (who("a"), who("b"));
    let sa = r.session(&a);
    let sb = r.session(&b);
    let plan = r.write(&a, &sa, task("first synthetic task"), "k-sheet-0001");
    r.write(&a, &sa, task("second synthetic task"), "k-sheet-0002");
    r.ok(
        &a,
        "comment",
        json!({"session": sa, "id": "FT-1", "body": "private words of a note", "idempotency_key": "k-sheet-0003"}),
    );
    r.ok(
        &a,
        "claim",
        json!({"session": sa, "ids": ["FT-1"], "ttl_s": 60, "idempotency_key": "k-sheet-0004"}),
    );
    let long = r.ok(
        &a,
        "claim",
        json!({"session": sa, "ids": ["FT-2"], "ttl_s": 3600, "note": "a lease note", "idempotency_key": "k-sheet-0005"}),
    );
    r.clock.advance(120_000);

    // another session reads it: the one asked for, not the caller's own
    let s = r.sheet(&b, &sa);
    assert_eq!(s["session"], sa.as_str(), "{s}");
    assert_eq!(s["agent"], "a", "{s}");
    let writes = s["writes"].as_array().expect("writes");
    assert_eq!(writes.len(), 5, "{s}");
    // newest first
    assert_eq!(writes[0]["op"], "claim", "{s}");
    assert_eq!(writes[0]["ids"], json!(["FT-2"]), "{s}");
    assert_eq!(writes[2]["op"], "comment", "{s}");
    assert_eq!(writes[2]["comments"], json!(["cm-1"]), "{s}");
    assert_eq!(writes[4]["plan"], plan.as_str(), "{s}");
    let claims = s["claims"].as_array().expect("claims");
    assert_eq!(claims[0]["state"], "live", "{s}");
    assert_eq!(claims[0]["items"], json!(["FT-2"]), "{s}");
    assert_eq!(claims[1]["state"], "lapsed", "{s}");
    assert_eq!(claims[1]["items"], json!(["FT-1"]), "{s}");
    assert!(claims[1].get("now_held_by").is_none(), "{s}");
    // no text and no token
    let text = s.to_string();
    assert!(!text.contains("private words"), "{s}");
    assert!(!text.contains("a lease note"), "{s}");
    assert!(
        !text.contains(long["data"]["token"].as_str().unwrap()),
        "{s}"
    );

    // another takes the lapsed item: the old holder's sheet says who
    r.ok(
        &b,
        "claim",
        json!({"session": sb, "ids": ["FT-1"], "ttl_s": 600, "idempotency_key": "k-sheet-0006"}),
    );
    let s = r.sheet(&a, &sa);
    assert_eq!(s["claims"][1]["now_held_by"], sb.as_str(), "{s}");

    // a claim the session gave back itself has no row
    r.ok(
        &a,
        "release",
        json!({"session": sa, "claim": long["data"]["claim"], "token": long["data"]["token"],
            "disposition": "done", "idempotency_key": "k-sheet-0007"}),
    );
    let s = r.sheet(&a, &sa);
    assert_eq!(s["claims"].as_array().map(Vec::len), Some(1), "{s}");
    assert_eq!(s["writes"][0]["op"], "release", "{s}");
    assert_eq!(s["writes"][0]["ids"], json!(["FT-2"]), "{s}");
}

#[test]
fn after_a_restart_the_sheet_keeps_what_was_applied_and_says_to_plan_again() {
    let mut r = rig();
    let a = who("a");
    let sa = r.session(&a);
    let applied = r.write(&a, &sa, task("applied"), "k-lost-0001");
    let lost = r.plan(&a, &sa, task("planned only"));

    r.core = core_over(&r.tron, &r.clock, &r.ops);

    let s = r.sheet(&a, &sa);
    assert_eq!(s["writes"].as_array().map(Vec::len), Some(1), "{s}");
    assert_eq!(s["writes"][0]["plan"], applied.as_str(), "{s}");
    assert!(!s.to_string().contains(&lost), "{s}");
    assert!(
        s["plans"]
            .as_str()
            .is_some_and(|p| p.contains("plan again")),
        "{s}"
    );
}

#[test]
fn a_sessions_jobs_are_on_its_sheet_without_the_command() {
    // the device kind is the real one
    let r = rig_of(flynnos_mcp::default_plugins(&HomeZone::default()).expect("the plugins load"));
    let (a, b) = (who("a"), who("b"));
    let sa = r.session(&a);
    let sb = r.session(&b);
    r.write(
        &a,
        &sa,
        json!({"op": "create", "kind": "device", "fields": {"name": "bench",
            "job": "test bench", "system": "Synthetic Linux", "addresses": ["bench.example"]}}),
        "k-jobs-0001",
    );
    r.ok(
        &a,
        "device",
        json!({"session": sa, "do": "accept", "device": "DV-1"}),
    );
    r.ok(
        &a,
        "device",
        json!({"session": sa, "do": "run", "device": "bench", "command": "sleep 900",
            "why": "synthetic check", "limit_min": 60}),
    );

    let s = r.sheet(&a, &sa);
    let job = &s["jobs"][0];
    assert_eq!(job["job"], "J-1", "{s}");
    assert_eq!(job["device"], "DV-1", "{s}");
    assert_eq!(job["state"], "running", "{s}");
    assert!(!s.to_string().contains("sleep 900"), "{s}");

    // not another session's
    assert!(r.sheet(&a, &sb).get("jobs").is_none());

    // a connection that may not use devices sees none
    let reader = Ident {
        scopes: Some(ScopeSet::parse("flynnos:read").unwrap()),
        ..who("c")
    };
    let s = r.sheet(&reader, &sa);
    assert!(s.get("jobs").is_none(), "{s}");
}

#[test]
fn an_unknown_handle_is_not_found_and_the_bare_id_is_the_callers_own() {
    let r = rig();
    let a = who("a");
    let sa = r.session(&a);
    let (v, err) = r.call(&a, "get", json!({"ids": ["@session/s-999-zzzz"]}));
    assert!(err, "{v}");
    assert_eq!(v["error"]["code"], "not_found", "{v}");

    let own = r.ok(&a, "get", json!({"session": sa, "ids": ["@session"]}));
    assert_eq!(own["items"][0]["fields"]["session"], sa.as_str(), "{own}");
    assert_eq!(own["items"][0]["fields"]["writes"], json!([]), "{own}");
}
