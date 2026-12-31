//! Tests of ledger lane 2H: `paths` and `devices` on claims, and the overlap
//! a new claim is told about.

use disc_store_file::MemStore;
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_sextant::{Door, MemOpStore, Sextant, SextantConfig};
use flynnos_tron::{Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;

struct T {
    clock: Arc<ManualClock>,
    core: Core<MemStore>,
    sx: Arc<Sextant>,
}

fn t() -> T {
    let zone = HomeZone::default();
    let clock = Arc::new(ManualClock::new(1_796_472_000_000));
    let tron = Tron::boot(
        MemStore::new(),
        flynnos_mcp::default_plugins(&zone).expect("the plugins load"),
        TronConfig::default(),
        clock.clone(),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    let sx = Arc::new(
        Sextant::open(
            Box::new(MemOpStore::new(clock.clone())),
            clock.clone(),
            Arc::new(CounterRng::default()),
            SextantConfig::default(),
        )
        .unwrap(),
    );
    let core = Core::new(
        Arc::new(tron),
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: zone,
        },
    )
    .with_sextant(sx.clone());
    T { clock, core, sx }
}

impl T {
    fn call(&self, name: &str, args: Value) -> (Value, bool) {
        let who = Ident {
            actor: Some(Actor {
                agent: "desk-a".into(),
                session: "desk-a-conn".into(),
            }),
            door: Door::Local,
            scopes: None,
        };
        let r = self.core.call(name, args.as_object().cloned(), &who);
        (
            r.structured_content.clone().unwrap_or(Value::Null),
            r.is_error.unwrap_or(false),
        )
    }

    fn ok(&self, name: &str, args: Value) -> Value {
        let (sc, err) = self.call(name, args.clone());
        assert!(!err, "{name} {args} failed: {sc}");
        sc
    }

    fn session(&self) -> String {
        self.ok("brief", json!({}))["session"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    fn make(&self, session: &str, kind: &str, fields: Value, key: &str) -> String {
        let p = self.ok(
            "plan",
            json!({"ops":[{"op":"create","kind":kind,"fields":fields}],"session":session}),
        );
        let r = self.ok(
            "apply",
            json!({"plan_id":p["plan_id"],"idempotency_key":key,"session":session}),
        );
        r["data"]["created_ids"][0].as_str().unwrap().to_owned()
    }

    fn task(&self, session: &str, key: &str) -> String {
        self.make(
            session,
            "task",
            json!({"subject":"synthetic","status":"todo"}),
            key,
        )
    }

    fn claim(&self, session: &str, id: &str, extra: Value, key: &str) -> Value {
        let mut args = json!({"ids":[id],"session":session,"idempotency_key":key});
        for (k, v) in extra.as_object().unwrap() {
            args[k] = v.clone();
        }
        self.ok("claim", args)
    }

    fn order(&self, session: &str, extra: Value, key: &str) -> String {
        let mut f = json!({"objective":"synthetic order","remaining":["one"],"receiver":"any"});
        for (k, v) in extra.as_object().unwrap() {
            f[k] = v.clone();
        }
        self.make(session, "handoff", f, key)
    }
}

#[test]
fn a_claim_is_told_who_holds_the_same_files_and_devices() {
    let t = t();
    let (a, b) = (t.session(), t.session());
    let one = t.task(&a, "k-2h-0001");
    let two = t.task(&a, "k-2h-0002");
    let first = t.claim(
        &a,
        &one,
        json!({"paths":["src/recall/**","docs/a.md"],"devices":["Bench"]}),
        "k-2h-0003",
    );
    assert!(first["data"].get("overlap").is_none(), "{first}");
    let second = t.claim(
        &b,
        &two,
        json!({"paths":["src/recall/index.rs","web/x.ts"],"devices":["bench"]}),
        "k-2h-0004",
    );
    let rows = second["data"]["overlap"].as_array().expect("an overlap");
    assert_eq!(rows.len(), 1, "{second}");
    assert_eq!(rows[0]["claim"], first["data"]["claim"]);
    assert_eq!(rows[0]["session"], a);
    assert_eq!(rows[0]["items"], json!([one]));
    assert_eq!(
        rows[0]["paths"],
        json!([{"yours":"src/recall/index.rs","theirs":"src/recall/**"}])
    );
    assert_eq!(rows[0]["devices"], json!(["bench"]));
    // a warning: the claim was made
    assert!(second["data"]["token"].is_string(), "{second}");
}

#[test]
fn nothing_is_said_without_paths_or_without_a_shared_one() {
    let t = t();
    let (a, b) = (t.session(), t.session());
    let one = t.task(&a, "k-2h-0010");
    let two = t.task(&a, "k-2h-0011");
    let three = t.task(&a, "k-2h-0012");
    t.claim(&a, &one, json!({"paths":["src/**"]}), "k-2h-0013");
    for (id, extra, key) in [
        (&two, json!({}), "k-2h-0014"),
        (&three, json!({"paths":["web/**"]}), "k-2h-0015"),
    ] {
        let r = t.claim(&b, id, extra, key);
        assert!(r["data"].get("overlap").is_none(), "{r}");
    }
}

#[test]
fn a_renewal_keeps_them_and_a_lapsed_claim_holds_nothing() {
    let t = t();
    let (a, b) = (t.session(), t.session());
    let one = t.task(&a, "k-2h-0020");
    let two = t.task(&a, "k-2h-0021");
    let three = t.task(&a, "k-2h-0022");
    let first = t.claim(&a, &one, json!({"paths":["src/a.rs"]}), "k-2h-0023");
    let renew = json!({"id":first["data"]["claim"],"token":first["data"]["token"]});
    t.ok(
        "claim",
        json!({"renew":renew,"session":a,"ttl_s":600,"idempotency_key":"k-2h-0024"}),
    );
    // new ones on a renewal would be dropped, so they are refused
    let (r, err) = t.call(
        "claim",
        json!({"renew":renew,"paths":["src/b.rs"],"session":a,"idempotency_key":"k-2h-0025"}),
    );
    assert!(err, "{r}");
    assert_eq!(r["error"]["code"], "invalid_argument", "{r}");

    let second = t.claim(&b, &two, json!({"paths":["src/a.rs"]}), "k-2h-0026");
    assert_eq!(
        second["data"]["overlap"][0]["claim"], first["data"]["claim"],
        "{second}"
    );
    t.clock.advance(61 * 60 * 1000);
    let third = t.claim(&b, &three, json!({"paths":["src/a.rs"]}), "k-2h-0027");
    assert!(third["data"].get("overlap").is_none(), "{third}");
}

#[test]
fn standing_orders_count_and_the_session_s_own_does_not() {
    let t = t();
    let (pm, helper) = (t.session(), t.session());
    let one = t.task(&pm, "k-2h-0030");
    let two = t.task(&pm, "k-2h-0031");
    let mine = t.order(
        &pm,
        json!({"item":one,"paths":["src/recall/**"]}),
        "k-2h-0032",
    );
    let other = t.order(
        &pm,
        json!({"item":two,"role":"builder","paths":["src/recall/index.rs"]}),
        "k-2h-0033",
    );
    t.order(
        &pm,
        json!({"state":"returned","paths":["src/**"]}),
        "k-2h-0034",
    );
    let n = mine.strip_prefix("CP-").unwrap().parse().unwrap();
    assert!(t.sx.bind(&helper, Some(n), None, None));
    let r = t.claim(
        &helper,
        &one,
        json!({"paths":["src/recall/**"]}),
        "k-2h-0035",
    );
    let rows = r["data"]["overlap"].as_array().expect("an overlap");
    assert_eq!(rows.len(), 1, "{r}");
    assert_eq!(rows[0]["order"], other, "{r}");
    assert_eq!(rows[0]["item"], two, "{r}");
    assert_eq!(rows[0]["role"], "builder", "{r}");
}

#[test]
fn what_is_not_a_path_or_a_device_name_is_refused_and_the_key_stays_free() {
    let t = t();
    let a = t.session();
    let id = t.task(&a, "k-2h-0040");
    let long = "a".repeat(201);
    for (arg, value) in [
        ("paths", "../up.rs"),
        ("paths", "/etc/x"),
        ("paths", "~/x"),
        ("paths", "C:x"),
        ("paths", "a\\b"),
        ("paths", "src/*.rs"),
        ("paths", "**"),
        ("paths", ""),
        ("paths", long.as_str()),
        ("devices", ""),
        ("devices", long.as_str()),
    ] {
        let mut args = json!({"ids":[id],"session":a,"idempotency_key":"k-2h-0041"});
        args[arg] = json!([value]);
        let (r, err) = t.call("claim", args);
        assert!(err, "{arg} {value:?}: {r}");
        assert_eq!(r["error"]["code"], "invalid_argument", "{value:?}: {r}");
    }
    t.claim(&a, &id, json!({"paths":["src/**"]}), "k-2h-0041");
    // the same key with other paths is another request
    let (r, err) = t.call(
        "claim",
        json!({"ids":[id],"session":a,"paths":["web/**"],"idempotency_key":"k-2h-0041"}),
    );
    assert!(err, "{r}");
}
