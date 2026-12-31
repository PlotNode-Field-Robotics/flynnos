//! The wake pack a session bound to a work order gets from `brief` (lane 2G;
//! one file per part).
//!
//! A `brief` is answered here when it names `work`, `client_session` or
//! `lost_context`, or when its session is already bound to an order. Every
//! other call is left to the plain brief, untouched.
//!
//! The pack's keys, in order: `v`, `session`, `marker`, `health` (the footer
//! reads `session` and `health.safe`), `card`, `rules`, `rules_scope`, `work`,
//! `desk`, `yours`, `said`, `withdrawn`, `since`, `waiting_on_flynn`, `next`,
//! `as_of`. A part with nothing to say is left out. After them, each only when
//! present, so that no safety acknowledgement is lost:
//!
//! - `retractions` and `retractions_total`: open retractions, with the ids
//!   `reconcile.ack` takes;
//! - `reconcile`: the answer to the call's `reconcile`;
//! - `cut`: each part that lost rows or was dropped, and the call that reads it;
//! - `over_budget`: what is never cut is bigger than the budget.
//!
//! # Cutting order
//!
//! The pack aims at [`PACK_BUDGET`] tokens, or the `budget` asked for. When
//! it is over, the parts in [`TRIM`] lose rows from the end of their longest
//! list, one part after the other, down to one row. If that is not enough,
//! the parts in [`DROP`] go whole, in the same order. What is read elsewhere
//! goes first: the rules of the scope arrive again at `plan`, changes are in
//! `history`, and the board, the sheet and his words each have a `get`.
//!
//! A safety row is never cut: not a row marked `safety`, nor the `safety`
//! list of `rules_scope`. A dropped part that holds some keeps just those.
//!
//! Never cut: `v`, `session`, `marker`, `health`, `card`, `rules` (the safety
//! rules, in full), `work` (the job and its done-lines), `next`, `as_of`,
//! `retractions` and `reconcile`. `withdrawn` loses rows but is never
//! dropped. A pack still over the budget says so in `over_budget`.
//!
//! # Coming back
//!
//! After `lost_context`, or on taking over, what an earlier brief delivered is
//! gone from the reader: unless the call names `since`, `since` and
//! `withdrawn` start again at the order, and `said` at the beginning.
//!
//! A voided order is answered with no parts: `card.voided` says who and when,
//! and `next` says to stop.

mod desk;
mod rules_scope;
mod said;
mod since;
mod waiting;
mod withdrawn;
mod work;
mod yours;

use crate::brief::{
    BRIEF_V, BUDGET_MAX, BUDGET_MIN, RETRACTION_ROWS, WAKE_VERSION, claimed_model_arg, ids_in,
    safety_rules, strings, tokens_of, wake_state_of,
};
use crate::core::{BEFORE_FIRST, Core, Ident, head_marker, id_str, marker_text, vtok};
use crate::result::error;
use crate::scope::{Scope, scope_of};
use crate::validate::ArgError;
use flynnos_items::canon::sha256_hex;
use flynnos_items::ids::{make_id, num_of};
use flynnos_items::model::{Event, ItemState, Meta, View};
use flynnos_items::plan::parse_id;
use flynnos_sextant::card::{Card, CardInput, CardSafe};
use flynnos_sextant::footer::Safe;
use flynnos_sextant::retract;
use flynnos_sextant::rules::{rules_json, rules_v};
use flynnos_sextant::{
    AckResult, Ordered, RClass, Resolved, Retraction, Session, SessionStatus, Sextant,
};
use rmcp::model::{CallToolResult, ContentBlock};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// The pack's size when the call names no `budget`, in approximate tokens.
pub const PACK_BUDGET: usize = 1500;
/// What loses rows, in this order. `withdrawn.reached` is the list of work a
/// withdrawn statement reached: it goes before the statements themselves.
const TRIM: [&str; 8] = [
    "rules_scope",
    "since",
    "waiting_on_flynn",
    "yours",
    "said",
    "desk",
    "withdrawn.reached",
    "withdrawn",
];
/// The parts that are dropped whole, in this order.
const DROP: [&str; 6] = [
    "rules_scope",
    "since",
    "waiting_on_flynn",
    "yours",
    "said",
    "desk",
];
/// Tokens the `cut` note takes.
const CUT_RESERVE: usize = 80;
/// How long a session has made no call before another may take its order as
/// its own: the default claim lease.
const SILENT_MS: i64 = 15 * 60_000;
/// The longest `client_session` taken, in bytes.
const CLIENT_MAX: usize = 128;
/// Jobs looked at to tell whether a silent session still has one running.
const JOB_ROWS: usize = 40;

/// What every part is given. `v` is borrowed under the store lock: a part
/// must not read the store again.
pub struct PackCx<'a> {
    pub v: &'a View,
    pub now: i64,
    pub who: &'a Ident,
    pub session: &'a Session,
    pub order: Option<&'a ItemState>,
    pub scope: &'a Scope,
    pub since: Option<u64>,
    pub resumed: bool,
    pub budget: usize,
    /// His cleared notices, read before the store was.
    pub marks: &'a crate::waiting::Marks,
}

/// The parts that have something to say, by their key in the pack, in pack
/// order. `desk`, `said` and `waiting_on_flynn` are the PM's; `yours` is for
/// a session that comes back. `said_cx` is what `said` reads from.
fn gather<S: disc::Store>(
    core: &Core<S>,
    cx: &PackCx<'_>,
    said_cx: &PackCx<'_>,
) -> Vec<(&'static str, Value)>
where
    S::Error: std::fmt::Debug,
{
    let pm = cx.scope.role.as_deref() == Some("pm");
    [
        ("rules_scope", rules_scope::part(core, cx)),
        ("work", work::part(core, cx)),
        ("desk", pm.then(|| desk::part(core, cx)).flatten()),
        ("yours", cx.resumed.then(|| yours::part(core, cx)).flatten()),
        ("said", pm.then(|| said::part(core, said_cx)).flatten()),
        ("withdrawn", withdrawn::part(core, cx)),
        ("since", since::part(core, cx)),
        (
            "waiting_on_flynn",
            pm.then(|| waiting::part(core, cx)).flatten(),
        ),
    ]
    .into_iter()
    .filter_map(|(k, v)| Some((k, v?)))
    .collect()
}

/// The arguments only a pack answers.
const ARGS: [&str; 3] = ["work", "client_session", "lost_context"];

fn field<'a>(it: &'a ItemState, name: &str) -> Option<&'a str> {
    it.fields.get(name).and_then(Value::as_str)
}

/// Work order `CP-<n>`, a handoff, voided or not: a voided one is still
/// answered, to say stop.
fn order_of(v: &View, n: u64) -> Option<&ItemState> {
    v.items
        .get(&make_id("CP", n)?)
        .filter(|it| it.kind == "handoff")
}

/// Who voided an order and when, for one that is voided now.
fn voided_by(it: &ItemState) -> Option<(&Meta, i64)> {
    let t = it.voided_at()?;
    let last = it.history.iter().rev();
    let meta = last
        .filter(|h| matches!(h.ev, Event::Voided {}))
        .map(|h| &h.meta)
        .next()?;
    Some((meta, t))
}

fn bad(argument: &str, message: impl Into<String>) -> CallToolResult {
    let message = message.into();
    error(
        "invalid_argument",
        message.clone(),
        json!({}),
        &[ArgError {
            argument: argument.into(),
            code: "invalid_argument",
            message,
        }],
    )
}

/// First thing `brief` asks. `Some`: its answer. `None`: the plain brief.
pub(crate) fn try_pack<S: disc::Store>(
    core: &Core<S>,
    args: &Value,
    who: &Ident,
    handle: Option<&str>,
) -> Option<CallToolResult>
where
    S::Error: std::fmt::Debug,
{
    let asked: Vec<&str> = ARGS.into_iter().filter(|k| args.get(k).is_some()).collect();
    if args.get("mode").is_some() {
        let first = asked.first()?;
        return Some(bad(
            &format!("/{first}"),
            format!("{first} goes to a brief without mode"),
        ));
    }
    let agent = who.actor.as_ref().map(|a| a.agent.as_str());
    let client = args.get("client_session").and_then(Value::as_str);
    let found: Option<Session> =
        core.sextant
            .as_ref()
            .zip(agent)
            .and_then(|(sx, a)| match sx.resolve(a, handle) {
                Resolved::Ok(s) => Some(s),
                // the harness knows its own id even when the handle is lost
                _ => client.and_then(|c| sx.by_client(a, c)),
            });
    let bound = found.as_ref().and_then(|s| s.work);
    if asked.is_empty() && bound.is_none() {
        return None;
    }
    let first = asked.first().copied().unwrap_or("session");
    if client.is_some_and(|c| {
        c.is_empty() || c.len() > CLIENT_MAX || !c.bytes().all(|b| b.is_ascii_graphic())
    }) {
        return Some(bad(
            "/client_session",
            format!("client_session: 1 to {CLIENT_MAX} printable ASCII characters, no spaces"),
        ));
    }
    let principal = core.principal_of(who);
    let (Some(sx), Some(agent), true) = (
        core.sextant.as_deref(),
        agent,
        principal.is_some_and(|p| p.mints_session()),
    ) else {
        return Some(bad(
            &format!("/{first}"),
            format!("only an agent that gets a session can send {first}"),
        ));
    };
    let work = args.get("work").and_then(Value::as_str);
    let order_no = match work {
        Some(w) => {
            let schema = core.store.schema();
            let w = w.trim();
            let id = parse_id(&**schema, w)
                .or_else(|_| parse_id(&**schema, &w.to_uppercase()))
                .ok();
            let n = core.store.read(|v, _| {
                id.map(num_of)
                    .filter(|&n| order_of(v, n).is_some_and(|it| Some(it.id) == id))
            });
            if n.is_none() {
                return Some(bad(
                    "/work",
                    format!("work {w:?} names no work order: send the id of a handoff, like CP-12"),
                ));
            }
            n
        }
        None => bound.filter(|&n| core.store.read(|v, _| order_of(v, n).is_some())),
    };
    let Some(order_no) = order_no else {
        // no order to pack for: the plain brief, on the session this harness
        // had before, which is remembered under its id
        if asked.is_empty() {
            return None;
        }
        let mut plain = args.clone();
        if let Some(m) = plain.as_object_mut() {
            for k in ARGS {
                m.remove(k);
            }
        }
        let held = found.as_ref().map(|s| s.id.as_str()).or(handle);
        let r = core.brief(&plain, who, held);
        let sid = r
            .structured_content
            .as_ref()
            .and_then(|v| v["session"].as_str());
        if let Some(sid) = sid {
            sx.bind(sid, None, None, client);
        }
        return Some(r);
    };
    Some(pack(
        core,
        sx,
        args,
        who,
        Call {
            agent,
            handle,
            found,
            client,
            order_no,
        },
    ))
}

/// What [`try_pack`] worked out about the call.
struct Call<'a> {
    agent: &'a str,
    handle: Option<&'a str>,
    found: Option<Session>,
    client: Option<&'a str>,
    order_no: u64,
}

/// Who wrote an event: the agent, and its session when it has one.
fn who_wrote(m: &Meta) -> String {
    if m.session.is_empty() {
        m.agent.clone()
    } else {
        format!("{} (session {})", m.agent, m.session)
    }
}

/// The session that had this order before, and whether it has gone silent.
struct Prior {
    session: String,
    silent: bool,
}

/// The other session on order `n`: the one bound to it that called last, or
/// the one that accepted it. Silent: no call for a claim lease, no live claim
/// and no running job.
fn prior_of(
    v: &View,
    now: i64,
    sx: &Sextant,
    registry: &[(Session, SessionStatus)],
    order: &ItemState,
    n: u64,
    me: &str,
) -> Option<Prior> {
    let bound = registry
        .iter()
        .map(|(s, _)| s)
        .filter(|s| s.work == Some(n) && s.id != me)
        .max_by_key(|s| s.last_call_ms)
        .cloned();
    let s = bound.or_else(|| {
        field(order, "accepted_by")
            .filter(|a| *a != me)
            .and_then(|a| sx.session(a))
    })?;
    Some(Prior {
        silent: silent(v, now, &s),
        session: s.id,
    })
}

/// Silent: no call for a claim lease, no live claim and no running job.
fn silent(v: &View, now: i64, s: &Session) -> bool {
    let holds = v
        .claims
        .values()
        .any(|c| c.live(now) && c.holder.agent == s.agent && c.holder.session == s.id);
    let runs = flynnos_tron::interim::reach::jobs_by_view(v, &s.agent, now, JOB_ROWS)
        .iter()
        .any(|(_, j)| j.session == s.id && j.state == "running" && !j.past_limit(now));
    now - s.last_call_ms >= SILENT_MS && !holds && !runs
}

/// The one thing to do next, from the order's state. `accept_handoff` takes
/// `understood`, and retakes an order whose session has gone silent.
fn next_step<S: disc::Store>(
    core: &Core<S>,
    v: &View,
    now: i64,
    order: &ItemState,
    me: &Session,
    sx: &Sextant,
) -> Value
where
    S::Error: std::fmt::Debug,
{
    let id = id_str(core, v, order.id);
    let op = |name: &str| json!([{"op": name, "id": id, "expected_version": vtok(order.version)}]);
    let accept = || {
        json!({"do": "plan", "ops": op("accept_handoff"),
            "add": "understood: one line, at most 300 characters, on what you will do; then apply"})
    };
    let ticket = field(order, "item");
    match field(order, "state").unwrap_or("open") {
        "open" => accept(),
        "accepted" if field(order, "accepted_by") == Some(me.id.as_str()) => {
            let held = v
                .claims
                .values()
                .any(|c| c.live(now) && c.holder.agent == me.agent && c.holder.session == me.id);
            match ticket {
                Some(t) if !held => json!({"do": "claim", "ids": [t]}),
                _ => json!({"do": "plan", "ops": op("return_work"),
                    "when": "the work ends",
                    "add": "result: done, partial or none; lines: {n, met, why when not met} for every done-line; then apply"}),
            }
        }
        "accepted" => {
            let by = field(order, "accepted_by").unwrap_or("another session");
            // a session the sextant no longer knows has long been silent
            if ticket.is_some() && sx.session(by).is_none_or(|s| silent(v, now, &s)) {
                let mut retake = accept();
                retake["then"] = json!("claim the ticket");
                retake
            } else {
                json!({"do": "wait", "why": format!("{by} has this order")})
            }
        }
        state => json!({"do": "nothing", "why": format!("this order is {state}")}),
    }
}

/// A row its part marked as a safety one.
fn is_safety(row: &Value) -> bool {
    row["safety"] == true
}

/// Drop the last row of the longest list in `x` that has more than one. A
/// safety row, anything inside one, and a `safety` list are left alone.
fn pop_row(x: &mut Value) -> bool {
    fn spare(list: &[Value]) -> usize {
        match list.last() {
            Some(last) if list.len() > 1 && !is_safety(last) => list.len(),
            _ => 0,
        }
    }
    fn longest(x: &Value) -> usize {
        match x {
            _ if is_safety(x) => 0,
            Value::Array(a) => a.iter().map(longest).max().unwrap_or(0).max(spare(a)),
            Value::Object(o) => o
                .iter()
                .filter(|(k, _)| *k != "safety")
                .map(|(_, x)| longest(x))
                .max()
                .unwrap_or(0),
            _ => 0,
        }
    }
    fn pop(x: &mut Value, len: usize) -> bool {
        if is_safety(x) {
            return false;
        }
        match x {
            Value::Array(a) if spare(a) == len => a.pop().is_some(),
            Value::Array(a) => a.iter_mut().any(|x| pop(x, len)),
            Value::Object(o) => o
                .iter_mut()
                .filter(|(k, _)| *k != "safety")
                .any(|(_, x)| pop(x, len)),
            _ => false,
        }
    }
    let len = longest(x);
    len > 0 && pop(x, len)
}

/// What of a part stays when it is dropped: its safety rows, if it has any.
fn safety_of(part: &Value) -> Option<Value> {
    if let Some(list) = part.get("safety").filter(|x| x.is_array()) {
        return Some(json!({"safety": list}));
    }
    let rows: Vec<&Value> = part
        .get("rows")?
        .as_array()?
        .iter()
        .filter(|r| is_safety(r))
        .collect();
    (!rows.is_empty()).then(|| json!({"rows": rows}))
}

/// The call that reads what was cut of a part.
fn read_for(part: &str, sid: &str, since: Option<u64>) -> String {
    match part {
        "rules_scope" => "plan says the rules of each write; find kinds rule".into(),
        "since" => format!(
            "history {{\"since\":\"{}\"}}",
            since.map_or_else(|| "m:0".to_owned(), marker_text)
        ),
        "yours" => format!("get @session/{sid}"),
        "said" => "get @said".into(),
        "desk" | "waiting_on_flynn" => "get @now".into(),
        // `withdrawn`: the cursor has moved past these, so name where this
        // pack read from
        _ => format!(
            "brief {{\"session\":\"{sid}\",\"since\":\"{}\",\"budget\":{BUDGET_MAX}}}",
            marker_text(since.unwrap_or(BEFORE_FIRST))
        ),
    }
}

/// Cut `o` to `budget` in the order the module text gives.
fn cut(o: &mut Ordered, budget: usize, sid: &str, since: Option<u64>) {
    if tokens_of(&o.to_text()) <= budget {
        return;
    }
    let room = budget.saturating_sub(CUT_RESERVE);
    let over = |o: &Ordered| tokens_of(&o.to_text()) > room;
    let mut cut = Map::new();
    for step in TRIM {
        let (part, field) = step
            .split_once('.')
            .map_or((step, None), |(p, f)| (p, Some(f)));
        while over(o) {
            let Some(mut x) = o.get(part).cloned() else {
                break;
            };
            let list = match field {
                Some(f) => x.get_mut(f),
                None => Some(&mut x),
            };
            if !list.is_some_and(pop_row) {
                break;
            }
            o.push(part, x);
            cut.insert(part.to_owned(), json!(read_for(part, sid, since)));
        }
    }
    for part in DROP {
        if !over(o) {
            break;
        }
        let Some(x) = o.get(part) else {
            continue;
        };
        match safety_of(x) {
            Some(kept) if kept == *x => continue,
            Some(kept) => {
                o.push(part, kept);
            }
            None => {
                o.remove(part);
            }
        }
        cut.insert(part.to_owned(), json!(read_for(part, sid, since)));
    }
    if !cut.is_empty() {
        o.push("cut", Value::Object(cut));
    }
    let used = tokens_of(&o.to_text());
    if used > budget {
        o.push("over_budget", json!({"tokens_est": used}));
    }
}

/// Bind the session to the order and write its pack.
fn pack<S: disc::Store>(
    core: &Core<S>,
    sx: &Sextant,
    args: &Value,
    who: &Ident,
    call: Call<'_>,
) -> CallToolResult
where
    S::Error: std::fmt::Debug,
{
    let Call {
        agent,
        handle,
        found,
        client,
        order_no,
    } = call;
    // everything that can refuse comes before the session is touched
    let since_arg = match core.since_of(args) {
        Ok(s) => s,
        Err(r) => return *r,
    };
    let model = match claimed_model_arg(args) {
        Ok(m) => m,
        Err(r) => return *r,
    };
    let budget = args
        .get("budget")
        .and_then(Value::as_u64)
        .map_or(PACK_BUDGET, |b| (b as usize).clamp(BUDGET_MIN, BUDGET_MAX));
    let lost = args.get("lost_context").and_then(Value::as_bool) == Some(true);

    // ---- the session
    let existed = found.is_some();
    let mut why: BTreeSet<&'static str> = BTreeSet::new();
    let before = match found {
        Some(s) => s,
        None => {
            if handle.is_some() {
                why.insert("session_replaced");
            }
            let conn = who.actor.as_ref().map_or("", |a| a.session.as_str());
            sx.mint_keyed(agent, who.door, conn, core.key_fp_for(who).as_deref())
        }
    };
    let sid = before.id.clone();
    let newly = before.work != Some(order_no);
    let parent = core
        .store
        .read(|v, _| order_of(v, order_no).and_then(|o| field(o, "parent").map(str::to_owned)));
    sx.bind(&sid, Some(order_no), parent.as_deref(), client);
    if let Some(m) = model.as_deref() {
        sx.set_model(&sid, m);
    }
    let session = sx.session(&sid).unwrap_or_else(|| before.clone());
    // ---- retractions: acknowledge, then deliver what is new
    let rec = args.get("reconcile");
    let ack = strings(rec.and_then(|r| r.get("ack")));
    let check = strings(rec.and_then(|r| r.get("check")));
    let mut acked = Vec::new();
    let mut ack_unknown = Vec::new();
    for (id, r) in retract::ack(sx, &sid, &ack) {
        match r {
            AckResult::Acked | AckResult::Already => acked.push(id),
            AckResult::Unknown => ack_unknown.push(id),
        }
    }
    let shown = sx.shown(&sid);
    let (computed, procs, marker, now) = core.store.read(|v, now| {
        let mut computed = retract::compute(&sid, &shown, v);
        let procs = core.procedure_retractions(&sid, v, &mut computed);
        (computed, procs, head_marker(v), now)
    });
    let recorded = (marker != BEFORE_FIRST).then_some(marker);
    retract::deliver(sx, &sid, &computed, recorded.unwrap_or(0));
    for (loaded, current) in &procs {
        core.procedure_loads
            .told(&sid, loaded, current.as_deref(), now);
    }
    let open = sx.open_retractions(&sid);

    // ---- health
    let wake = rec.and_then(|r| r.get("wake")).and_then(Value::as_str);
    let wake_state = wake.map(wake_state_of);
    if wake_state == Some("outdated") {
        why.insert("wake_outdated");
    }
    let ack_open: Vec<Retraction> = open
        .iter()
        .filter(|r| r.class.ack_required())
        .cloned()
        .collect();
    let transient = !why.is_empty();
    let (safe, durable) = core.safe_state(who, &ack_open, transient);
    why.extend(durable);
    let mut health = json!({"safe": safe.as_str(), "why": core.health_why(&why),
        "gate_mode": core.brief_cfg.gate.as_str()});
    if let Some(line) = core.rule_gaps().1 {
        health["rules_missing"] = json!(line);
    }

    // ---- everything from the read model, under one read
    let registry = sx.registry();
    let asked_focus = args
        .get("focus")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|f| !f.is_empty());
    let marks = crate::waiting::Marks::read(&core.tron);
    let read = core.store.read(|v, now| {
        let order = order_of(v, order_no)?;
        let focus = asked_focus
            .and_then(|f| core.focus_hit(v, f))
            .map(|it| id_str(core, v, it.id));
        // the parts see the same focus, so none leaves a safety rule to
        // `rules` that `rules` does not carry
        let mut session = session.clone();
        session.focus = focus.clone().or(session.focus);
        let rules = core.rules_for(v, Some(agent), session.focus.as_deref());
        let prior = prior_of(v, now, sx, &registry, order, order_no, &sid);
        let takeover = newly && prior.as_ref().is_some_and(|p| p.silent);
        // what the cursor says was delivered is gone from this reader: start
        // the job's news again, and his words from the beginning
        let afresh = since_arg.is_none() && (lost || takeover);
        let since = match since_arg {
            Some(m) => Some(m),
            None if afresh => order.history.first().map(|h| h.seq),
            None => before.cursor,
        };
        // briefed before, or a session the harness lost its context of
        let resumed = takeover || existed && (lost || before.last_brief_ms.is_some());
        let scope = scope_of(v, now, &session, &shown);
        let cx = PackCx {
            v,
            now,
            who,
            session: &session,
            order: Some(order),
            scope: &scope,
            since,
            resumed,
            budget,
            marks: &marks,
        };
        let said_cx = PackCx {
            since: if afresh { None } else { since },
            ..cx
        };
        let voided = voided_by(order);
        let mut parts = match voided {
            Some(_) => Vec::new(),
            None => gather(core, &cx, &said_cx),
        };
        for (_, x) in &mut parts {
            core.mark_outside(v, x);
        }
        let mut card = json!({"session": sid, "m": marker_text(head_marker(v)),
            "rules_v": rules_v(&rules), "wake": WAKE_VERSION,
            "work": id_str(core, v, order.id), "scope": scope.hash()});
        if let Some(t) = field(order, "item") {
            card["ticket"] = json!(t);
        }
        if let Some(r) = scope.role.as_deref().or_else(|| field(order, "role")) {
            card["role"] = json!(r);
        }
        if resumed {
            card["resumed"] = json!(true);
        }
        match &prior {
            Some(p) if takeover => {
                card["takeover"] = json!(true);
                card["from"] = json!(p.session);
                card["sheet"] = json!(format!("get @session/{}", p.session));
            }
            // still awake: two sessions on one order, said, never refused
            Some(p) if newly && !p.silent => card["also_on_it"] = json!(p.session),
            _ => {}
        }
        let next = match voided {
            Some((m, t)) => {
                let (id, by, at) = (id_str(core, v, order.id), who_wrote(m), core.local(t));
                card["voided"] = json!({"by": by, "at": at});
                json!({"do": "stop", "why": format!(
                    "work order {id} was voided by {by} at {at}: stop this work now"
                )})
            }
            None => next_step(core, v, now, order, &session, sx),
        };
        let versions: BTreeMap<u64, u32> = v.items.iter().map(|(i, it)| (*i, it.version)).collect();
        let order_v = vtok(order.version);
        Some((card, rules, parts, next, versions, order_v, focus, since))
    });
    let Some((mut card, rules, parts, next, versions, order_v, focus, since)) = read else {
        return bad("/work", "the work order is gone: call brief again");
    };

    // the signed anchor: session, position, rules version and order
    if let Some(key) = core.brief_cfg.card_key.as_deref() {
        let marker = marker_text(marker);
        let input = CardInput {
            t: now.max(0) as u64,
            marker: &marker,
            session: Some(&sid),
            actor: Some(agent),
            goal: "",
            focus: card["work"].as_str(),
            rules: &rules,
            checkpoint: None,
            safe: match safe {
                Safe::Yes => CardSafe::Yes,
                Safe::Partial => CardSafe::Partial,
                Safe::No => CardSafe::No,
            },
        };
        if let Ok(signed) = Card::build_signed_top(&input, key, 0) {
            card["anchor"] = signed.to_value();
        }
    }

    // ---- assemble
    let mut o = Ordered::new();
    o.push("v", json!(BRIEF_V));
    o.push("session", json!(sid));
    o.push("marker", json!(marker_text(marker)));
    o.push("health", health);
    o.push("card", card);
    o.push("rules", rules_json(&safety_rules(&rules)));
    for (k, x) in parts {
        o.push(k, x);
    }
    o.push("next", next);
    o.push(
        "as_of",
        json!({"m": marker_text(marker), "order": order_v,
            "since": since.map(marker_text), "at": core.local(now)}),
    );
    let rows: Vec<Retraction> = open.iter().take(RETRACTION_ROWS).cloned().collect();
    if !rows.is_empty() {
        o.push(
            "retractions",
            json!(core.retraction_rows(&rows, Some(agent))),
        );
        o.push("retractions_total", json!(open.len()));
        // informational rows are told once, then closed
        for r in rows.iter().filter(|r| r.class == RClass::Informational) {
            sx.ack_retraction(&sid, &r.id);
        }
    }
    if rec.is_some() {
        o.push(
            "reconcile",
            core.reconcile_block(&ack, &check, wake_state, &acked, &ack_unknown),
        );
    }
    cut(&mut o, budget, &sid, since);

    // ---- delivery: what was shown, the cursor, and what was served
    let mut seen = BTreeSet::new();
    for k in o.keys().map(str::to_owned).collect::<Vec<_>>() {
        if let Some(x) = o.get(&k) {
            ids_in(core, x, &mut seen, &k);
        }
    }
    let items: Vec<(u64, u32)> = seen
        .iter()
        .filter_map(|i| versions.get(i).map(|v| (*i, *v)))
        .collect();
    sx.record_shown(&sid, &items, recorded.unwrap_or(0));
    sx.record_brief_caused(
        &sid,
        recorded,
        focus.as_deref(),
        wake,
        flynnos_sextant::Cause::Brief,
    );
    let text = o.to_text();
    sx.set_served(
        &sid,
        Some(&rules_v(&rules)),
        Some(&sha256_hex(text.as_bytes())[..16]),
    );

    let mut r = CallToolResult::structured(Value::Object(o.to_map()));
    r.content = vec![ContentBlock::text(text)];
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(n: usize) -> Value {
        json!(
            (0..n)
                .map(|i| format!("synthetic row number {i:03} with some words in it"))
                .collect::<Vec<_>>()
        )
    }

    fn pack_of(n: usize) -> Ordered {
        let mut o = Ordered::new();
        o.push("v", json!(BRIEF_V));
        o.push("card", json!({"work": "CP-1"}));
        o.push("rules", rows(4));
        o.push("rules_scope", rows(n));
        o.push("work", json!({"done_when": rows(6)}));
        o.push("desk", json!({"rows": rows(n)}));
        o.push("withdrawn", rows(3));
        o.push("since", rows(n));
        o.push("next", json!({"do": "claim"}));
        o
    }

    fn len(x: &Value) -> usize {
        x.as_array().map_or(0, Vec::len)
    }

    #[test]
    fn a_pack_inside_its_budget_is_not_touched() {
        let mut o = pack_of(3);
        let whole = o.to_text();
        cut(&mut o, PACK_BUDGET, "s-1-aaaa", None);
        assert_eq!(o.to_text(), whole);
    }

    #[test]
    fn scope_rules_and_changes_lose_rows_before_the_board() {
        let mut o = pack_of(40);
        o.push("desk", json!({"rows": rows(8)}));
        cut(&mut o, 1500, "s-1-aaaa", Some(7));
        assert!(tokens_of(&o.to_text()) <= 1500, "{}", o.to_text());
        assert_eq!(len(o.get("rules_scope").unwrap()), 1);
        assert_eq!(len(&o.get("desk").unwrap()["rows"]), 8);
        let cut = o.get("cut").unwrap();
        assert_eq!(cut["since"], "history {\"since\":\"m:7\"}", "{cut}");
        assert!(cut.get("desk").is_none(), "{cut}");
    }

    #[test]
    fn what_a_withdrawal_reached_goes_before_the_statement() {
        let mut o = Ordered::new();
        o.push("withdrawn", json!({"said": rows(3), "reached": rows(40)}));
        cut(&mut o, 500, "s-1-aaaa", None);
        let w = o.get("withdrawn").unwrap();
        assert_eq!(len(&w["said"]), 3, "{w}");
        assert!((1..40).contains(&len(&w["reached"])), "{w}");
    }

    #[test]
    fn a_safety_row_outlasts_the_part_it_is_in() {
        let long = "synthetic words ".repeat(20);
        let held = json!({"id": "RL-9", "safety": true, "changed": ["text", "tags"]});
        let mut since = vec![held.clone()];
        since.extend((0..30).map(|i| json!({"id": format!("FT-{i}"), "note": long})));
        let mut o = Ordered::new();
        o.push("rules_scope", json!({"safety": rows(30), "rows": rows(30)}));
        o.push("since", json!({"after": "m:1", "rows": since}));
        cut(&mut o, BUDGET_MIN, "s-1-aaaa", Some(1));
        assert_eq!(
            o.get("since"),
            Some(&json!({"rows": [held]})),
            "{}",
            o.to_text()
        );
        assert_eq!(o.get("rules_scope"), Some(&json!({"safety": rows(30)})));
    }

    #[test]
    fn safety_rules_and_the_job_are_never_cut() {
        let mut o = pack_of(60);
        cut(&mut o, 100, "s-1-aaaa", None); // under what is never cut
        assert_eq!(o.get("rules"), Some(&rows(4)));
        assert_eq!(o.get("work"), Some(&json!({"done_when": rows(6)})));
        assert_eq!(o.get("next"), Some(&json!({"do": "claim"})));
        for part in DROP {
            assert!(o.get(part).is_none(), "{part}: {}", o.to_text());
        }
        assert_eq!(len(o.get("withdrawn").unwrap()), 1);
        assert!(o.get("over_budget").is_some());
    }

    #[test]
    fn safety_rules_retractions_and_the_card_survive_the_smallest_budget() {
        let mut o = pack_of(60);
        o.push("retractions", rows(3));
        o.push("retractions_total", json!(3));
        o.push("rules_scope", json!({"safety": rows(3), "rows": rows(60)}));
        cut(&mut o, BUDGET_MIN, "s-1-aaaa", None);
        assert_eq!(o.get("card"), Some(&json!({"work": "CP-1"})));
        assert_eq!(o.get("rules"), Some(&rows(4)));
        assert_eq!(o.get("rules_scope").unwrap()["safety"], rows(3));
        assert_eq!(o.get("retractions"), Some(&rows(3)));
        assert_eq!(o.get("retractions_total"), Some(&json!(3)));
        assert!(o.get("cut").is_some(), "{}", o.to_text());
    }
}
