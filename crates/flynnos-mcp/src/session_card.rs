//! What a receipt says about its session (lane 1C). A session bound to a
//! work order stamps `w` (the order) on every write, and `card` (who it is,
//! under which order, with which model and rules) until one of its writes is
//! committed. A session with no order stamps nothing.
//!
//! [`dress`] takes no store lock: its callers may hold it, and it is not
//! re-entrant. What the card needs from the order is read by [`note_order`]
//! when the call is opened.

use crate::core::{Core, id_str};
use flynnos_items::model::{Actor, View};
use flynnos_items::plan::parse_id;
use flynnos_sextant::Session;
use flynnos_tron::Principal;
use rmcp::model::CallToolResult;
use serde_json::{Map, Value, json};
use std::cell::RefCell;

/// The longest objective a `@sessions` row shows, in characters.
const OBJECTIVE: usize = 120;

/// What the card takes from the work order.
#[derive(Default)]
struct OrderFacts {
    session: String,
    work: u64,
    model: Option<String>,
    parent: Option<String>,
}

thread_local! {
    /// The order of the call this thread is serving, until it is carded. A
    /// call runs on one thread from [`note_order`] to its writes.
    static ORDER: RefCell<OrderFacts> = RefCell::new(OrderFacts::default());
}

fn label(work: u64) -> String {
    format!("{}-{work}", flynnos_records::kinds::CHECKPOINT_PREFIX)
}

/// The handoff record of the order a session is bound to, as a text field
/// reader; `None` when there is no such record.
fn order_fields<'v, S: disc::Store>(
    core: &Core<S>,
    v: &'v View,
    work: u64,
) -> Option<impl Fn(&str) -> Option<&'v str>>
where
    S::Error: std::fmt::Debug,
{
    let id = parse_id(&**core.store.schema(), &label(work)).ok()?;
    let it = v
        .items
        .get(&id)
        .filter(|it| it.kind == "handoff" && !it.voided)?;
    Some(move |k: &str| it.fields.get(k).and_then(Value::as_str))
}

/// When a call is opened for session `s`, with no store lock held: keep what
/// its card needs from its order.
pub(crate) fn note_order<S: disc::Store>(core: &Core<S>, s: &Session)
where
    S::Error: std::fmt::Debug,
{
    let facts = match s.work {
        Some(work) if !s.carded => core.store.read(|v, _| {
            let f = order_fields(core, v, work);
            let get = |k: &str| f.as_ref().and_then(|f| f(k)).map(str::to_owned);
            OrderFacts {
                session: s.id.clone(),
                work,
                model: get("model"),
                parent: get("parent"),
            }
        }),
        _ => OrderFacts::default(),
    };
    ORDER.with(|o| *o.borrow_mut() = facts);
}

/// `card`: absent facts are left out. A model the session named is `claimed`,
/// or `assigned` when the order assigned the same one; with none named, the
/// order's model is carried as `assigned`.
fn card(s: &Session, work: u64) -> Value {
    let (assigned, parent) = ORDER.with(|o| {
        let o = o.borrow();
        if o.session == s.id && o.work == work {
            (o.model.clone(), o.parent.clone())
        } else {
            (None, None)
        }
    });
    let model = match (&s.model, &assigned) {
        (Some(c), Some(a)) if c == a => Some((c, "assigned")),
        (Some(c), _) => Some((c, "claimed")),
        (None, Some(a)) => Some((a, "assigned")),
        (None, None) => None,
    };
    let mut card = json!({"s": s.id, "w": label(work)});
    let parent = s.parent.clone().or(parent);
    for (k, x) in [
        ("parent", parent.as_ref()),
        ("model", model.map(|(m, _)| m)),
        ("rules_v", s.rules_v.as_ref()),
        ("wake_v", s.wake.as_ref()),
        ("brief", s.brief_hash.as_ref()),
    ] {
        if let Some(x) = x {
            card[k] = json!(x);
        }
    }
    if let Some((_, src)) = model {
        card["model_src"] = json!(src);
    }
    card
}

fn bound<S: disc::Store>(core: &Core<S>, actor: &Actor, who: Principal) -> Principal {
    let session = core
        .sextant
        .as_ref()
        .and_then(|sx| sx.session(&actor.session))
        .filter(|s| s.agent == actor.agent);
    let Some((s, work)) = session.and_then(|s| s.work.map(|w| (s, w))) else {
        return who;
    };
    let who = who.with_server("w", json!(label(work)));
    if s.carded {
        who
    } else {
        who.with_server("card", card(&s, work))
    }
}

/// Every principal the tool core writes as goes through here.
pub(crate) fn dress<S: disc::Store>(core: &Core<S>, actor: &Actor, who: Principal) -> Principal {
    bound(core, actor, read_position(core, actor, who))
}

/// After a write call of `session` answered: once it committed something,
/// its card is on a receipt. A refused call, a replay or a call that changed
/// nothing leaves the card for the next write.
pub(crate) fn committed<S: disc::Store>(core: &Core<S>, session: &str, r: &CallToolResult) {
    let Some(sx) = core.sextant.as_ref() else {
        return;
    };
    let mws = r.structured_content.as_ref().map(|c| &c["mws"]);
    let wrote_nothing = mws.is_some_and(|m| m["replayed"] == true || m["outcome"] == "no_change");
    if r.is_error != Some(true)
        && !wrote_nothing
        && sx.session(session).is_some_and(|s| s.work.is_some())
    {
        sx.mark_carded(session);
    }
}

/// Add to a `@sessions` row what the session does: its order's ticket, role
/// and objective, the models when one is assigned, and what it holds. A
/// session with no order and no claim keeps its row as it was.
pub(crate) fn describe<S: disc::Store>(
    core: &Core<S>,
    v: &View,
    now: i64,
    s: &Session,
    row: &mut Value,
) where
    S::Error: std::fmt::Debug,
{
    let Some(row) = row.as_object_mut() else {
        return;
    };
    let holds: Vec<String> = crate::overview::live_claims(v, now)
        .into_iter()
        .filter(|(c, _)| c.holder.agent == s.agent && c.holder.session == s.id)
        .flat_map(|(_, items)| items)
        .map(|i| id_str(core, v, i))
        .collect();
    if !holds.is_empty() {
        row.insert("holds".into(), json!(holds));
    }
    let put = |row: &mut Map<String, Value>, k: &str, x: Option<&str>| {
        if let Some(x) = x {
            row.insert(k.into(), json!(x));
        }
    };
    put(row, "parent", s.parent.as_deref());
    let Some(work) = s.work else {
        return;
    };
    put(row, "work", Some(&label(work)));
    let Some(f) = order_fields(core, v, work) else {
        return;
    };
    put(row, "ticket", f("item"));
    put(row, "role", f("role"));
    put(row, "order_state", Some(f("state").unwrap_or("open")));
    put(row, "parent", s.parent.as_deref().or_else(|| f("parent")));
    let objective = f("objective").map(|o| o.chars().take(OBJECTIVE).collect::<String>());
    put(row, "objective", objective.as_deref());
    let assigned = f("model");
    put(row, "model_assigned", assigned);
    if let (Some(a), Some(c)) = (assigned, s.model.as_deref())
        && a != c
    {
        row.insert("model_mismatch".into(), json!(true));
    }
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
            (j.blob.at("rl").clone(), v.journal.len())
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
