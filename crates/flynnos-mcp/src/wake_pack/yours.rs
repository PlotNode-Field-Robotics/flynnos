//! The pack's `yours` part (lane 2C): what a resumed session wrote, holds and
//! left running, so it goes on from the ledger and not from its memory. When
//! another session worked the same order, `other_session` is its sheet: a
//! fresh session that takes an order over needs no note from the old one.

use super::PackCx;
use crate::core::Core;
use crate::session_sheet::{Caps, Of, sheet};
use flynnos_devices::plugin::Scope as Devices;
use serde_json::{Value, json};

/// Small enough for about 100 to 250 tokens; `more` names the whole sheet.
const CAPS: Caps = Caps {
    writes: 5,
    claims: 5,
    jobs: 4,
};

fn of<'a>(cx: &PackCx<'_>, sid: &'a str, agent: &'a str) -> Of<'a> {
    Of {
        sid,
        agent: Some(agent),
        now: cx.now,
        devices: cx.who.devices_grant().has(Devices::Shell),
    }
}

pub(crate) fn part<S: disc::Store>(core: &Core<S>, cx: &PackCx<'_>) -> Option<Value>
where
    S::Error: std::fmt::Debug,
{
    if !cx.resumed {
        return None;
    }
    let devices = cx.who.devices_grant().has(Devices::Shell);
    let sid = cx.session.id.as_str();
    let mut o = sheet(core, cx.v, &of(cx, sid, &cx.session.agent), CAPS);
    let whole =
        |sid: &str| json!({"tool": "get", "arguments": {"ids": [format!("@session/{sid}")]}});
    if ["writes_more", "claims_more", "jobs_more"]
        .iter()
        .any(|k| o.contains_key(*k))
    {
        o.insert("more".into(), whole(sid));
    }
    // needs lane 1C: `w` on the receipts of a session bound to an order
    let other = cx.session.work.and_then(|n| {
        let order = format!("CP-{n}");
        let mut receipts = cx.v.journal.values().rev();
        receipts.find(|r| r.blob["w"] == order.as_str() && r.meta.session != sid)
    });
    if let Some(r) = other {
        let mut theirs = sheet(core, cx.v, &of(cx, &r.meta.session, &r.meta.agent), CAPS);
        theirs.remove("plans");
        theirs.insert("session".into(), json!(r.meta.session));
        theirs.insert("more".into(), whole(&r.meta.session));
        o.insert("other_session".into(), Value::Object(theirs));
    }
    Some(Value::Object(o))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scope::Scope;
    use crate::{Config, Ident};
    use disc_store_file::MemStore;
    use flynnos_items::TestSchema;
    use flynnos_items::model::Actor;
    use flynnos_items::store::{CounterRng, ManualClock};
    use flynnos_platform::HomeZone;
    use flynnos_sextant::{Door, MemOpStore, Sextant, SextantConfig};
    use flynnos_tron::{Plugins, Tron, TronConfig};
    use std::sync::Arc;

    #[test]
    fn only_a_resumed_session_gets_the_part_and_it_lists_its_writes() {
        let clock = Arc::new(ManualClock::new(10_000_000));
        let tron = Tron::boot(
            MemStore::new(),
            Plugins::schema_only(Arc::new(TestSchema::default())),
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
                time_zone: HomeZone::default(),
            },
        )
        .with_sextant(sx.clone());
        let who = Ident {
            actor: Some(Actor {
                agent: "a".into(),
                session: "a-conn".into(),
            }),
            door: Door::Local,
            scopes: None,
        };
        let call = |name: &str, args: Value| {
            let r = core.call(name, args.as_object().cloned(), &who);
            assert_ne!(r.is_error, Some(true), "{:?}", r.structured_content);
            r.structured_content.unwrap_or(Value::Null)
        };
        let sid = call("brief", json!({}))["session"]
            .as_str()
            .expect("a session")
            .to_owned();
        let plan = call(
            "plan",
            json!({"session": sid, "ops": [{"op": "create", "kind": "task",
                "fields": {"title": "a synthetic task"}}]}),
        );
        call(
            "apply",
            json!({"session": sid, "plan_id": plan["plan_id"], "idempotency_key": "k-yours-0001"}),
        );
        let session = sx.session(&sid).expect("kept");
        let part_of = |resumed: bool| {
            core.store.read(|v, now| {
                let scope = Scope::default();
                let cx = PackCx {
                    v,
                    now,
                    who: &who,
                    session: &session,
                    order: None,
                    scope: &scope,
                    since: None,
                    resumed,
                    budget: 1500,
                };
                part(&core, &cx)
            })
        };
        assert_eq!(part_of(false), None);
        let got = part_of(true).expect("a resumed session has the part");
        assert_eq!(got["writes"][0]["op"], "apply", "{got}");
        assert_eq!(got["writes"][0]["ids"][0], "FT-1", "{got}");
        assert_eq!(got["writes"][0]["plan"], plan["plan_id"], "{got}");
        assert!(got.get("other_session").is_none(), "{got}");
    }
}
