//! Ledger lane 1A: the server fills a work order, answers with its id,
//! overlaps and prompt, and a retry replays after the ticket changed.
//! Synthetic data only.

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
    who: Ident,
    session: String,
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
    let sx = Sextant::open(
        Box::new(MemOpStore::new(clock.clone())),
        clock,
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
    let who = Ident {
        actor: Some(Actor {
            agent: "desk-a".into(),
            session: "desk-a-conn".into(),
        }),
        door: Door::Local,
        scopes: None,
    };
    let mut t = T {
        core,
        who,
        session: String::new(),
    };
    t.session = t.ok("brief", json!({}))["session"]
        .as_str()
        .unwrap()
        .to_owned();
    t
}

impl T {
    fn call(&self, tool: &str, mut args: Value) -> (Value, bool) {
        if !self.session.is_empty() {
            args["session"] = json!(self.session);
        }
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

    fn write(&self, ops: Value, key: &str) -> Value {
        let p = self.ok("plan", json!({ "ops": ops }));
        self.ok(
            "apply",
            json!({"plan_id": p["plan_id"], "idempotency_key": key}),
        )
    }

    /// A build ticket with two done-lines.
    fn ticket(&self, key: &str) -> String {
        let r = self.write(
            json!([{"op":"create","kind":"build","fields":{"subject":format!("synthetic build {key}"),
                "acceptance":[{"text":"the first line holds","done":false},
                              {"text":"the second line holds","done":false}]}}]),
            key,
        );
        r["data"]["created_ids"][0].as_str().unwrap().to_owned()
    }

    fn fields(&self, id: &str) -> Value {
        self.ok("get", json!({"ids":[id],"view":"full"}))["items"][0]["fields"].clone()
    }
}

fn order(ticket: &str, paths: &[&str]) -> Value {
    json!([{"op":"create","kind":"handoff","item":ticket,"role":"builder",
        "objective":"synthetic objective","paths":paths}])
}

#[test]
fn an_order_is_filled_from_its_ticket_and_answered_with_a_short_prompt() {
    let t = t();
    let ft = t.ticket("k-wo-tick-1");
    let r = t.ok(
        "apply",
        json!({"ops": order(&ft, &["src/a/**"]), "idempotency_key":"k-wo-order-1"}),
    );
    let w = &r["data"]["work_orders"][0];
    let id = w["id"].as_str().unwrap();
    assert!(id.starts_with("CP-"), "{r}");
    assert_eq!(w["item"], ft, "{r}");
    assert_eq!(w["overlap"], json!([]), "{r}");
    let prompt = w["prompt"].as_str().unwrap();
    assert!(prompt.contains(&format!("\"work\":\"{id}\"")), "{prompt}");
    assert!(prompt.len() < 400, "{}", prompt.len());
    let f = t.fields(id);
    assert_eq!(
        f["remaining"],
        json!(["the first line holds", "the second line holds"])
    );
    assert_eq!(f["receiver"], "builder");
    assert_eq!(f["parent"], t.session);
    assert!(f["cursor"].as_u64().is_some(), "{f}");
    assert!(
        f["established"][0].as_str().unwrap().starts_with(&ft),
        "{f}"
    );
}

#[test]
fn what_the_issuer_wrote_is_kept() {
    let t = t();
    let ft = t.ticket("k-wo-tick-2");
    let mut ops = order(&ft, &[]);
    ops[0]["remaining"] = json!(["only this"]);
    ops[0]["receiver"] = json!("any");
    let r = t.write(ops, "k-wo-order-2");
    let f = t.fields(r["data"]["work_orders"][0]["id"].as_str().unwrap());
    assert_eq!(f["remaining"], json!(["only this"]));
    assert_eq!(f["receiver"], "any");
}

#[test]
fn a_handoff_with_no_item_is_not_filled() {
    let t = t();
    let (sc, err) = t.call(
        "apply",
        json!({"ops":[{"op":"create","kind":"handoff","objective":"synthetic"}],
            "idempotency_key":"k-wo-plain-1"}),
    );
    assert!(err, "remaining and receiver are still required: {sc}");
    let r = t.ok(
        "apply",
        json!({"ops":[{"op":"create","kind":"handoff","objective":"synthetic",
            "remaining":["x"],"receiver":"any"}],"idempotency_key":"k-wo-plain-2"}),
    );
    assert!(r["data"].get("work_orders").is_none(), "{r}");
}

/// Trap 1 of the lane plan: what the server fills moves with the ledger, so
/// the key is judged on the ops as sent.
#[test]
fn the_same_key_replays_after_the_ticket_changed() {
    let t = t();
    let ft = t.ticket("k-wo-tick-3");
    let call = json!({"ops": order(&ft, &[]), "idempotency_key":"k-wo-order-3"});
    let first = t.ok("apply", call.clone());
    let v = t.ok("get", json!({"ids":[ft]}))["items"][0]["v"].clone();
    t.write(
        json!([{"op":"update","id":ft,"expected_version":v,"set":{"acceptance":[
            {"text":"a new line","done":false}]}}]),
        "k-wo-change-3",
    );
    let again = t.ok("apply", call);
    assert_eq!(again["mws"]["replayed"], json!(true), "{again}");
    assert_eq!(
        again["data"]["work_orders"][0]["id"],
        first["data"]["work_orders"][0]["id"]
    );
    // the same key for other ops is still a reused key
    let (sc, err) = t.call(
        "apply",
        json!({"ops": order(&ft, &["src/b.rs"]), "idempotency_key":"k-wo-order-3"}),
    );
    assert!(err, "{sc}");
    assert!(sc.to_string().contains("idempotency_key_reused"), "{sc}");
}

#[test]
fn a_second_order_names_the_ticket_and_files_it_shares() {
    let t = t();
    let (one, two) = (t.ticket("k-wo-tick-4"), t.ticket("k-wo-tick-5"));
    let first = t.write(order(&one, &["src/a/**"]), "k-wo-order-4");
    let first = first["data"]["work_orders"][0]["id"].clone();
    let second = t.write(order(&two, &["src/a/b.rs"]), "k-wo-order-5");
    let w = &second["data"]["work_orders"][0];
    assert_eq!(w["overlap"][0]["with"], first, "{second}");
    assert_eq!(
        w["overlap"][0]["paths"],
        json!([["src/a/b.rs", "src/a/**"]]),
        "{second}"
    );
    let f = t.fields(w["id"].as_str().unwrap());
    assert!(f["constraints"].to_string().contains("shares files"), "{f}");
}

fn lines(n: usize) -> Value {
    json!(
        (1..=n)
            .map(|i| json!({"text": format!("synthetic line {i}"), "done": false}))
            .collect::<Vec<_>>()
    )
}

/// Review of item 1, must-fix 1: a card never loses a done-line.
#[test]
fn a_ticket_with_more_lines_than_a_card_holds_gets_no_card() {
    let t = t();
    let ft = t.ticket("k-wo-tick-6");
    let call = json!({"ops": order(&ft, &[]), "idempotency_key":"k-wo-order-6"});
    t.ok("apply", call.clone());
    let v = t.ok("get", json!({"ids":[ft]}))["items"][0]["v"].clone();
    t.write(
        json!([{"op":"update","id":ft,"expected_version":v,"set":{"acceptance":lines(25)}}]),
        "k-wo-change-6",
    );
    let (sc, err) = t.call(
        "apply",
        json!({"ops": order(&ft, &[]), "idempotency_key":"k-wo-order-7"}),
    );
    assert!(err, "{sc}");
    assert!(sc.to_string().contains("25 acceptance lines"), "{sc}");
    let (sc, err) = t.call("plan", json!({"ops": order(&ft, &[])}));
    assert!(err, "{sc}");
    // the first call still replays
    let again = t.ok("apply", call);
    assert_eq!(again["mws"]["replayed"], json!(true), "{again}");
    // the issuer's own lines are taken
    let mut ops = order(&ft, &[]);
    ops[0]["remaining"] = json!(["all the lines of the ticket"]);
    t.ok(
        "apply",
        json!({"ops": ops, "idempotency_key":"k-wo-order-8"}),
    );
}

/// Review of item 1, must-fix 2: the issuer cannot write who issued a card or
/// how it ended.
#[test]
fn the_issuer_sets_only_the_issuing_fields() {
    let t = t();
    let ft = t.ticket("k-wo-tick-9");
    let forged = [
        ("parent", json!("s-9-zzzz")),
        ("state", json!("returned")),
        ("accepted_by", json!("s-9-zzzz")),
        ("understood", json!("synthetic")),
        ("result", json!("done")),
        ("returned", json!([{"n":1,"met":true,"how":"confirmed"}])),
        ("cursor", json!(1)),
    ];
    for (i, (name, value)) in forged.iter().enumerate() {
        let mut inner = order(&ft, &[]);
        inner[0]["fields"] = json!({ *name: value });
        let mut tries = vec![inner];
        // at the top level `parent` is the parent item, not the field
        if *name != "parent" {
            let mut top = order(&ft, &[]);
            top[0][*name] = value.clone();
            tries.push(top);
        }
        let template = json!({"op":"create","kind":"handoff","fields":{"item":ft,
            "objective":"synthetic","remaining":["x"],"receiver":"any", *name: value}});
        tries.push(json!([{"op":"for_each","values":[1],"template":template}]));
        for (j, ops) in tries.into_iter().enumerate() {
            let (sc, err) = t.call("plan", json!({"ops": ops}));
            assert!(err, "{name} {j}: {sc}");
            assert!(
                sc.to_string().contains("not set by the issuer"),
                "{name} {j}: {sc}"
            );
            if j == 0 {
                let key = format!("k-wo-forge-{i}");
                let (sc, err) = t.call("apply", json!({"ops": ops, "idempotency_key": key}));
                assert!(err, "{name}: {sc}");
            }
        }
    }
}

/// One source for who writes what: every field of a card is either the
/// issuer's, listed here, or refused to it. A new field fails until it is put
/// on one side.
#[test]
fn every_card_field_is_the_issuers_or_refused_to_it() {
    use flynnos_items::schema::Schema;
    let issuers = [
        "item",
        "role",
        "objective",
        "model",
        "paths",
        "devices",
        "orders",
        "remaining",
        "established",
        "constraints",
        "receiver",
        "worktree",
        "branch",
    ];
    let t = t();
    let ft = t.ticket("k-wo-tick-10");
    let schema = flynnos_records::RecordSchema::default();
    for f in &schema.kind("handoff").unwrap().fields {
        let name = f.name.as_str();
        let mut ops = order(&ft, &[]);
        if name != "item" {
            ops[0]["fields"] = json!({ name: "synthetic" });
        }
        let (sc, _) = t.call("plan", json!({"ops": ops}));
        let refused = sc.to_string().contains("not set by the issuer");
        assert_ne!(issuers.contains(&name), refused, "{name}: {sc}");
    }
}
