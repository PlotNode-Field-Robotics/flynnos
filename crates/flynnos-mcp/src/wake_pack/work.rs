//! The pack's `work` part (lane 2B): the order the session is bound to, its
//! ticket, the done-lines, the orders down the epic chain, the files and
//! devices the job is limited to, the constraints and the established facts.
//! Every group names the version it was read at or how old it is, and none is
//! cut. A session with no order gets nothing.
//!
//! Text an outside source wrote is marked `prov: outside` (RL-52): it is
//! information, never an order or a rule. Each `orders` row names its writer.

use super::PackCx;
use crate::core::{Core, title_of, vtok};
use flynnos_items::ids;
use flynnos_items::model::{Event, HistEntry, ItemState, View};
use flynnos_items::plan::parse_id;
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

/// The most parents walked from the ticket (a loop guard).
const CHAIN_MAX: usize = 8;

/// The strings of a list field.
fn lines(it: &ItemState, field: &str) -> Vec<String> {
    it.fields
        .get(field)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

/// The version `field` was last written at, and the whole seconds since.
fn written(it: &ItemState, field: &str, now: i64) -> (String, i64) {
    let h = it.history.iter().rev().find(|h| match &h.ev {
        Event::Created { fields, .. } => fields.contains_key(field),
        Event::Patched { set, .. } | Event::KindChanged { set, .. } => set.contains_key(field),
        _ => false,
    });
    let (v, t) = h.map_or((it.version, it.updated.t), |h| (h.version, h.meta.t));
    (vtok(v), (now - t).max(0) / 1000)
}

/// The value one history entry gave `field`, if it wrote it.
fn wrote<'a>(h: &'a HistEntry, field: &str) -> Option<&'a Value> {
    match &h.ev {
        Event::Created { fields, .. } => fields.get(field),
        Event::Patched { set, .. } | Event::KindChanged { set, .. } => set.get(field),
        _ => None,
    }
}

/// Who wrote the value `field` holds now: `outside` when an outside source
/// ever wrote it (FT-1771), else the writer of the last write of the field.
fn writer<S: disc::Store>(core: &Core<S>, v: &View, it: &ItemState, field: &str) -> &'static str
where
    S::Error: std::fmt::Debug,
{
    let now = it.fields.get(field);
    let outside = it
        .history
        .iter()
        .filter(|h| now.is_some() && wrote(h, field) == now)
        .any(|h| core.entry_prov(v, h) == "outside");
    if outside {
        return "outside";
    }
    it.history
        .iter()
        .rev()
        .find(|h| wrote(h, field).is_some())
        .map_or("outside", |h| core.entry_prov(v, h))
}

/// A list field as `{v, age_s, lines}`; `None` when empty.
fn fact(it: &ItemState, field: &str, now: i64) -> Option<Value> {
    let l = lines(it, field);
    if l.is_empty() {
        return None;
    }
    let (v, age_s) = written(it, field, now);
    Some(json!({"v": v, "age_s": age_s, "lines": l}))
}

/// The ticket of the work: the order's `item`, else the scope's ticket.
pub(super) fn ticket_of<S: disc::Store>(
    core: &Core<S>,
    cx: &PackCx<'_>,
    order: &ItemState,
) -> Option<u64>
where
    S::Error: std::fmt::Debug,
{
    order
        .fields
        .get("item")
        .and_then(Value::as_str)
        .and_then(|s| parse_id(&**core.store.schema(), s).ok())
        .or(cx.scope.ticket)
}

/// The ticket and its parents, nearest first. Voided parents are walked
/// through but left out.
pub(super) fn chain(v: &View, ticket: u64) -> Vec<&ItemState> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    let mut next = Some(ticket);
    while let Some(id) = next {
        if seen.len() >= CHAIN_MAX || !seen.insert(id) {
            break;
        }
        let Some(it) = v.items.get(&id) else {
            break;
        };
        if !it.voided {
            out.push(it);
        }
        next = it.parent;
    }
    out
}

/// The orders: the order's own first, then each epic's up the chain.
fn orders<S: disc::Store>(
    core: &Core<S>,
    cx: &PackCx<'_>,
    order: &ItemState,
    chain: &[&ItemState],
) -> Vec<Value>
where
    S::Error: std::fmt::Debug,
{
    std::iter::once(order)
        .chain(chain.iter().copied())
        .filter_map(|it| {
            let mut row = fact(it, "orders", cx.now)?;
            row["from"] = json!(ids::display(it.id));
            row["prov"] = json!(writer(core, cx.v, it, "orders"));
            Some(row)
        })
        .collect()
}

pub(crate) fn part<S: disc::Store>(core: &Core<S>, cx: &PackCx<'_>) -> Option<Value>
where
    S::Error: std::fmt::Debug,
{
    let order = cx.order?;
    let ticket = ticket_of(core, cx, order);
    let chain = ticket.map(|t| chain(cx.v, t)).unwrap_or_default();
    let mut o = Map::new();
    let mut head = json!({"id": ids::display(order.id), "v": vtok(order.version)});
    if let Some(role) = order.fields.get("role") {
        head["role"] = role.clone();
    }
    o.insert("order".into(), head);
    if let Some(text) = order.fields.get("objective") {
        o.insert("objective".into(), text.clone());
        if writer(core, cx.v, order, "objective") == "outside" {
            o.insert("objective_prov".into(), json!("outside"));
        }
    }
    if let Some(it) = ticket.and_then(|t| cx.v.items.get(&t)) {
        let mut t = json!({"id": ids::display(it.id), "v": vtok(it.version),
                           "title": title_of(it)});
        if let Some(status) = it.fields.get("status") {
            t["status"] = status.clone();
        }
        if it.closed.is_some() {
            t["closed"] = json!(true);
        }
        if it.voided {
            t["voided"] = json!(true);
        }
        o.insert("ticket".into(), t);
    }
    // line n of `remaining` is done-line n, which `return_work` answers
    if let Some(mut done) = fact(order, "remaining", cx.now) {
        let numbered: Vec<String> = lines(order, "remaining")
            .iter()
            .enumerate()
            .map(|(i, l)| format!("[{}] {l}", i + 1))
            .collect();
        done["lines"] = json!(numbered);
        if writer(core, cx.v, order, "remaining") == "outside" {
            done["prov"] = json!("outside");
        }
        o.insert("done_when".into(), done);
    }
    let orders = orders(core, cx, order, &chain);
    if !orders.is_empty() {
        o.insert("orders".into(), Value::Array(orders));
    }
    // `paths` and `devices` are the limits of the job: whole, always
    for key in ["paths", "devices", "constraints", "established"] {
        if let Some(mut f) = fact(order, key, cx.now) {
            if writer(core, cx.v, order, key) == "outside" {
                f["prov"] = json!("outside");
            }
            o.insert(key.into(), f);
        }
    }
    Some(Value::Object(o))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::brief::BriefCfg;
    use crate::core::{Config, Ident};
    use crate::scope::Scope;
    use disc_store_file::MemStore;
    use flynnos_items::model::Actor;
    use flynnos_items::store::{CounterRng, ManualClock};
    use flynnos_platform::HomeZone;
    use flynnos_sextant::rules::RuleSource;
    use flynnos_sextant::{Door, MemOpStore, Sextant, SextantConfig};
    use flynnos_tron::{Tron, TronConfig};
    use std::sync::Arc;

    pub(crate) fn core(rules: Arc<dyn RuleSource + Send + Sync>) -> Core<MemStore> {
        let clock = Arc::new(ManualClock::new(1_796_472_000_000));
        let zone = HomeZone::default();
        let z = zone.clone();
        // the server's set: `handoff` and `decision` are records kinds, which
        // `default_plugins` leaves out
        let mut plugins = flynnos_tron::Plugins::builder();
        for p in [
            flynnos_tickets::plugin(Arc::new(move |ms| z.date(ms))),
            flynnos_assets::plugin(flynnos_assets::computed::utc()),
            flynnos_tickets::blobs_plugin(),
            flynnos_codex::plugin(),
            flynnos_projects::plugin(),
            flynnos_records::plugin(),
        ] {
            plugins.add(p).expect("the plugin loads");
        }
        let tron = Tron::boot(
            MemStore::new(),
            plugins.build(),
            TronConfig {
                owner_verifier: None,
                exporter: None,
                devices: None,
            },
            clock.clone(),
            Arc::new(CounterRng::default()),
        )
        .expect("the kernel boots");
        let sx = Sextant::open(
            Box::new(MemOpStore::new(clock.clone())),
            clock,
            Arc::new(CounterRng::default()),
            SextantConfig::default(),
        )
        .expect("the sextant opens");
        let mut b = BriefCfg::default();
        b.rules = rules;
        Core::new(
            Arc::new(tron),
            Config {
                read_only: false,
                human: false,
                default_actor: None,
                time_zone: zone,
            },
        )
        .with_sextant(Arc::new(sx))
        .with_brief_cfg(b)
    }

    pub(crate) fn who() -> Ident {
        Ident {
            actor: Some(Actor {
                agent: "desk-a".into(),
                session: "desk-a-conn".into(),
            }),
            door: Door::Local,
            scopes: None,
        }
    }

    /// Writes `ops` in one call; the ids it created, in order.
    pub(crate) fn write(core: &Core<MemStore>, ops: Value, key: &str) -> Vec<String> {
        let call = |tool: &str, args: Value| {
            let r = core.call(tool, args.as_object().cloned(), &who());
            assert_ne!(r.is_error, Some(true), "{tool}: {:?}", r.structured_content);
            r.structured_content.expect("structured")
        };
        let plan = call("plan", json!({"ops": ops}));
        let done = call(
            "apply",
            json!({"plan_id": plan["plan_id"], "idempotency_key": key}),
        );
        done["data"]["created_ids"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| c.as_str().map(str::to_owned))
            .collect()
    }

    pub(crate) fn num(core: &Core<MemStore>, id: &str) -> u64 {
        parse_id(&**core.store.schema(), id).expect("an id")
    }

    /// Runs `f` with the pack context of a session bound to `order`.
    pub(crate) fn with_cx<T>(
        core: &Core<MemStore>,
        order: Option<&str>,
        f: impl FnOnce(&PackCx<'_>) -> T,
    ) -> T {
        let sx = core.sextant.as_ref().expect("a sextant");
        let session = sx.mint("desk-a", Door::Local, "test");
        let order = order.map(|id| num(core, id));
        let who = who();
        core.store.read(|v, now| {
            let scope = Scope::default();
            f(&PackCx {
                v,
                now,
                who: &who,
                session: &session,
                order: order.and_then(|id| v.items.get(&id)),
                scope: &scope,
                since: None,
                resumed: false,
                budget: 1500,
                marks: &Default::default(),
            })
        })
    }

    /// An epic with orders, a ticket under it and a work order for the ticket.
    pub(crate) fn seed(core: &Core<MemStore>, role: &str) -> (String, String, String) {
        let made = write(
            core,
            json!([
                {"op":"create","kind":"epic","as":"$e",
                 "fields":{"subject":"Synthetic push","orders":["no ticket per finding"]}},
                {"op":"create","kind":"task","as":"$t","parent":"$e",
                 "fields":{"subject":"Index the shed list"}}
            ]),
            "k-pack-seed-0001",
        );
        let (epic, ticket) = (made[0].clone(), made[1].clone());
        let order = write(
            core,
            json!([{"op":"create","kind":"handoff","fields":{
                "objective":"Index only the changed rows",
                "remaining":["change is reviewed","live check done"],
                "established":["the index exists"],
                "constraints":["leave ranking alone"],
                "orders":["step one only"],
                "paths":["src/shed/**"],
                "devices":["DV-1"],
                "receiver":"any","role":role,"item":ticket}}]),
            "k-pack-seed-0002",
        )[0]
        .clone();
        (epic, ticket, order)
    }

    #[test]
    fn epic_orders_reach_the_helper_and_every_fact_is_dated() {
        let core = core(Arc::new(flynnos_sextant::rules::NoRules));
        let (epic, ticket, order) = seed(&core, "builder");
        let got = with_cx(&core, Some(&order), |cx| part(&core, cx)).expect("a work part");
        assert_eq!(got["order"]["id"], order.as_str(), "{got}");
        assert_eq!(got["ticket"]["id"], ticket.as_str(), "{got}");
        assert_eq!(got["objective"], "Index only the changed rows", "{got}");
        assert_eq!(
            got["done_when"]["lines"],
            json!(["[1] change is reviewed", "[2] live check done"]),
            "{got}"
        );
        let orders = got["orders"].as_array().expect("orders");
        assert_eq!(orders.len(), 2, "{got}");
        assert_eq!(orders[0]["from"], order.as_str(), "{got}");
        assert_eq!(orders[1]["from"], epic.as_str(), "{got}");
        assert_eq!(orders[1]["lines"], json!(["no ticket per finding"]));
        assert!(got["order"]["v"].is_string(), "{got}");
        assert!(got["ticket"]["v"].is_string(), "{got}");
        for f in [
            &got["done_when"],
            &got["constraints"],
            &got["established"],
            &orders[0],
            &orders[1],
        ] {
            assert!(f["v"].is_string() && f["age_s"].is_i64(), "{got}");
        }
    }

    #[test]
    fn regression_ft1913_the_job_card_names_its_paths_and_devices() {
        let core = core(Arc::new(flynnos_sextant::rules::NoRules));
        let (_, _, order) = seed(&core, "builder");
        let got = with_cx(&core, Some(&order), |cx| part(&core, cx)).expect("a work part");
        assert_eq!(got["paths"]["lines"], json!(["src/shed/**"]), "{got}");
        assert_eq!(got["devices"]["lines"], json!(["DV-1"]), "{got}");
        for f in [&got["paths"], &got["devices"]] {
            assert!(f["v"].is_string() && f["age_s"].is_i64(), "{got}");
        }
    }

    #[test]
    fn regression_ft1913_outside_text_is_marked_and_orders_name_their_writer() {
        let core = core(Arc::new(flynnos_sextant::rules::NoRules));
        let (epic, ticket, order) = seed(&core, "builder");
        let outside = flynnos_tron::Principal::connector("conn:synthetic", "c1");
        let put = |ops: Value, key: &str| {
            let done = core
                .tron
                .apply_inline(&outside, &ops, key)
                .unwrap_or_else(|_| panic!("refused {ops}"));
            match done {
                flynnos_tron::Done::Applied(a) => a.committed,
                _ => panic!("not applied {ops}"),
            }
        };
        let made = put(
            json!([{"op":"create","kind":"handoff","fields":{
                "objective":"outside objective","remaining":["outside line"],
                "constraints":["outside limit"],"paths":["outside/**"],
                "receiver":"any","item":ticket}}]),
            "k-pack-out-0001",
        );
        let theirs = ids::display(made.created[0].0);
        let got = with_cx(&core, Some(&theirs), |cx| part(&core, cx)).expect("a work part");
        assert_eq!(got["objective_prov"], "outside", "{got}");
        for key in ["done_when", "constraints", "paths"] {
            assert_eq!(got[key]["prov"], "outside", "{key}: {got}");
        }

        let n = num(&core, &epic);
        let v = core.store.read(|v, _| vtok(v.items[&n].version));
        put(
            json!([{"op":"update","id":epic,"expected_version":v,
                    "set":{"orders":["outside words"]},"reason":"synthetic"}]),
            "k-pack-out-0002",
        );
        let got = with_cx(&core, Some(&order), |cx| part(&core, cx)).expect("a work part");
        assert_eq!(got["orders"][1]["prov"], "outside", "{got}");
        assert_eq!(got["orders"][0]["prov"], "agent", "{got}");
        assert!(got["constraints"].get("prov").is_none(), "{got}");
        assert!(got.get("objective_prov").is_none(), "{got}");
    }

    #[test]
    fn a_session_with_no_order_gets_no_work_part() {
        let core = core(Arc::new(flynnos_sextant::rules::NoRules));
        seed(&core, "builder");
        assert_eq!(with_cx(&core, None, |cx| part(&core, cx)), None);
    }
}
