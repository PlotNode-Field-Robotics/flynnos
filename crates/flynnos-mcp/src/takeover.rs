//! Takeover of a work order (lane 2I). There is no new refusal here.
//!
//! - [`after_apply`]: the session that accepts or retakes an order takes the
//!   ticket's claim by the ordinary claim path, so the claim generation
//!   (`stale_generation`) is what stops an old holder that wakes up.
//! - [`warning`]: on a ticket nobody claims, a write by a session whose order
//!   another session now holds is told so, once. The write goes through
//!   (F-070: the gate only warns).
//!
//! Both are worked out from the ledger: a session held an order when it wrote
//! itself into `accepted_by`, so a restart loses nothing but the "told once"
//! memory.

use crate::core::{Core, Ident, id_str};
use crate::gate::CallNote;
use flynnos_items::model::{Actor, Event, ItemState, View};
use flynnos_items::plan::parse_id;
use flynnos_tron::Done;
use rmcp::model::CallToolResult;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, Weak};

/// The lease of a claim taken for an order: the `claim` tool's default.
const CLAIM_TTL_MS: i64 = 900_000;

/// Asked of every tool call before the freshness gate. Never refuses.
pub(crate) fn refuse<S: disc::Store>(
    _core: &Core<S>,
    _name: &str,
    _args: &Value,
    _who: &Ident,
    _note: &CallNote,
) -> Option<CallToolResult> {
    None
}

/// The line to add to the answer of a write (`apply`, `claim`, `upload`)
/// that names an unclaimed ticket whose order this session no longer holds.
/// Each session is told once per ticket: the caller must show what it gets.
/// Comments are never warned about.
// needs W0b: gate.rs keeps this on the CallNote and the footer shows it.
#[allow(dead_code)]
pub(crate) fn warning<S: disc::Store>(
    core: &Core<S>,
    name: &str,
    args: &Value,
    note: &CallNote,
) -> Option<String>
where
    S::Error: std::fmt::Debug,
{
    let sid = note.session.as_deref()?;
    let named = written_ids(core, name, args);
    if named.is_empty() {
        return None;
    }
    let found = core.store.read(|v, now| {
        named.iter().find_map(|&ticket| {
            if v.live_claim(ticket, now).is_some() {
                return None;
            }
            let (order, holder) = superseded(core, v, ticket, sid)?;
            first_time(core, sid, ticket).then(|| {
                (
                    id_str(core, v, ticket),
                    id_str(core, v, order),
                    holder.to_owned(),
                )
            })
        })
    });
    let (ticket, order, holder) = found?;
    Some(format!(
        "Warning: {ticket} was taken over: order {order} is now held by session {holder}. \
         Nothing was refused; check with {holder} before changing {ticket}."
    ))
}

/// After an apply, or a replay of one, that wrote receipt `rc`: each order it
/// accepted or retook gets its ticket claimed for that session. The claim (or
/// why there is none) is added to the answer's `data.order_claims`. The
/// accept itself stands either way. Called with no store lock held.
// needs W0b: writes.rs calls this wherever it calls `work_order::answer`.
#[allow(dead_code)]
pub(crate) fn after_apply<S: disc::Store>(core: &Core<S>, rc: u64, data: &mut Value)
where
    S::Error: std::fmt::Debug,
{
    let schema = core.store.schema();
    let accepted: Vec<(u64, Actor)> = core.store.read(|v, _| {
        orders(v)
            .filter_map(|it| {
                let actor = it
                    .history
                    .iter()
                    .find(|h| {
                        h.meta.rc == rc && accepted_as(&h.ev) == Some(h.meta.session.as_str())
                    })
                    .map(|h| Actor {
                        agent: h.meta.agent.clone(),
                        session: h.meta.session.clone(),
                    })?;
                let ticket = it.fields.get("item").and_then(Value::as_str)?;
                Some((parse_id(&**schema, ticket).ok()?, actor))
            })
            .collect()
    });
    let mut out = Vec::new();
    for (ticket, actor) in accepted {
        let who = core.principal(&actor);
        let key = format!("takeover-{rc}-{ticket}");
        // needs lane 2H: the order's paths and devices go on the claim
        let got = core.tron.claim(&who, &[ticket], CLAIM_TTL_MS, None, &key);
        let row = core.store.read(|v, now| {
            let item = id_str(core, v, ticket);
            let (claim, token, expires) = match got {
                Ok(Done::Applied(g)) => (g.claim, Some(g.token), g.expires_ms),
                Ok(Done::Replay { rc, token }) => {
                    let c = v.claims.values().find(|c| c.rc == rc)?;
                    (c.no, token, c.expires_ms)
                }
                Ok(Done::Reused { .. }) | Err(_) => {
                    return match v.live_claim(ticket, now) {
                        // it holds the ticket already: nothing to say
                        Some(c) if c.holder == actor => None,
                        Some(c) => Some(json!({"item": item, "claimed": false,
                            "held_by": c.holder.session, "claim": format!("cl-{}", c.no)})),
                        None => Some(json!({"item": item, "claimed": false})),
                    };
                }
            };
            let mut row = json!({"item": item, "claimed": true, "claim": format!("cl-{claim}"),
                "expires_in_s": (expires - now).max(0) / 1000});
            if let Some(t) = token {
                row["token"] = json!(t);
            }
            Some(row)
        });
        out.extend(row);
    }
    if !out.is_empty() {
        data["order_claims"] = Value::Array(out);
    }
}

fn orders(v: &View) -> impl Iterator<Item = &ItemState> {
    v.items.values().filter(|it| it.kind == "handoff")
}

/// The session an event wrote into `accepted_by`.
fn accepted_as(ev: &Event) -> Option<&str> {
    match ev {
        Event::Patched { set, .. } => set.get("accepted_by").and_then(Value::as_str),
        _ => None,
    }
}

/// An order on `ticket` that `sid` accepted and another session holds now,
/// with that session. `None` while `sid` holds any order on the ticket.
fn superseded<'v, S: disc::Store>(
    core: &Core<S>,
    v: &'v View,
    ticket: u64,
    sid: &str,
) -> Option<(u64, &'v str)> {
    let schema = core.store.schema();
    let mut lost = None;
    for it in orders(v) {
        let on = it.fields.get("item").and_then(Value::as_str);
        if on.and_then(|s| parse_id(&**schema, s).ok()) != Some(ticket) {
            continue;
        }
        let Some(holder) = it.fields.get("accepted_by").and_then(Value::as_str) else {
            continue;
        };
        if holder == sid {
            return None;
        }
        let held = it
            .history
            .iter()
            .any(|h| h.meta.session == sid && accepted_as(&h.ev) == Some(sid));
        if held {
            lost = Some((it.id, holder));
        }
    }
    lost
}

/// The ids a write names. A comment op names none: comments are free.
fn written_ids<S: disc::Store>(core: &Core<S>, name: &str, args: &Value) -> Vec<u64> {
    if !matches!(name, "apply" | "claim" | "upload") {
        return Vec::new();
    }
    if name == "apply"
        && let Some(plan) = args.get("plan_id").and_then(Value::as_str)
    {
        return core
            .sextant
            .as_ref()
            .and_then(|sx| sx.plan_targets(plan))
            .map_or_else(Vec::new, |(_, ids)| ids);
    }
    let mut ids = Vec::new();
    walk(core, args, &mut ids);
    ids.sort_unstable();
    ids.dedup();
    ids
}

fn walk<S: disc::Store>(core: &Core<S>, v: &Value, out: &mut Vec<u64>) {
    let schema = core.store.schema();
    let mut one = |v: &Value| {
        if let Some(n) = v.as_str().and_then(|s| parse_id(&**schema, s).ok()) {
            out.push(n);
        }
    };
    match v {
        Value::Object(m) => {
            let op = m.get("op").and_then(Value::as_str);
            if op == Some("comment") {
                return;
            }
            for (k, x) in m {
                match k.as_str() {
                    "id" | "parent" => one(x),
                    "from" | "to" if op == Some("link") => one(x),
                    "ids" => x.as_array().into_iter().flatten().for_each(&mut one),
                    _ => {}
                }
            }
            if let Some(t) = m.get("targets").and_then(Value::as_object) {
                for k in t.keys() {
                    out.extend(parse_id(&**schema, k).ok());
                }
            }
            for x in m.values() {
                walk(core, x, out);
            }
        }
        Value::Array(a) => a.iter().for_each(|x| walk(core, x, out)),
        _ => {}
    }
}

/// Which (core, session, ticket) have been told. In memory only: after a
/// restart a session is told once more.
// needs W0b: a field on `Core` would replace this static
static TOLD: Mutex<Vec<(Weak<lightcycle::Feed>, String, u64)>> = Mutex::new(Vec::new());

fn first_time<S: disc::Store>(core: &Core<S>, sid: &str, ticket: u64) -> bool {
    // the core's own feed names it; the weak handle keeps the address its own
    let here = Arc::downgrade(&core.activity);
    let mut told = TOLD.lock().unwrap_or_else(|e| e.into_inner());
    told.retain(|(c, _, _)| c.strong_count() > 0);
    let seen = told
        .iter()
        .any(|(c, s, t)| c.ptr_eq(&here) && s == sid && *t == ticket);
    if !seen {
        told.push((here, sid.to_owned(), ticket));
    }
    !seen
}
