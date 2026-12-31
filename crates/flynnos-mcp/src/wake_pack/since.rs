//! The pack's `since` part (lane 2D): what others changed inside the
//! session's scope since its last look, one row an item; everything outside
//! the scope is one count. A safety rule is inside every scope. Rows carry ids,
//! versions, ages and field names, never text.
//!
//! Runs inside `store.read`: it reads `cx.v` only.

use super::PackCx;
use crate::core::{Core, first_unseen, marker_text, vtok};
use crate::scope::paths_overlap;
use flynnos_items::ids;
use flynnos_items::model::{Event, ItemState, Meta};
use flynnos_sextant::RClass;
use flynnos_sextant::retract::{classify, material_changes};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// Rows that are not safety rules; the rest are a count.
const ROWS: usize = 10;

/// Whether this is a rule of safety strength: in every scope, never cut.
pub(super) fn safety_rule(it: &ItemState) -> bool {
    it.kind == "rule" && classify(it) == RClass::Safety
}

/// Who wrote: the session, else the agent.
pub(super) fn who_of(m: &Meta) -> String {
    let by = if m.session.is_empty() {
        &m.agent
    } else {
        &m.session
    };
    by.clone()
}

/// Whole seconds from `t` to `now`.
pub(super) fn age(now: i64, t: i64) -> i64 {
    (now - t).max(0) / 1000
}

/// The names of what one history entry changed.
fn labels(ev: &Event) -> Vec<String> {
    if let Some(l) = material_changes(ev) {
        return l;
    }
    match ev {
        Event::Created { .. } => vec!["created".into()],
        Event::Patched { set, unset, .. } => set.keys().chain(unset).cloned().collect(),
        Event::Tagged { .. } => vec!["tags".into()],
        Event::LinkAdded { .. } | Event::LinkRemoved { .. } => vec!["link".into()],
        _ => Vec::new(),
    }
}

/// What others did to one item of the scope.
#[derive(Default)]
struct Row {
    newest: u64,
    t: i64,
    by: BTreeSet<String>,
    changed: BTreeSet<String>,
    comments: Vec<String>,
    claims: Vec<Value>,
}

impl Row {
    fn saw(&mut self, seq: u64, t: i64, by: String) {
        if seq >= self.newest {
            self.newest = seq;
            self.t = t;
        }
        self.by.insert(by);
    }
}

pub(crate) fn part<S: disc::Store>(_core: &Core<S>, cx: &PackCx<'_>) -> Option<Value>
where
    S::Error: std::fmt::Debug,
{
    let marker = cx.since?;
    let lo = first_unseen(marker);
    let sid = cx.session.id.as_str();
    let new = |seq: u64, m: &Meta| seq >= lo && m.session != sid;
    let mut inside: BTreeSet<u64> = cx.scope.items.clone();
    inside.extend(cx.scope.work);
    inside.extend(cx.scope.ticket);

    let mut rows: BTreeMap<u64, Row> = BTreeMap::new();
    let mut outside = 0usize;
    for (id, it) in &cx.v.items {
        let held = inside.contains(id) || safety_rule(it);
        // history is in seq order: stop at the first entry already seen
        for h in it.history.iter().rev().take_while(|h| h.seq >= lo) {
            if !new(h.seq, &h.meta) {
                continue;
            }
            if held {
                let row = rows.entry(*id).or_default();
                row.saw(h.seq, h.meta.t, who_of(&h.meta));
                row.changed.extend(labels(&h.ev));
            } else {
                outside += 1;
            }
        }
        for c in cx.v.comments.get(id).into_iter().flatten() {
            if !new(c.seq, &c.meta) {
                continue;
            }
            if held {
                let row = rows.entry(*id).or_default();
                row.saw(c.seq, c.meta.t, who_of(&c.meta));
                row.comments.push(format!("cm-{}", c.no));
            } else {
                outside += 1;
            }
        }
    }

    // claims others took or gave back on the scope's items or files
    for c in cx.v.claims.values() {
        let taken = c.seq >= lo && c.holder.session != sid;
        let given = c.ended.as_ref().filter(|e| new(e.seq, &e.meta));
        if !taken && given.is_none() {
            continue;
        }
        let paths: Vec<String> =
            cx.v.journal
                .get(&c.rc)
                .and_then(|j| j.blob.get("paths"))
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect();
        let shared = paths_overlap(&paths, &cx.scope.paths);
        let mut on: Vec<u64> = c
            .items
            .keys()
            .filter(|i| inside.contains(i))
            .copied()
            .collect();
        if on.is_empty() && !shared.is_empty() {
            on.extend(c.items.keys().next().copied());
        }
        let claim = |what: &str| {
            let mut o = json!({"id": format!("cl-{}", c.no), "what": what});
            if !shared.is_empty() {
                let files: BTreeSet<&str> = shared.iter().map(|(a, _)| a.as_str()).collect();
                o["paths"] = json!(files);
            }
            o
        };
        for id in on {
            let row = rows.entry(id).or_default();
            if let Some(e) = given {
                row.saw(e.seq, e.meta.t, who_of(&e.meta));
                row.claims.push(claim("released"));
            } else {
                row.saw(c.seq, c.acquired_ms, c.holder.session.clone());
                row.claims.push(claim("claimed"));
            }
        }
    }

    if rows.is_empty() && outside == 0 {
        return None;
    }
    let mut sorted: Vec<(u64, bool, Row)> = rows
        .into_iter()
        .map(|(id, r)| (id, cx.v.items.get(&id).is_some_and(safety_rule), r))
        .collect();
    // safety first, then the newest
    sorted.sort_by_key(|(id, safety, r)| (!safety, std::cmp::Reverse(r.newest), *id));
    let mut shown = Vec::new();
    let (mut plain, mut more) = (0usize, 0usize);
    for (id, safety, r) in sorted {
        if !safety {
            if plain == ROWS {
                more += 1;
                continue;
            }
            plain += 1;
        }
        let mut o = Map::new();
        o.insert("id".into(), json!(ids::display(id)));
        if let Some(it) = cx.v.items.get(&id) {
            o.insert("v".into(), json!(vtok(it.version)));
        }
        o.insert("age_s".into(), json!(age(cx.now, r.t)));
        o.insert("by".into(), json!(r.by));
        if safety {
            o.insert("safety".into(), json!(true));
        }
        if !r.changed.is_empty() {
            o.insert("changed".into(), json!(r.changed));
        }
        if !r.comments.is_empty() {
            o.insert("comments".into(), json!(r.comments));
        }
        if !r.claims.is_empty() {
            o.insert("claims".into(), Value::Array(r.claims));
        }
        shown.push(Value::Object(o));
    }
    let mut out = Map::new();
    out.insert("after".into(), json!(marker_text(marker)));
    if !shown.is_empty() {
        out.insert("rows".into(), Value::Array(shown));
    }
    if more > 0 {
        out.insert("more".into(), json!(more));
    }
    if outside > 0 {
        out.insert("outside".into(), json!(outside));
    }
    Some(Value::Object(out))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::brief::BriefCfg;
    use crate::core::{Config, Ident, head_marker};
    use crate::scope::Scope;
    use disc_store_file::MemStore;
    use flynnos_items::model::Actor;
    use flynnos_items::plan::parse_id;
    use flynnos_items::store::{CounterRng, ManualClock};
    use flynnos_platform::HomeZone;
    use flynnos_sextant::{Door, MemOpStore, Session, Sextant, SextantConfig};
    use flynnos_tron::{Tron, TronConfig};
    use std::sync::Arc;

    pub(crate) fn core() -> Core<MemStore> {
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
        .with_brief_cfg(BriefCfg::default())
    }

    pub(crate) fn call(core: &Core<MemStore>, agent: &str, tool: &str, args: Value) -> Value {
        let who = Ident {
            actor: Some(Actor {
                agent: agent.into(),
                session: format!("{agent}-conn"),
            }),
            door: Door::Local,
            scopes: None,
        };
        let r = core.call(tool, args.as_object().cloned(), &who);
        assert_ne!(r.is_error, Some(true), "{tool}: {:?}", r.structured_content);
        r.structured_content.expect("structured")
    }

    /// Writes `ops` as `agent`; the ids it created, in order.
    pub(crate) fn write(core: &Core<MemStore>, agent: &str, ops: Value, key: &str) -> Vec<String> {
        let plan = call(core, agent, "plan", json!({"ops": ops}));
        let done = call(
            core,
            agent,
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

    pub(crate) fn marker(core: &Core<MemStore>) -> u64 {
        core.store.read(|v, _| head_marker(v))
    }

    pub(crate) fn session(core: &Core<MemStore>) -> Session {
        let sx = core.sextant.as_ref().expect("a sextant");
        sx.mint("desk-a", Door::Local, "test")
    }

    /// Runs `f` with the pack context of `session`, its scope holding `items`.
    pub(crate) fn with_cx<T>(
        core: &Core<MemStore>,
        session: &Session,
        items: &[&str],
        since: Option<u64>,
        f: impl FnOnce(&PackCx<'_>) -> T,
    ) -> T {
        // ids are parsed before the read: its lock is not re-entrant
        let scope = Scope {
            items: items.iter().map(|i| num(core, i)).collect(),
            ..Scope::default()
        };
        let who = Ident::default();
        core.store.read(|v, now| {
            f(&PackCx {
                v,
                now,
                who: &who,
                session,
                order: None,
                scope: &scope,
                since,
                resumed: false,
                budget: 1500,
                marks: &Default::default(),
            })
        })
    }

    fn two_tickets(core: &Core<MemStore>) -> (String, String) {
        let made = write(
            core,
            "desk-a",
            json!([
                {"op":"create","kind":"task","fields":{"subject":"Index the shed list"}},
                {"op":"create","kind":"task","fields":{"subject":"Paint the gate"}}
            ]),
            "k-since-seed-01",
        );
        (made[0].clone(), made[1].clone())
    }

    #[test]
    fn inside_the_scope_is_rows_and_outside_is_one_count() {
        let core = core();
        let (mine, other) = two_tickets(&core);
        let s = session(&core);
        let from = marker(&core);
        call(
            &core,
            "helper",
            "comment",
            json!({"id": mine, "body": "a synthetic note", "idempotency_key": "k-since-c-01"}),
        );
        call(
            &core,
            "desk-a",
            "comment",
            json!({"id": mine, "body": "my own note", "session": s.id,
                   "idempotency_key": "k-since-c-02"}),
        );
        for (n, subject) in ["Paint it green", "Paint it blue"].iter().enumerate() {
            write(
                &core,
                "helper",
                json!([{"op":"update","id":other,"expected_version":format!("v:{}", n + 1),
                        "set":{"subject":subject}}]),
                &format!("k-since-u-{n:02}"),
            );
        }
        let got = with_cx(&core, &s, &[&mine], Some(from), |cx| part(&core, cx)).expect("since");
        let rows = got["rows"].as_array().expect("rows");
        assert_eq!(rows.len(), 1, "{got}");
        assert_eq!(rows[0]["id"], mine.as_str(), "{got}");
        // the session's own note is not news to it
        assert_eq!(rows[0]["comments"].as_array().unwrap().len(), 1, "{got}");
        assert!(rows[0]["v"].is_string(), "{got}");
        assert!(rows[0]["age_s"].is_i64(), "{got}");
        assert_eq!(got["outside"], 2, "{got}");
        assert!(!got.to_string().contains("synthetic note"), "{got}");
        assert!(!got.to_string().contains("Paint"), "{got}");
    }

    #[test]
    fn nothing_new_or_no_marker_is_no_part() {
        let core = core();
        let (mine, _) = two_tickets(&core);
        let s = session(&core);
        let now = marker(&core);
        for since in [None, Some(now)] {
            assert_eq!(
                with_cx(&core, &s, &[&mine], since, |cx| part(&core, cx)),
                None
            );
        }
    }
}
