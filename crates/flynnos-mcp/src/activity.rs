//! The live activity hook (M-3, #90): wraps tool dispatch and turns every
//! call into `lightcycle` (LIGHTCYCLE) events on [`Core::activity`].
//!
//! What goes into an event is chosen here, and only shape goes in: the tool
//! name and group, ids (item ids, plan ids, receipts, claim ids), op names,
//! counts and timings. Argument and result values never do, and no free text
//! from a tool does either:
//! - the summary of a finished call is assembled from counts and ids;
//! - the message of a failed call is a fixed sentence per error code, plus
//!   at most the JSON pointer of the first bad argument, in which every
//!   segment is an index or a name the server itself defines (a tool
//!   argument, a plan-op key or a schema field name); any other segment
//!   becomes `?`.
//!
//! Turns: see `lightcycle::turn` for the heuristic. The explicit turn key is
//! read from the request `_meta` entry `flynnos/turn` or the HTTP header
//! `x-flynnos-turn`. The session key is built from the caller's agent and
//! session names (length-prefixed, so two different pairs never make the
//! same key) plus a hash of the MCP session id over HTTP; the raw MCP
//! session id is never stored.

use crate::core::{Core, Ident};
use lightcycle::event::MAX_PLANNED_OPS;
use lightcycle::{CallStart, PlannedOp};
use rmcp::model::{CallToolRequestParams, CallToolResult};
use rmcp::service::{RequestContext, RoleServer};
use serde_json::{Map, Value};
use std::collections::BTreeSet;

/// The MCP server name used in events.
pub const SERVER: &str = "flynnos";
/// The `_meta` key (and, as `x-flynnos-turn`, the HTTP header) that carries
/// an explicit turn key.
pub const TURN_META: &str = "flynnos/turn";
/// The tool name recorded for a call to a tool the server does not have
/// (the name the client sent is not recorded: it is caller text).
pub const UNKNOWN_TOOL: &str = "(unknown)";

/// What the transport knows about a call that the core does not.
#[derive(Clone, Debug, Default)]
pub struct CallMeta {
    /// An explicit turn key from the client.
    pub turn: Option<String>,
    /// A hash of the MCP session id (HTTP), to tell apart sessions of one
    /// agent. Never the raw id.
    pub mcp_session_hash: Option<u64>,
}

/// Is `s` short and made of id-like characters only?
fn id_shaped(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 48
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-:$/#".contains(&b))
}

fn id_or_unknown(v: Option<&Value>) -> String {
    match v.and_then(Value::as_str) {
        Some(s) if id_shaped(s) => s.to_owned(),
        _ => "?".into(),
    }
}

/// FNV-1a, 64 bit: stable across builds and platforms. Only the hash is
/// kept, never the raw value.
fn hash_of(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// The call metadata from an rmcp request.
pub fn meta_of(req: &CallToolRequestParams, ctx: &RequestContext<RoleServer>) -> CallMeta {
    let from_meta = |m: &rmcp::model::RequestMetaObject| {
        m.0.0
            .get(TURN_META)
            .and_then(Value::as_str)
            .filter(|s| id_shaped(s))
            .map(str::to_owned)
    };
    let header = |n: &str| {
        ctx.extensions
            .get::<http::request::Parts>()
            .and_then(|p| p.headers.get(n))
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    };
    CallMeta {
        turn: req
            .meta
            .as_ref()
            .and_then(from_meta)
            .or_else(|| from_meta(&ctx.meta))
            .or_else(|| header("x-flynnos-turn").filter(|s| id_shaped(s))),
        mcp_session_hash: header("mcp-session-id").map(|s| hash_of(&s)),
    }
}

/// The group of a tool: its prefix when it has one (`items.find`), else the
/// group of the current unprefixed core tools.
pub fn group_for(tool: &str) -> &str {
    if let Some(g) = lightcycle::group_of(tool) {
        return g;
    }
    match tool {
        "brief" => "system",
        "find" | "get" | "history" | "recall" | "plan" | "apply" | "comment" | "upload" => "items",
        "claim" | "release" => "claims",
        "device" | "device_copy" | "home_assistant" | "screen" | "tv" => "devices",
        _ => "other",
    }
}

/// The turn session key. The MCP session hash comes first, so cutting the
/// label for display can never merge two sessions; then length-prefixed
/// names, so `("a/b", "c")` and `("a", "b/c")` differ; `~anonymous` cannot
/// be produced by a named actor.
fn session_key(who: &Ident, meta: &CallMeta) -> String {
    let base = match &who.actor {
        Some(a) => format!(
            "{}:{}/{}:{}",
            a.agent.len(),
            a.agent,
            a.session.len(),
            a.session
        ),
        None => "~anonymous".into(),
    };
    match meta.mcp_session_hash {
        Some(h) => format!("{h:016x}#{base}"),
        None => base,
    }
}

/// The agent name inside a session key built by [`session_key`] (the key may
/// have been cut for length; a name that does not fit is not returned).
pub(crate) fn agent_of_session(key: &str) -> Option<&str> {
    let base = key.split_once('#').map_or(key, |(_, b)| b);
    let (len, rest) = base.split_once(':')?;
    let n: usize = len.parse().ok()?;
    rest.get(..n)
        .filter(|a| rest[n..].starts_with('/') && !a.is_empty())
}

/// How many events `get @activity` returns at most.
pub const ACTIVITY_WINDOW: usize = 150;
/// How many raw events are read from the feed's tail to fill the window
/// (the rest of the ring is never copied).
const ACTIVITY_SCAN: usize = 1000;
/// How many planned ops one `plan` event carries in `get @activity`.
const ACTIVITY_OPS: usize = 20;
/// Room left in the caller's `max_bytes` for the rest of the reply.
const ACTIVITY_SLACK: usize = 1024;

fn activity_event(e: &lightcycle::Event, agent: Option<&str>) -> Value {
    use lightcycle::Kind;
    let mut o = serde_json::json!({
        "seq": e.seq, "t": e.ts_ms,
        "turn": e.turn_id.to_string(), "call": e.call_id.to_string(),
    });
    let m = o.as_object_mut().expect("object");
    let mut put = |k: &str, v: Value| {
        m.insert(k.into(), v);
    };
    match &e.kind {
        Kind::CallStarted { group, tool, .. } => {
            put("k", "start".into());
            put("group", group.as_str().into());
            put("tool", tool.as_str().into());
            if let Some(a) = agent {
                put("agent", a.into());
            }
        }
        Kind::CallFinished {
            ok,
            duration_ms,
            summary,
            result_bytes,
        } => {
            put("k", "done".into());
            put("ok", (*ok).into());
            put("ms", (*duration_ms).into());
            put("summary", summary.as_str().into());
            put("bytes", (*result_bytes).into());
        }
        Kind::CallFailed {
            duration_ms,
            code,
            message,
        } => {
            put("k", "fail".into());
            put("ms", (*duration_ms).into());
            put("code", code.as_str().into());
            put("message", message.as_str().into());
        }
        Kind::PlanReady {
            plan_id,
            ops,
            more_ops,
        } => {
            let kept = ops.len().min(ACTIVITY_OPS);
            let more = u64::from(*more_ops) + (ops.len() - kept) as u64;
            put("k", "plan".into());
            put("plan_id", plan_id.as_str().into());
            put(
                "ops",
                ops.iter()
                    .take(kept)
                    .map(|o| serde_json::json!({"g": o.group, "o": o.op, "t": o.target}))
                    .collect::<Vec<_>>()
                    .into(),
            );
            put("more_ops", more.into());
        }
        Kind::ApplyResult {
            plan_id,
            applied_ops,
            items_touched,
            receipt,
            replayed,
        } => {
            put("k", "apply".into());
            put("plan_id", plan_id.clone().into());
            put("applied", (*applied_ops).into());
            put("items", (*items_touched).into());
            put("receipt", receipt.clone().into());
            put("replayed", (*replayed).into());
        }
    }
    o
}

impl<S: disc::Store> Core<S> {
    /// `get {ids:["@activity"]}`: the newest LIGHTCYCLE events (shape only,
    /// as the feed holds them), oldest first, with the cursor of the last
    /// one. A client that polls this renders the live view and the flight
    /// recorder; it needs no subscription, so it works over ssh stdio too.
    ///
    /// Who sees what: a remote caller (`who.scopes` is Some) sees only its
    /// own agent's events, never another agent's. A local caller (stdio,
    /// the hub socket) sees every agent's except its own. A call that only
    /// reads the feed is never recorded ([`only_reads_the_feed`]), so a
    /// client's polling cannot push other calls out of it. The reply is
    /// cut to `max_bytes` (newest kept, `truncated` set), reads only the
    /// feed's tail, and carries at most [`ACTIVITY_OPS`] ops per plan.
    pub(crate) fn activity_registry(&self, who: &Ident, max_bytes: usize) -> Value {
        let raw = self.activity.tail(ACTIVITY_SCAN);
        let cursor = raw.last().map_or(0, |e| e.seq);
        let own = who.actor.as_ref().map(|a| a.agent.as_str());
        let remote = who.scopes.is_some();
        // the agent of each call, from its start event (a call whose start
        // has left the tail has no known agent)
        let mut agents: std::collections::HashMap<String, Option<&str>> =
            std::collections::HashMap::new();
        for e in &raw {
            if let lightcycle::Kind::CallStarted { session, .. } = &e.kind {
                agents.insert(e.call_id.to_string(), agent_of_session(session));
            }
        }
        let budget = max_bytes.saturating_sub(ACTIVITY_SLACK);
        let mut used = 0usize;
        let mut cut = false;
        let mut newest_first: Vec<Value> = Vec::new();
        for e in raw.iter().rev() {
            let agent = agents.get(&e.call_id.to_string()).copied().flatten();
            let show = if remote {
                own.is_some() && agent == own
            } else {
                own.is_none() || agent != own
            };
            if !show {
                continue;
            }
            if newest_first.len() >= ACTIVITY_WINDOW {
                cut = true;
                break;
            }
            let j = activity_event(e, agent);
            let n = j.to_string().len() + 1;
            if used + n > budget {
                cut = true;
                break;
            }
            used += n;
            newest_first.push(j);
        }
        newest_first.reverse();
        serde_json::json!({
            "feed": "LIGHTCYCLE",
            "epoch": self.activity.epoch(),
            "cursor": cursor,
            "window": ACTIVITY_WINDOW,
            "truncated": cut,
            "events": newest_first,
        })
    }
}

/// Arguments and op keys that hold arrays: only right after one of these is
/// a digit-only pointer segment an index. Anywhere else (a key of
/// `fields`, `filter`, `targets` or the top level) it is caller text.
const ARRAY_ARGS: &[&str] = &[
    "ops", "ids", "queries", "values", "comments", "claims", "kinds", "tags", "links", "files",
];

/// Plan op keys the server defines (for pointer segments).
const OP_KEYS: &[&str] = &[
    "op",
    "id",
    "kind",
    "fields",
    "parent",
    "links",
    "as",
    "set",
    "targets",
    "where",
    "all",
    "values",
    "template",
    "expected_version",
    "resolution",
    "from",
    "to",
    "type",
    "tags",
    "claim",
    "token",
];

impl<S: disc::Store> Core<S>
where
    S::Error: std::fmt::Debug,
{
    /// Every name the server defines that may appear in an argument
    /// pointer: tool argument names, plan-op keys, schema field names.
    fn known_names(&self) -> &BTreeSet<String> {
        self.known_names.get_or_init(|| self.build_known_names())
    }

    fn build_known_names(&self) -> BTreeSet<String> {
        fn props(v: &Value, out: &mut BTreeSet<String>) {
            match v {
                Value::Object(o) => {
                    if let Some(Value::Object(p)) = o.get("properties") {
                        out.extend(p.keys().cloned());
                    }
                    o.values().for_each(|x| props(x, out));
                }
                Value::Array(a) => a.iter().for_each(|x| props(x, out)),
                _ => {}
            }
        }
        let mut out: BTreeSet<String> = OP_KEYS.iter().map(|s| (*s).to_owned()).collect();
        for t in &self.catalog {
            props(&t.schema, &mut out);
        }
        for k in self.store.schema().kinds() {
            out.extend(k.fields.iter().map(|f| f.name.clone()));
        }
        out
    }

    /// The pointer of the first bad argument, with every segment that is not
    /// an index or a known name replaced by `?`.
    fn safe_pointer(&self, err: &Value) -> Option<String> {
        let raw = err
            .get("argument")
            .or_else(|| err.pointer("/argument_errors/0/argument"))
            .or_else(|| err.pointer("/problems/0/path"))
            .and_then(Value::as_str)?;
        let known = self.known_names();
        let segs: Vec<&str> = raw
            .split(['/', '.', '[', ']'])
            .filter(|s| !s.is_empty())
            .collect();
        if segs.is_empty() {
            return None;
        }
        let mut out = String::new();
        let mut prev: Option<&str> = None;
        for s in segs.iter().take(8) {
            out.push('/');
            let digits = s.bytes().all(|b| b.is_ascii_digit());
            let index = digits && s.len() <= 6 && prev.is_some_and(|p| ARRAY_ARGS.contains(&p));
            let ok = if digits { index } else { known.contains(*s) };
            prev = Some(s);
            if ok {
                out.push_str(s);
            } else {
                out.push('?');
            }
        }
        Some(out)
    }

    /// The (code, message) of a failed call: a code from the closed set and
    /// a fixed sentence, never the tool's own text.
    pub fn failure_of(&self, sc: Option<&Value>) -> (String, String) {
        let err = sc.and_then(|v| v.get("error").or_else(|| v.get("mws")));
        let code = err
            .and_then(|e| e.get("code"))
            .and_then(Value::as_str)
            .and_then(|c| crate::result::CODES.iter().find(|k| **k == c))
            .copied()
            .unwrap_or("tool_error");
        let mut message = fixed_sentence(code).to_owned();
        if let Some(p) = err.and_then(|e| self.safe_pointer(e)) {
            message.push_str(" at ");
            message.push_str(&p);
        }
        (code.to_owned(), message)
    }

    /// [`Core::call`] with what the transport knows (turn key, MCP
    /// session). Records the call on [`Core::activity`].
    pub fn call_with(
        &self,
        name: &str,
        args: Option<Map<String, Value>>,
        who: &Ident,
        meta: &CallMeta,
    ) -> CallToolResult {
        let (mut r, note) = self.call_recorded(name, args, who, meta);
        // the drift footer goes on every result, errors included
        self.append_footer(name, who, &note, &mut r);
        r
    }

    fn call_recorded(
        &self,
        name: &str,
        args: Option<Map<String, Value>>,
        who: &Ident,
        meta: &CallMeta,
    ) -> (CallToolResult, crate::gate::CallNote) {
        if !self.knows(name) {
            self.record_unknown_tool(who, meta);
            return self.dispatch(name, args, who);
        }
        if only_reads_the_feed(name, args.as_ref()) {
            return self.dispatch(name, args, who);
        }
        let session = session_key(who, meta);
        let active = self.activity.start(CallStart {
            session: &session,
            explicit_turn: meta.turn.as_deref(),
            server: SERVER,
            group: group_for(name),
            tool: name,
        });
        let mut planned = (Vec::new(), 0);
        let mut plan_arg = None;
        if let Some(a) = &args {
            match name {
                "plan" => planned = planned_ops(a),
                "apply" => {
                    plan_arg = a
                        .get("plan_id")
                        .and_then(Value::as_str)
                        .filter(|s| id_shaped(s))
                        .map(str::to_owned);
                }
                _ => {}
            }
        }

        let (r, mut note) = self.dispatch(name, args, who);

        let sc = r.structured_content.as_ref();
        // the text mirror holds the whole result; its length is the size
        // the client got, without serialising anything again
        let result_bytes: usize = r
            .content
            .iter()
            .filter_map(|c| c.as_text())
            .map(|t| t.text.len())
            .sum();
        let result_bytes = u64::try_from(result_bytes).unwrap_or(u64::MAX);
        if r.is_error == Some(true) {
            let (code, message) = self.failure_of(sc);
            active.failed(code, message);
            return (r, note);
        }
        let at = |p: &str| sc.and_then(|v| v.pointer(p));
        match name {
            "plan" => {
                let plan_id = id_or_unknown(at("/plan_id"));
                let (ops, more) = note.expanded.take().unwrap_or(planned);
                let n = ops.len() as u64 + u64::from(more);
                active.plan_ready(plan_id.clone(), ops, more);
                active.finished(format!("{plan_id}, {n} ops"), result_bytes, false);
            }
            "apply" => {
                let applied = at("/mws/applied_count")
                    .and_then(Value::as_u64)
                    .map_or(0, |n| u32::try_from(n).unwrap_or(u32::MAX));
                let touched = at("/mws/items").map(arr_len).unwrap_or_default();
                let receipt = at("/data/ledger/receipt")
                    .or_else(|| at("/mws/ledger/receipt"))
                    .and_then(Value::as_str)
                    .filter(|s| id_shaped(s))
                    .map(str::to_owned);
                let replayed = at("/mws/replayed") == Some(&Value::Bool(true));
                let summary = format!(
                    "{}, {applied} ops, {touched} items{}",
                    receipt.as_deref().unwrap_or("no receipt"),
                    if replayed { ", replayed" } else { "" }
                );
                active.apply_result(plan_arg, applied, touched, receipt, replayed);
                active.finished(summary, result_bytes, true);
            }
            _ => active.finished(sc.map(summary_of).unwrap_or_default(), result_bytes, false),
        }
        (r, note)
    }

    /// A call to a tool the server does not have, recorded the same way
    /// whether it was refused at the transport (a protocol error) or by the
    /// core (a tool error): tool `(unknown)`, `invalid_argument`.
    pub fn record_unknown_tool(&self, who: &Ident, meta: &CallMeta) {
        let session = session_key(who, meta);
        self.activity
            .start(CallStart {
                session: &session,
                explicit_turn: meta.turn.as_deref(),
                server: SERVER,
                group: "other",
                tool: UNKNOWN_TOOL,
            })
            .failed(
                "invalid_argument".into(),
                "the server has no tool of that name".into(),
            );
    }
}

/// Is this call a poll of the feed: `get` of `@activity` and nothing else?
fn only_reads_the_feed(name: &str, args: Option<&Map<String, Value>>) -> bool {
    name == "get"
        && args
            .and_then(|a| a.get("ids"))
            .and_then(Value::as_array)
            .is_some_and(|ids| !ids.is_empty() && ids.iter().all(|i| i == "@activity"))
}

/// The fixed sentence for an error code.
fn fixed_sentence(code: &str) -> &'static str {
    match code {
        "invalid_argument" => "an argument was refused",
        "not_found" => "an item was not found",
        "conflict" => "something changed since it was read",
        "locked" => "an item is claimed by someone else",
        "stale_generation" => "the claim is stale",
        "claim_expired" => "the claim expired",
        "claim_not_found" => "no such claim",
        "version_required" => "an expected_version is required",
        "idempotency_key_reused" => "the idempotency key was used for a different request",
        "plan_not_found" => "no such plan",
        "plan_expired" => "the plan expired",
        "not_permitted" => "not permitted",
        "read_only" => "the server is read-only",
        "illegal_state" => "not allowed in the current state",
        "cycle" => "the change would make a cycle",
        "cursor_invalid" => "the cursor is not valid",
        "unavailable" => "the server is unavailable",
        "internal_error" => "internal error",
        "too_many" => "too many items",
        "not_supported" => "not supported",
        "payload_too_large" => "the request is too large",
        "orient_required" => "orient with brief first",
        _ => "the tool reported an error",
    }
}

/// The ops of a plan call as (group, op, target), from its arguments, at
/// most [`MAX_PLANNED_OPS`] of them; the rest are counted, not built.
/// Never a field value: targets are ids, handles, `new <kind>` or `where`.
pub fn planned_ops(args: &Map<String, Value>) -> (Vec<PlannedOp>, u32) {
    let mut out = Vec::new();
    let mut more: u64 = 0;
    let Some(ops) = args.get("ops").and_then(Value::as_array) else {
        return (out, 0);
    };
    for o in ops {
        if o.get("op").and_then(Value::as_str) == Some("for_each") {
            let n = o
                .get("values")
                .and_then(Value::as_array)
                .map_or(1, Vec::len);
            if let Some(t) = o.get("template") {
                for i in 0..n {
                    if out.len() >= MAX_PLANNED_OPS {
                        more += op_count(t) * (n - i) as u64;
                        break;
                    }
                    push_op(t, &mut out, &mut more);
                }
            }
        } else if out.len() >= MAX_PLANNED_OPS {
            more += op_count(o);
        } else {
            push_op(o, &mut out, &mut more);
        }
    }
    (out, u32::try_from(more).unwrap_or(u32::MAX))
}

/// How many planned ops one op stands for (one per target).
fn op_count(o: &Value) -> u64 {
    o.get("targets")
        .and_then(Value::as_object)
        .map_or(1, |t| t.len() as u64)
}

fn push_op(o: &Value, out: &mut Vec<PlannedOp>, more: &mut u64) {
    let op = id_or_unknown(o.get("op"));
    let group = if op == "link" || op == "unlink" {
        "links"
    } else {
        "items"
    };
    let mk = |target: String| PlannedOp {
        group: group.into(),
        op: op.clone(),
        target,
    };
    if let Some(t) = o.get("targets").and_then(Value::as_object) {
        for k in t.keys() {
            if out.len() >= MAX_PLANNED_OPS {
                *more += 1;
            } else {
                out.push(mk(if id_shaped(k) { k.clone() } else { "?".into() }));
            }
        }
        return;
    }
    let target = if o.get("where").is_some() {
        "where".into()
    } else if op == "create" {
        match o.get("as") {
            Some(h) => id_or_unknown(Some(h)),
            None => format!("new {}", id_or_unknown(o.get("kind"))),
        }
    } else if o.get("from").is_some() || (o.get("to").is_some() && o.get("id").is_some()) {
        let from = id_or_unknown(o.get("from").or_else(|| o.get("id")));
        format!("{from}->{}", id_or_unknown(o.get("to")))
    } else {
        id_or_unknown(o.get("id"))
    };
    out.push(mk(target));
}

fn arr_len(v: &Value) -> u32 {
    v.as_array()
        .map_or(0, |a| u32::try_from(a.len()).unwrap_or(u32::MAX))
}

/// A summary from counts and ids only: the arrays at the top of the result
/// (`rows 12`), an object id (`cl-3`), and `truncated`.
fn summary_of(sc: &Value) -> String {
    let mut parts: Vec<String> = Vec::new();
    // a one-item write no longer repeats mws.object (FT-640): fall back to
    // its single item
    let one_item = sc
        .pointer("/mws/items")
        .and_then(Value::as_array)
        .filter(|a| a.len() == 1)
        .and_then(|a| a[0].get("id"));
    if let Some(id) = sc
        .pointer("/mws/object/id")
        .or(one_item)
        .and_then(Value::as_str)
        && id_shaped(id)
    {
        parts.push(id.to_owned());
    }
    let body = sc.get("data").filter(|d| d.is_object()).unwrap_or(sc);
    if let Some(o) = body.as_object() {
        for (k, v) in o {
            let plain = k.len() <= 24 && k.bytes().all(|b| b.is_ascii_lowercase() || b == b'_');
            if plain && v.is_array() && parts.len() < 4 {
                parts.push(format!("{k} {}", arr_len(v)));
            }
        }
        if o.get("truncated") == Some(&Value::Bool(true)) {
            parts.push("truncated".into());
        }
    }
    parts.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use flynnos_items::model::Actor;
    use serde_json::json;

    #[test]
    fn plan_ops_become_shapes_never_values() {
        let args = json!({"ops":[
            {"op":"create","kind":"task","fields":{"title":"secret title"}},
            {"op":"create","kind":"epic","as":"$e","fields":{"title":"x"}},
            {"op":"update","id":"FT-5","expected_version":"v:2","set":{"status":"doing"}},
            {"op":"close","targets":{"FT-7":"v:1","FT-8":"v:3"}},
            {"op":"tag","where":{"text":"secret filter"},"tags":["t"]},
            {"op":"link","from":"FT-1","to":"FT-2","type":"blocks"},
            {"op":"for_each","values":["a","b","c"],"template":{"op":"create","kind":"task","parent":"$e","fields":{"title":"Do {value}"}}},
            {"op":"update","id":"not an id!","set":{}}
        ]});
        let (ops, more) = planned_ops(args.as_object().unwrap());
        assert_eq!(more, 0);
        let t: Vec<(&str, &str, &str)> = ops
            .iter()
            .map(|o| (o.group.as_str(), o.op.as_str(), o.target.as_str()))
            .collect();
        assert_eq!(
            t,
            [
                ("items", "create", "new task"),
                ("items", "create", "$e"),
                ("items", "update", "FT-5"),
                ("items", "close", "FT-7"),
                ("items", "close", "FT-8"),
                ("items", "tag", "where"),
                ("links", "link", "FT-1->FT-2"),
                ("items", "create", "new task"),
                ("items", "create", "new task"),
                ("items", "create", "new task"),
                ("items", "update", "?"),
            ]
        );
        assert!(!format!("{ops:?}").contains("secret"));
    }

    #[test]
    fn planned_ops_stop_at_the_bound_and_count_the_rest() {
        let values: Vec<u32> = (0..100_000).collect();
        let targets: Map<String, Value> = (0..300)
            .map(|i| (format!("FT-{i}"), json!("v:1")))
            .collect();
        let args = json!({"ops":[
            {"op":"for_each","values":values,"template":{"op":"create","kind":"task"}},
            {"op":"close","targets":targets},
            {"op":"update","id":"FT-1"}
        ]});
        let (ops, more) = planned_ops(args.as_object().unwrap());
        assert_eq!(ops.len(), MAX_PLANNED_OPS);
        assert_eq!(u64::from(more), 100_000 + 300 + 1 - MAX_PLANNED_OPS as u64);
    }

    #[test]
    fn agent_names_come_out_of_session_keys() {
        assert_eq!(agent_of_session("6:claude/4:main"), Some("claude"));
        assert_eq!(
            agent_of_session("00000000000000ab#6:portal/1:s"),
            Some("portal")
        );
        assert_eq!(agent_of_session("~anonymous"), None);
        assert_eq!(agent_of_session("9:short/1:s"), None);
        // "a/b" as an agent is not confused with agent "a"
        assert_eq!(agent_of_session("3:a/b/1:s"), Some("a/b"));
    }

    #[test]
    fn groups_for_the_core_tools_and_prefixed_ones() {
        assert_eq!(group_for("brief"), "system");
        assert_eq!(group_for("find"), "items");
        assert_eq!(group_for("release"), "claims");
        assert_eq!(group_for("tickets.close"), "tickets");
        assert_eq!(group_for("logs.tail"), "logs");
        assert_eq!(group_for("mystery"), "other");
    }

    #[test]
    fn summaries_carry_counts_and_ids_only() {
        let sc = json!({"rows":[{"title":"secret"}],"counts":{"open":3},"truncated":true,"next_cursor":"abc"});
        assert_eq!(summary_of(&sc), "rows 1, truncated");
        let sc = json!({"mws":{"object":{"type":"claim","id":"cl-3"}},"data":{"items":[1,2]}});
        assert_eq!(summary_of(&sc), "cl-3, items 2");
        // a one-item write without mws.object still names its item (FT-640)
        let sc = json!({"mws":{"items":[{"id":"FT-7","outcome":"applied"}]},"data":{}});
        assert_eq!(summary_of(&sc), "FT-7");
    }

    #[test]
    fn session_keys_do_not_collide_and_hold_no_raw_mcp_id() {
        let w = |a: &str, s: &str| Ident {
            actor: Some(Actor {
                agent: a.into(),
                session: s.into(),
            }),
            door: flynnos_sextant::Door::Local,
            scopes: None,
        };
        let none = CallMeta::default();
        assert_ne!(
            session_key(&w("a/b", "c"), &none),
            session_key(&w("a", "b/c"), &none)
        );
        assert_ne!(
            session_key(
                &Ident {
                    actor: None,
                    door: flynnos_sextant::Door::Local,
                    scopes: None
                },
                &none
            ),
            session_key(&w("anonymous", ""), &none)
        );
        let m = CallMeta {
            turn: None,
            mcp_session_hash: Some(hash_of("raw-mcp-session-SECRET")),
        };
        let k = session_key(&w("a", "s"), &m);
        assert!(!k.contains("SECRET"), "{k}");
        assert_ne!(k, session_key(&w("a", "s"), &none));
    }
}
