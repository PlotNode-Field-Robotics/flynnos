//! Write receipts (FT-204): every write result carries the `receipt` block
//! (seq_first, seq_last, record_hash, tree_size, checkpoint), its values match
//! the ledger, and a replay returns the same block.

use disc_store_file::MemStore;
use flynnos_items::TestSchema;
use flynnos_items::model::Actor;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::{Config, Core, Ident};
use flynnos_platform::HomeZone;
use flynnos_tron::{Plugins, Tron, TronConfig};
use serde_json::{Value, json};
use std::sync::Arc;

fn core() -> Core<MemStore> {
    let tron = Tron::boot(
        MemStore::new(),
        Plugins::schema_only(Arc::new(TestSchema::default())),
        TronConfig::default(),
        Arc::new(ManualClock::new(10_000_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    Core::new(
        Arc::new(tron),
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: HomeZone::default(),
        },
    )
}

fn who(n: &str) -> Ident {
    Ident {
        actor: Some(Actor {
            agent: n.into(),
            session: format!("{n}-s"),
        }),
        door: flynnos_sextant::Door::Local,
        scopes: None,
    }
}

fn ok(c: &Core<MemStore>, name: &str, args: Value, w: &Ident) -> Value {
    let r = c.call(name, args.as_object().cloned(), w);
    assert!(r.is_error != Some(true), "{name} failed: {:?}", r.content);
    r.structured_content.unwrap()
}

/// The block is complete and agrees with the ledger block and the chain.
fn check(c: &Core<MemStore>, r: &Value) -> Value {
    let rc = &r["data"]["receipt"];
    let ledger = &r["data"]["ledger"];
    let first = ledger["first_seq"].as_u64().unwrap();
    let records = ledger["records"].as_u64().unwrap();
    assert_eq!(rc["seq_first"], json!(first), "{r}");
    assert_eq!(rc["seq_last"], json!(first + records - 1), "{r}");
    assert_eq!(rc["tree_size"], json!(first + records), "{r}");
    let hash = rc["record_hash"].as_str().unwrap();
    assert_eq!(hash.len(), 64, "{r}");
    assert!(hash.starts_with(ledger["head"].as_str().unwrap()), "{r}");
    assert!(rc["checkpoint"].is_null(), "no checkpoint index yet: {r}");
    // this write was the newest: its last record is the chain head
    assert_eq!(c.store.head(), Some((first + records - 1, hash.to_owned())));
    rc.clone()
}

#[test]
fn every_write_path_carries_a_receipt_and_replays_return_the_same_one() {
    let c = core();
    let a = who("claude");
    let p = ok(
        &c,
        "plan",
        json!({"ops": [{"op":"create","kind":"task","fields":{"title":"X","description":"d"}}]}),
        &a,
    );
    let apply = json!({"plan_id": p["plan_id"], "idempotency_key": "key-rcpt-apply"});
    let first = ok(&c, "apply", apply.clone(), &a);
    let r_apply = check(&c, &first);
    let again = ok(&c, "apply", apply, &a);
    assert_eq!(again["mws"]["replayed"], true);
    assert_eq!(again["data"]["receipt"], r_apply, "apply replay");

    let cm = json!({"id": "FT-1", "body": "hello", "idempotency_key": "key-rcpt-cmt"});
    let first = ok(&c, "comment", cm.clone(), &a);
    let r_cm = check(&c, &first);
    assert!(r_cm["seq_first"].as_u64() > r_apply["seq_last"].as_u64());
    assert_eq!(
        ok(&c, "comment", cm, &a)["data"]["receipt"],
        r_cm,
        "comment replay"
    );

    let cl = json!({"ids": ["FT-1"], "ttl_s": 30, "idempotency_key": "key-rcpt-claim"});
    let first = ok(&c, "claim", cl.clone(), &a);
    let r_cl = check(&c, &first);
    let again = ok(&c, "claim", cl, &a);
    assert_eq!(again["mws"]["replayed"], true);
    assert_eq!(again["data"]["receipt"], r_cl, "claim replay");

    let rel = json!({"claim": "cl-1", "token": first["data"]["token"], "disposition": "done", "idempotency_key": "key-rcpt-rel"});
    let first = ok(&c, "release", rel.clone(), &a);
    let r_rel = check(&c, &first);
    assert_eq!(
        ok(&c, "release", rel, &a)["data"]["receipt"],
        r_rel,
        "release replay"
    );

    // an earlier write's receipt still names its own records after later ones
    assert!(r_apply["seq_last"].as_u64() < r_cm["seq_first"].as_u64());
    assert_ne!(r_apply["record_hash"], r_cm["record_hash"]);
}
