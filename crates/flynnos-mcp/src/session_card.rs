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
/// UTC day number and the lines in that day's file. Only a session bound to
/// a work order gets it: any other write's receipt, and so the ledger head,
/// stays as it was.
fn read_position<S: disc::Store>(core: &Core<S>, actor: &Actor, who: Principal) -> Principal {
    let at = core.sextant.as_ref().and_then(|sx| {
        let s = sx.session(&actor.session)?;
        (s.agent == actor.agent && s.work.is_some())
            .then(|| sx.read_position())
            .flatten()
    });
    match at {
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

    /// The `rl` on the receipt a real `capture` commits, once the session is
    /// bound to a work order, and none before.
    #[test]
    fn ft1913_a_writes_receipt_says_where_the_read_log_stood() {
        let zone = flynnos_platform::HomeZone::default();
        let start = 1_796_472_000_000;
        let clock = Arc::new(ManualClock::new(start));
        let tron = flynnos_tron::Tron::boot(
            disc_store_file::MemStore::new(),
            crate::default_plugins(&zone).unwrap(),
            flynnos_tron::TronConfig::default(),
            clock.clone(),
            Arc::new(CounterRng::default()),
        )
        .unwrap();
        let sx = Arc::new(
            flynnos_sextant::Sextant::open(
                Box::new(flynnos_sextant::MemOpStore::new(clock.clone())),
                clock.clone(),
                Arc::new(CounterRng::default()),
                flynnos_sextant::SextantConfig::default(),
            )
            .unwrap(),
        );
        let core = Core::new(
            Arc::new(tron),
            crate::Config {
                read_only: false,
                human: false,
                default_actor: None,
                time_zone: zone,
            },
        )
        .with_sextant(sx.clone());
        let who = crate::Ident {
            actor: Some(Actor {
                agent: "desk-a".into(),
                session: "desk-a-conn".into(),
            }),
            door: crate::core::Door::Local,
            scopes: None,
        };
        let call = |name: &str, args: Value| {
            let r = core.call(name, args.as_object().cloned(), &who);
            let body = r.structured_content.unwrap_or(Value::Null);
            assert_ne!(r.is_error, Some(true), "{name}: {body}");
            body
        };
        let session = call("brief", json!({}))["session"].clone();
        let handle = session.as_str().unwrap().to_owned();
        let capture = |key: &str| {
            let before = sx.read_position().unwrap();
            call(
                "apply",
                json!({"ops":[{"op":"capture","subject":"Shed light"}],
                       "idempotency_key":key, "session":session}),
            );
            let after = sx.read_position().unwrap();
            let rl = core.store.read(|v, _| {
                let j = v.journal.values().next_back().unwrap();
                j.blob["rl"].clone()
            });
            (before, rl, after)
        };
        let (_, rl, _) = capture("key-rl-0000");
        assert!(rl.is_null(), "no work order, no rl: {rl}");
        assert!(sx.bind(&handle, Some(1), None, None));
        let day = start / DAY_MS;
        for (key, day) in [("key-rl-0001", day), ("key-rl-0002", day + 1)] {
            let (before, rl, after) = capture(key);
            assert_eq!(rl["d"].as_i64(), Some(day), "{rl}");
            let n = rl["n"].as_u64().unwrap_or_else(|| panic!("{rl}"));
            assert!(
                before.1 <= n && n <= after.1 && n > 0,
                "{before:?} {n} {after:?}"
            );
            // from noon past midnight, the session still alive
            clock.advance(13 * 3_600_000);
        }
    }
}
