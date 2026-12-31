//! Ledger lane 2I: a work order takes its ticket's claim by the ordinary
//! claim path, so the ordinary claim generation stops an old holder; on an
//! unclaimed ticket the old session is warned once and never refused.
//! Synthetic data only.

use crate::common::{agent, first_created};
use disc_store_file::MemStore;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::brief::BriefCfg;
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_sextant::gate::GateMode;
use flynnos_sextant::{MemOpStore, Sextant, SextantConfig};
use flynnos_tron::{Tron, TronConfig};
use serde_json::{Value, json};
use std::cell::Cell;
use std::sync::Arc;

/// Past the lease of a claim taken for an order.
const LAPSE_MS: i64 = 901_000;

struct T {
    core: Core<MemStore>,
    clock: Arc<ManualClock>,
    who: Ident,
    keys: Cell<u32>,
}

fn t() -> T {
    let clock = Arc::new(ManualClock::new(10_000_000));
    let zone = HomeZone::default();
    let tron = Tron::boot(
        MemStore::new(),
        flynnos_mcp::default_plugins(&zone).expect("the plugins load"),
        TronConfig::default(),
        clock.clone(),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    let sx = Sextant::open(
        Box::new(MemOpStore::new(clock.clone())),
        clock.clone(),
        Arc::new(CounterRng::default()),
        SextantConfig::default(),
    )
    .unwrap();
    let mut cfg = BriefCfg::default();
    cfg.gate = GateMode::Warn;
    let core = Core::new(
        Arc::new(tron),
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: zone,
        },
    )
    .with_sextant(Arc::new(sx))
    .with_brief_cfg(cfg);
    T {
        core,
        clock,
        who: agent("desk-a"),
        keys: Cell::new(0),
    }
}

/// One answer: the structured part, and everything it says.
struct Answer {
    sc: Value,
    all: String,
    error: bool,
}

impl T {
    fn call(&self, sid: &str, tool: &str, mut args: Value) -> Answer {
        if !sid.is_empty() {
            args["session"] = json!(sid);
        }
        let r = self.core.call(tool, args.as_object().cloned(), &self.who);
        let sc = r.structured_content.clone().unwrap_or(Value::Null);
        let all = format!("{sc}{}", serde_json::to_string(&r.content).unwrap());
        Answer {
            sc,
            all,
            error: r.is_error == Some(true),
        }
    }

    fn ok(&self, sid: &str, tool: &str, args: Value) -> Answer {
        let a = self.call(sid, tool, args);
        assert!(!a.error, "{tool}: {}", a.all);
        a
    }

    fn key(&self) -> String {
        self.keys.set(self.keys.get() + 1);
        format!("key-takeover-{:04}", self.keys.get())
    }

    fn session(&self) -> String {
        self.ok("", "brief", json!({})).sc["session"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    fn write(&self, sid: &str, ops: Value) -> Answer {
        let p = self.ok(sid, "plan", json!({"ops": ops}));
        self.ok(
            sid,
            "apply",
            json!({"plan_id": p.sc["plan_id"], "idempotency_key": self.key()}),
        )
    }

    fn version(&self, sid: &str, id: &str) -> Value {
        self.ok(sid, "get", json!({"ids": [id]})).sc["items"][0]["v"].clone()
    }

    fn update(&self, sid: &str, id: &str, set: Value) -> Answer {
        let v = self.version(sid, id);
        self.write(
            sid,
            json!([{"op":"update","id":id,"expected_version":v,"set":set}]),
        )
    }

    fn create(&self, sid: &str, kind: &str, fields: Value) -> String {
        let a = self.write(sid, json!([{"op":"create","kind":kind,"fields":fields}]));
        first_created(&a.sc)
    }

    /// A ticket and an open work order on it.
    fn ordered(&self, pm: &str) -> (String, String) {
        let ticket = self.create(pm, "task", json!({"subject":"sort the toy parts"}));
        let order = self.create(
            pm,
            "handoff",
            json!({"objective":"sort them","remaining":["sorted"],"receiver":"any","item":ticket}),
        );
        (ticket, order)
    }

    fn accept(&self, sid: &str, order: &str) -> Answer {
        let v = self.version(sid, order);
        self.write(
            sid,
            json!([{"op":"accept_handoff","id":order,"expected_version":v}]),
        )
    }

    /// A second `accept_handoff`, by another session.
    // needs lane 1B: until it is merged, an accepted order is not retaken
    // (`illegal_state`) and the tests that retake fail here.
    fn retake(&self, sid: &str, order: &str) -> Answer {
        self.accept(sid, order)
    }

    fn touch(&self, sid: &str, ticket: &str) -> Answer {
        self.update(sid, ticket, json!({"priority": "high"}))
    }
}

const WARNED: &str = "was taken over";

#[test]
fn a_stale_holder_is_stopped_by_the_claim_generation() {
    let t = t();
    let (pm, old, new) = (t.session(), t.session(), t.session());
    let (ticket, order) = t.ordered(&pm);
    let first = t.accept(&old, &order);
    let c = first.sc["data"]["order_claims"][0].clone();
    assert_eq!(c["item"], json!(ticket), "{}", first.all);
    let claim = json!({"id": c["claim"], "token": c["token"]});

    t.clock.advance(LAPSE_MS);
    let second = t.retake(&new, &order);
    assert_eq!(
        second.sc["data"]["order_claims"][0]["claimed"], true,
        "{}",
        second.all
    );

    let v = t.version(&old, &ticket);
    let r = t.call(
        &old,
        "plan",
        json!({"ops":[{"op":"update","id":ticket,"expected_version":v,"set":{"priority":"low"}}],
            "claim": claim}),
    );
    assert!(r.error, "{}", r.all);
    assert_eq!(
        r.sc["error"]["problems"][0]["code"], "stale_generation",
        "{}",
        r.all
    );
}

#[test]
fn an_unclaimed_ticket_warns_the_old_session_once_and_the_write_goes_through() {
    let t = t();
    let (pm, old, new) = (t.session(), t.session(), t.session());
    let (ticket, order) = t.ordered(&pm);
    t.accept(&old, &order);
    t.clock.advance(LAPSE_MS);
    t.retake(&new, &order);
    t.clock.advance(LAPSE_MS);

    let first = t.touch(&old, &ticket);
    assert!(first.all.contains(WARNED), "{}", first.all);
    assert!(first.all.contains(&new), "names the holder: {}", first.all);
    let again = t.update(&old, &ticket, json!({"priority": "low"}));
    assert!(!again.all.contains(WARNED), "{}", again.all);
    let got = t.ok(&old, "get", json!({"ids":[ticket], "view":"full"}));
    assert_eq!(
        got.sc["items"][0]["fields"]["priority"], "low",
        "{}",
        got.all
    );
}

#[test]
fn a_comment_is_free_and_so_is_every_other_ticket() {
    let t = t();
    let (pm, old, new) = (t.session(), t.session(), t.session());
    let (ticket, order) = t.ordered(&pm);
    let other = t.create(&pm, "task", json!({"subject":"label the toy bins"}));
    t.accept(&old, &order);
    t.clock.advance(LAPSE_MS);
    t.retake(&new, &order);
    t.clock.advance(LAPSE_MS);

    let c = t.ok(
        &old,
        "comment",
        json!({"id": ticket, "body": "left one bin half done", "idempotency_key": t.key()}),
    );
    assert!(!c.all.contains(WARNED), "{}", c.all);
    let o = t.touch(&old, &other);
    assert!(!o.all.contains(WARNED), "{}", o.all);
}

#[test]
fn sessions_with_no_order_and_the_holder_are_not_warned() {
    let t = t();
    let (pm, old, new, bystander) = (t.session(), t.session(), t.session(), t.session());
    let (ticket, order) = t.ordered(&pm);
    t.accept(&old, &order);
    t.clock.advance(LAPSE_MS);
    t.retake(&new, &order);
    t.clock.advance(LAPSE_MS);

    let b = t.touch(&bystander, &ticket);
    assert!(!b.all.contains(WARNED), "{}", b.all);
    let n = t.update(&new, &ticket, json!({"priority": "low"}));
    assert!(!n.all.contains(WARNED), "{}", n.all);
}

#[test]
fn an_accept_stands_when_another_session_holds_the_ticket() {
    let t = t();
    let (pm, helper) = (t.session(), t.session());
    let (ticket, order) = t.ordered(&pm);
    t.ok(
        &pm,
        "claim",
        json!({"ids":[ticket], "idempotency_key": t.key()}),
    );
    let a = t.accept(&helper, &order);
    let c = &a.sc["data"]["order_claims"][0];
    assert_eq!(c["claimed"], false, "{}", a.all);
    assert_eq!(c["held_by"], json!(pm), "{}", a.all);
    assert!(c.get("token").is_none(), "{}", a.all);
}
