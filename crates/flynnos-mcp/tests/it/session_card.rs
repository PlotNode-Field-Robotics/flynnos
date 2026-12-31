//! Ledger lane 1C: what a bound session's receipts say about it, and what
//! `@sessions` shows. Synthetic data only.

use disc_store_file::MemStore;
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_sextant::{Door, MemOpStore, Sextant, SextantConfig};
use flynnos_tron::{Plugins, Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;

struct T {
    core: Core<MemStore>,
    sx: Arc<Sextant>,
    who: Ident,
}

fn t() -> T {
    let clock = Arc::new(ManualClock::new(1_796_472_000_000));
    let zone = HomeZone::default();
    let z = zone.clone();
    let mut b = Plugins::builder();
    b.add(flynnos_tickets::plugin(Arc::new(move |ms| z.date(ms))))
        .unwrap();
    b.add(flynnos_assets::plugin(flynnos_assets::computed::utc()))
        .unwrap();
    b.add(flynnos_tickets::blobs_plugin()).unwrap();
    b.add(flynnos_codex::plugin()).unwrap();
    b.add(flynnos_projects::plugin()).unwrap();
    b.add(flynnos_records::plugin()).unwrap();
    let tron = Tron::boot(
        MemStore::new(),
        b.build(),
        TronConfig::default(),
        clock.clone(),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    let sx = Arc::new(
        Sextant::open(
            Box::new(MemOpStore::new(clock.clone())),
            clock,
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
    let who = Ident {
        actor: Some(Actor {
            agent: "desk-a".into(),
            session: "desk-a-conn".into(),
        }),
        door: Door::Local,
        scopes: None,
    };
    T { core, sx, who }
}

impl T {
    fn call(&self, tool: &str, args: Value) -> (Value, bool) {
        let r = self.core.call(tool, args.as_object().cloned(), &self.who);
        (
            r.structured_content.clone().unwrap_or(Value::Null),
            r.is_error.unwrap_or(false),
        )
    }

    fn ok(&self, tool: &str, args: Value) -> Value {
        let (sc, err) = self.call(tool, args);
        assert!(!err, "{tool} failed: {sc}");
        sc
    }

    fn session(&self, args: Value) -> String {
        self.ok("brief", args)["session"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    fn create(&self, s: &str, op: Value, key: &str) -> String {
        let p = self.ok("plan", json!({"ops":[op],"session":s}));
        let r = self.ok(
            "apply",
            json!({"plan_id":p["plan_id"],"idempotency_key":key,"session":s}),
        );
        r["data"]["created_ids"][0].as_str().unwrap().to_owned()
    }

    /// A ticket and an order for it, issued by `lead`. Returns the ticket
    /// and the order's number.
    fn order(&self, lead: &str, model: &str, n: u32) -> (String, u64) {
        let ft = self.create(
            lead,
            json!({"op":"create","kind":"build","fields":{"subject":format!("synthetic build {n}")}}),
            &format!("k-sc-tick-{n}"),
        );
        let cp = self.create(
            lead,
            json!({"op":"create","kind":"handoff","fields":{"objective":"synthetic objective",
                "remaining":["x"],"receiver":"builder","item":ft,"role":"builder",
                "model":model,"parent":lead}}),
            &format!("k-sc-order-{n}"),
        );
        let number = cp.strip_prefix("CP-").unwrap().parse().unwrap();
        (ft, number)
    }

    fn comment(&self, s: &str, id: &str, key: &str) -> (Value, bool) {
        self.call(
            "comment",
            json!({"id":id,"body":"synthetic","idempotency_key":key,"session":s}),
        )
    }

    /// The journal blob of the newest receipt.
    fn blob(&self) -> Value {
        self.core
            .store
            .read(|v, _| v.journal.values().next_back().unwrap().blob.clone())
    }

    fn row(&self, s: &str) -> Value {
        let r = self.ok("get", json!({"ids":["@sessions"],"session":s}));
        r["items"][0]["fields"]["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["id"] == s)
            .unwrap()
            .clone()
    }
}

#[test]
fn a_session_with_no_order_adds_nothing() {
    let t = t();
    let lead = t.session(json!({}));
    t.order(&lead, "test-model-1", 1);
    let blob = t.blob();
    assert!(blob.get("w").is_none(), "{blob}");
    assert!(blob.get("card").is_none(), "{blob}");
    let row = t.row(&lead);
    assert!(row.get("work").is_none(), "{row}");
}

#[test]
fn the_card_is_written_once_and_a_refused_write_does_not_use_it_up() {
    let t = t();
    let lead = t.session(json!({}));
    let (ft, work) = t.order(&lead, "test-model-1", 2);
    let helper = t.session(json!({"model":"test-model-2"}));
    assert!(t.sx.bind(&helper, Some(work), None, None));
    let (sc, err) = t.comment(&helper, "FT-999999", "k-sc-refused-2");
    assert!(err, "{sc}");
    let (sc, err) = t.comment(&helper, &ft, "k-sc-first-2");
    assert!(!err, "{sc}");
    let blob = t.blob();
    let w = format!("CP-{work}");
    assert_eq!(blob["w"], w, "{blob}");
    assert_eq!(blob["card"]["s"], helper, "{blob}");
    assert_eq!(blob["card"]["w"], w, "{blob}");
    assert_eq!(blob["card"]["parent"], lead, "{blob}");
    assert_eq!(blob["card"]["model"], "test-model-2", "{blob}");
    assert_eq!(blob["card"]["model_src"], "claimed", "{blob}");
    let (sc, err) = t.comment(&helper, &ft, "k-sc-second-2");
    assert!(!err, "{sc}");
    let blob = t.blob();
    assert_eq!(blob["w"], w, "{blob}");
    assert!(blob.get("card").is_none(), "{blob}");

    let row = t.row(&helper);
    assert_eq!(row["work"], w, "{row}");
    assert_eq!(row["ticket"], ft, "{row}");
    assert_eq!(row["role"], "builder", "{row}");
    assert_eq!(row["model_claimed"], "test-model-2", "{row}");
    assert_eq!(row["model_assigned"], "test-model-1", "{row}");
    assert_eq!(row["model_mismatch"], true, "{row}");
}

#[test]
fn an_unnamed_session_carries_the_assigned_model_and_a_new_order_a_new_card() {
    let t = t();
    let lead = t.session(json!({}));
    let (ft, first) = t.order(&lead, "test-model-1", 3);
    let (_, second) = t.order(&lead, "test-model-3", 4);
    let helper = t.session(json!({}));
    t.sx.bind(&helper, Some(first), None, None);
    t.comment(&helper, &ft, "k-sc-a-3");
    let blob = t.blob();
    assert_eq!(blob["card"]["model"], "test-model-1", "{blob}");
    assert_eq!(blob["card"]["model_src"], "assigned", "{blob}");
    t.sx.bind(&helper, Some(second), None, None);
    t.comment(&helper, &ft, "k-sc-b-3");
    let blob = t.blob();
    assert_eq!(blob["card"]["w"], format!("CP-{second}"), "{blob}");
    assert_eq!(blob["card"]["model"], "test-model-3", "{blob}");
}
