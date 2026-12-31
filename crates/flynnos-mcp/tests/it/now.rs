//! Ledger lane 3B: the board and `get @now`. Synthetic data only.

use disc_store_file::MemStore;
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::now::{board, board_of};
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_sextant::{Door, MemOpStore, Sextant, SextantConfig};
use flynnos_tron::{Plugins, Tron, TronConfig};
use serde_json::{Value, json};
use std::cell::Cell;
use std::sync::Arc;

const NOW: i64 = 1_796_472_000_000;
const HOUR: i64 = 3_600_000;
/// Past idle, and short of the claim's lease.
const IDLE: i64 = 40 * 60 * 1000;

struct Rig {
    core: Core<MemStore>,
    clock: Arc<ManualClock>,
    keys: Cell<u32>,
}

fn rig() -> Rig {
    let zone = HomeZone::default();
    let z = zone.clone();
    let mut b = Plugins::builder();
    b.add(flynnos_tickets::plugin(Arc::new(move |ms| z.date(ms))))
        .unwrap();
    b.add(flynnos_tickets::blobs_plugin()).unwrap();
    b.add(flynnos_records::plugin()).unwrap();
    let clock = Arc::new(ManualClock::new(NOW));
    let tron = Tron::boot(
        MemStore::new(),
        b.build(),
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
    let core = Core::new(
        Arc::new(tron),
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: zone,
        },
    )
    .with_sextant(Arc::new(sx));
    Rig {
        core,
        clock,
        keys: Cell::new(0),
    }
}

impl Rig {
    fn ok(&self, tool: &str, args: Value) -> Value {
        let who = Ident {
            actor: Some(Actor {
                agent: "claude".into(),
                session: "conn".into(),
            }),
            door: Door::Local,
            scopes: None,
        };
        let r = self.core.call(tool, args.as_object().cloned(), &who);
        let out = r.structured_content.clone().unwrap_or(Value::Null);
        assert_ne!(r.is_error, Some(true), "{tool} {args}: {out}");
        out
    }

    fn key(&self) -> String {
        self.keys.set(self.keys.get() + 1);
        format!("k-now-{:04}", self.keys.get())
    }

    fn session(&self) -> String {
        self.ok("brief", json!({}))["session"]
            .as_str()
            .expect("a session")
            .to_owned()
    }

    fn create(&self, op: Value) -> String {
        let p = self.ok("plan", json!({"ops": [op]}));
        let r = self.ok(
            "apply",
            json!({"plan_id": p["plan_id"], "idempotency_key": self.key()}),
        );
        r["data"]["created_ids"][0]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    }

    fn task(&self, subject: &str, status: &str) -> String {
        self.create(json!({"op":"create","kind":"task","subject":subject,"status":status}))
    }

    fn claim(&self, id: &str, session: &str) -> Value {
        let c = self.ok(
            "claim",
            json!({"ids":[id],"ttl_s":3600,"session":session,"idempotency_key":self.key()}),
        );
        json!({"claim": c["data"]["claim"], "token": c["data"]["token"]})
    }

    fn row(&self, item: &str) -> Value {
        let b = board(&self.core);
        b["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["item"] == item)
            .cloned()
            .unwrap_or(Value::Null)
    }
}

#[test]
fn doing_idle_and_waiting_for_nothing_is_red() {
    let r = rig();
    let id = r.task("paint the fence", "doing");
    let s = r.session();
    r.claim(&id, &s);
    let row = r.row(&id);
    assert_eq!(
        (&row["state"], &row["red"], &row["wait"]),
        (&json!("doing"), &json!(false), &Value::Null),
        "{row}"
    );
    assert_eq!(row["session"], json!(s));
    assert_eq!(row["holds"], json!([id]));
    r.clock.advance(IDLE);
    let row = r.row(&id);
    assert_eq!(
        (&row["state"], &row["red"]),
        (&json!("idle"), &json!(true)),
        "{row}"
    );
}

#[test]
fn a_ticket_under_way_that_nobody_holds_is_red_and_one_not_started_is_not_shown() {
    let r = rig();
    let doing = r.task("sand the gate", "doing");
    let later = r.task("order paint", "todo");
    assert_eq!(r.row(&doing)["red"], true);
    assert_eq!(r.row(&later), Value::Null);
}

#[test]
fn an_unknown_wait_is_never_red_and_a_met_one_always_is() {
    let r = rig();
    let s = r.session();
    let release = |id: &str, wake: Value| {
        let mut args = r.claim(id, &s);
        args["disposition"] = json!("waiting");
        args["wake"] = wake;
        args["session"] = json!(s);
        args["idempotency_key"] = json!(r.key());
        r.ok("release", args);
    };
    let unknown = r.task("watch the run", "doing");
    release(&unknown, json!({"on":"ci","ref":"#5","then":"merge"}));
    let met = r.task("look again", "doing");
    release(&met, json!({"on":"time","ref":"2026-11-01","then":"look"}));
    r.clock.advance(HOUR);
    let row = r.row(&unknown);
    assert_eq!(row["red"], false, "{row}");
    assert_eq!(row["wait"]["met"], Value::Null, "{row}");
    assert_eq!(row["wait"]["on"], "ci", "{row}");
    let row = r.row(&met);
    assert_eq!(row["red"], true, "{row}");
    assert_eq!(row["wait"]["met"], true, "{row}");
    // red rows come first
    assert_eq!(board(&r.core)["rows"][0]["item"], json!(met));
}

#[test]
fn a_question_counts_what_its_answer_frees() {
    let r = rig();
    let first = r.task("pick a colour", "todo");
    let second = r.task("paint the fence", "todo");
    let own = r.create(
        json!({"op":"create","kind":"task","subject":"choose a gate",
        "status":"waiting","waiting_on":"flynn: which one"}),
    );
    r.create(
        json!({"op":"ask","fields":{"subject":"green or blue?","body":"b","choices":["green","blue"]},
        "on":[first, second]}),
    );
    let b = board(&r.core);
    let top = &b["waiting_on_you"];
    assert_eq!(
        (&top["count"], &top["frees"]),
        (&json!(2), &json!(3)),
        "{b}"
    );
    assert_eq!(
        (&top["rows"][0]["title"], &top["rows"][0]["frees"]),
        (&json!("green or blue?"), &json!(2)),
        "{b}"
    );
    assert_eq!(
        top["rows"][1],
        json!({"item": own, "title": "choose a gate", "frees": 1}),
        "{b}"
    );
}

#[test]
fn a_work_order_is_one_row_with_its_role_and_model() {
    let r = rig();
    let id = r.task("paint the fence", "doing");
    let order = r.create(
        json!({"op":"create","kind":"handoff","item":id,"role":"builder",
        "model":"test-model","objective":"paint","remaining":["prime"],"receiver":"any",
        "paths":["src/fence/**"]}),
    );
    let row = r.row(&id);
    assert_eq!(row["work"], json!(order), "{row}");
    assert_eq!(row["state"], "not accepted", "{row}");
    assert_eq!(row["role"], "builder", "{row}");
    assert_eq!(row["model"], "test-model", "{row}");
    assert_eq!(row["holds"], json!(["src/fence/**"]), "{row}");
    // a new order is not idle yet; one nobody took in half an hour is
    assert_eq!(row["red"], false, "{row}");
    r.clock.advance(HOUR);
    assert_eq!(r.row(&id)["red"], true);
    assert_eq!(board(&r.core)["rows"].as_array().unwrap().len(), 1);
}

#[test]
fn people_never_appear_and_get_now_gives_the_same_board() {
    let r = rig();
    let person = r.create(json!({"op":"create","kind":"person","full_name":"synthetic person"}));
    let id = r.task("paint the fence", "doing");
    let s = r.session();
    r.claim(&person, &s);
    r.claim(&id, &s);
    let b = board(&r.core);
    let all = b.to_string();
    assert!(
        !all.contains("synthetic person") && !all.contains(&person),
        "{all}"
    );
    assert_eq!(b["rows"].as_array().unwrap().len(), 1, "{all}");
    // under the store's lock, the same board and no deadlock
    let under = r
        .core
        .store
        .read(|v, now| board_of(&r.core, v, now, &Default::default()));
    assert_eq!(under, b);
    let got = r.ok("get", json!({"ids":["@now"]}));
    assert_eq!(got["items"][0]["fields"], b, "{got}");
}
