//! What a receipt says about its session (lane 1C): `card`, `w` and
//! `model_src`. Not built yet.

use crate::core::Core;
use flynnos_items::model::Actor;
use flynnos_tron::Principal;
use serde_json::json;

/// Every principal the tool core writes as goes through here.
pub(crate) fn dress<S: disc::Store>(core: &Core<S>, actor: &Actor, who: Principal) -> Principal {
    read_position(core, actor, who)
}

/// Lane 8C: `rl`, where the read log stood at this write, as `{d, n}`: the
/// UTC day number and the lines in that day's file. Every write gets it,
/// bound to a work order or not. A server without sessions keeps no read log
/// and adds nothing.
fn read_position<S: disc::Store>(core: &Core<S>, _actor: &Actor, who: Principal) -> Principal {
    match core.sextant.as_ref().and_then(|s| s.read_position()) {
        Some((d, n)) => who.with_server("rl", json!({"d": d, "n": n})),
        None => who,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flynnos_items::store::{CounterRng, ManualClock};
    use serde_json::Value;
    use std::sync::Arc;

    const DAY_MS: i64 = 24 * 3_600_000;

    const START: i64 = 1_796_472_000_000;

    /// A tron, a read log and the clock they share; `core` builds a server
    /// over them, and again for a restart.
    struct World {
        clock: Arc<ManualClock>,
        tron: Arc<flynnos_tron::Tron<disc_store_file::MemStore>>,
        ops: flynnos_sextant::MemOpStore,
    }

    impl World {
        fn new() -> World {
            let zone = flynnos_platform::HomeZone::default();
            let clock = Arc::new(ManualClock::new(START));
            let tron = flynnos_tron::Tron::boot(
                disc_store_file::MemStore::new(),
                crate::default_plugins(&zone).unwrap(),
                flynnos_tron::TronConfig::default(),
                clock.clone(),
                Arc::new(CounterRng::default()),
            )
            .unwrap();
            World {
                ops: flynnos_sextant::MemOpStore::new(clock.clone()),
                clock,
                tron: Arc::new(tron),
            }
        }

        fn core(
            &self,
        ) -> (
            Core<disc_store_file::MemStore>,
            Arc<flynnos_sextant::Sextant>,
        ) {
            let sx = Arc::new(
                flynnos_sextant::Sextant::open(
                    Box::new(self.ops.clone()),
                    self.clock.clone(),
                    Arc::new(CounterRng::default()),
                    flynnos_sextant::SextantConfig::default(),
                )
                .unwrap(),
            );
            let core = Core::new(
                self.tron.clone(),
                crate::Config {
                    read_only: false,
                    human: false,
                    default_actor: None,
                    time_zone: flynnos_platform::HomeZone::default(),
                },
            )
            .with_sextant(sx.clone());
            (core, sx)
        }
    }

    fn call(core: &Core<disc_store_file::MemStore>, name: &str, args: Value) -> Value {
        let who = crate::Ident {
            actor: Some(Actor {
                agent: "desk-a".into(),
                session: "desk-a-conn".into(),
            }),
            door: crate::core::Door::Local,
            scopes: None,
        };
        let r = core.call(name, args.as_object().cloned(), &who);
        let body = r.structured_content.unwrap_or(Value::Null);
        assert_ne!(r.is_error, Some(true), "{name}: {body}");
        body
    }

    fn capture(core: &Core<disc_store_file::MemStore>, session: &Value, key: &str) -> Value {
        call(
            core,
            "apply",
            json!({"ops":[{"op":"capture","subject":"Shed light"}],
                   "idempotency_key":key, "session":session}),
        )
    }

    /// The `rl` of the newest receipt, and how many receipts there are.
    fn newest(core: &Core<disc_store_file::MemStore>) -> (Value, usize) {
        core.store.read(|v, _| {
            let j = v.journal.values().next_back().unwrap();
            (j.blob["rl"].clone(), v.journal.len())
        })
    }

    /// The `rl` on the receipt a real `capture` commits, for a session with no
    /// work order.
    #[test]
    fn ft1913_a_writes_receipt_says_where_the_read_log_stood() {
        let w = World::new();
        let (core, sx) = w.core();
        let session = call(&core, "brief", json!({}))["session"].clone();
        let day = START / DAY_MS;
        for (key, day) in [("key-rl-0001", day), ("key-rl-0002", day + 1)] {
            let before = sx.read_position().unwrap();
            capture(&core, &session, key);
            let after = sx.read_position().unwrap();
            let rl = newest(&core).0;
            assert_eq!(rl["d"].as_i64(), Some(day), "{rl}");
            let n = rl["n"].as_u64().unwrap_or_else(|| panic!("{rl}"));
            assert!(
                before.1 <= n && n <= after.1 && n > 0,
                "{before:?} {n} {after:?}"
            );
            // from noon past midnight, the session still alive
            w.clock.advance(13 * 3_600_000);
        }
    }

    /// `rl` is not part of the request, so the same key replays after a
    /// restart although the log has moved on.
    #[test]
    fn ft1913_a_retry_across_a_restart_gets_the_first_receipt() {
        let w = World::new();
        let (core, _) = w.core();
        let session = call(&core, "brief", json!({}))["session"].clone();
        let first = capture(&core, &session, "key-rl-retry");
        let was = newest(&core);
        drop(core);

        let (core, _) = w.core();
        call(&core, "brief", json!({"session":session}));
        let again = capture(&core, &session, "key-rl-retry");
        assert_eq!(again["mws"]["replayed"], true, "{again}");
        // a replay's `ledger` block never has `head`; the receipt block is
        // the one that comes back whole (tests/it/receipts.rs)
        assert_eq!(again["data"]["receipt"], first["data"]["receipt"]);
        for k in ["receipt", "first_seq", "records"] {
            assert_eq!(
                again["data"]["ledger"][k], first["data"]["ledger"][k],
                "{k}"
            );
        }
        assert_eq!(newest(&core), was);
    }
}
