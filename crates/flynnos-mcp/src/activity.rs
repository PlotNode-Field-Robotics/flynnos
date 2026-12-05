//! The live activity hook (M-3, #90): wraps tool dispatch and turns every
//! call into `lightcycle` (LIGHTCYCLE) events on [`Core::activity`].
//!
//! What goes into an event is chosen here, and only shape goes in: the tool
//! name and group, ids (item ids, plan ids, receipts, claim ids), op names,
//! counts and timings. Argument and result values never do. The two
//! free-text fields are built as follows:
//! - the summary of a finished call is assembled from counts and ids only;
//! - the message of a failed call is the tool's short error sentence, cut to
//!   size, and withheld whole if it contains any string found under a
//!   Sensitive field name anywhere in the arguments.
//!
//! Turns: see `lightcycle::turn` for the heuristic. The explicit turn
//! key is read from the request `_meta` entry `flynnos/turn` or the HTTP
//! header `x-flynnos-turn`; the session key is the caller's
//! `agent/session` label, plus the MCP session id over HTTP when there is
//! one.

use crate::core::{Core, Ident};
use lightcycle::{CallStart, PlannedOp};
use rmcp::model::{CallToolRequestParams, CallToolResult};
use rmcp::service::{RequestContext, RoleServer};
use serde_json::{Map, Value};

/// The MCP server name used in events.
pub const SERVER: &str = "flynnos";
/// The `_meta` key (and, as `x-flynnos-turn`, the HTTP header) that carries
/// an explicit turn key.
pub const TURN_META: &str = "flynnos/turn";

/// What the transport knows about a call that the core does not.
#[derive(Clone, Debug, Default)]
pub struct CallMeta {
    /// An explicit turn key from the client.
    pub turn: Option<String>,
    /// The MCP session id (HTTP), to tell apart sessions of one agent.
    pub mcp_session: Option<String>,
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
            .filter(|s| id_shaped(s))
            .map(str::to_owned)
    };
    CallMeta {
        turn: req
            .meta
            .as_ref()
            .and_then(from_meta)
            .or_else(|| from_meta(&ctx.meta))
            .or_else(|| header("x-flynnos-turn")),
        mcp_session: header("mcp-session-id"),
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
        "find" | "get" | "history" | "plan" | "apply" | "comment" => "items",
        "claim" | "release" => "claims",
        _ => "other",
    }
}

fn session_key(who: &Ident, meta: &CallMeta) -> String {
    let base = match &who.actor {
        Some(a) => format!("{}/{}", a.agent, a.session),
        None => "anonymous".into(),
    };
    match &meta.mcp_session {
        Some(s) => format!("{base}#{s}"),
        None => base,
    }
}

/// Every string under a Sensitive field name anywhere in `v`.
fn sensitive_strings<S: disc::Store>(core: &Core<S>, v: &Value, out: &mut Vec<String>)
where
    S::Error: std::fmt::Debug,
{
    fn leaves(v: &Value, out: &mut Vec<String>) {
        match v {
            Value::String(s) if !s.is_empty() => out.push(s.clone()),
            Value::Number(n) => out.push(n.to_string()),
            Value::Array(a) => a.iter().for_each(|x| leaves(x, out)),
            Value::Object(o) => o.values().for_each(|x| leaves(x, out)),
            _ => {}
        }
    }
    match v {
        Value::Array(a) => a.iter().for_each(|x| sensitive_strings(core, x, out)),
        Value::Object(o) => {
            for (k, x) in o {
                if core.is_sensitive_name(k) {
                    leaves(x, out);
                } else {
                    sensitive_strings(core, x, out);
                }
            }
        }
        _ => {}
    }
}

/// The ops of a plan call as (group, op, target), from its arguments.
/// Never a field value: targets are ids, handles, `new <kind>` or `where`.
pub fn planned_ops(args: &Map<String, Value>) -> Vec<PlannedOp> {
    let mut out = Vec::new();
    let Some(ops) = args.get("ops").and_then(Value::as_array) else {
        return out;
    };
    for o in ops {
        if o.get("op").and_then(Value::as_str) == Some("for_each") {
            let n = o
                .get("values")
                .and_then(Value::as_array)
                .map_or(1, Vec::len);
            if let Some(t) = o.get("template") {
                for _ in 0..n.min(lightcycle::event::MAX_PLANNED_OPS + 1) {
                    push_op(t, &mut out);
                }
            }
        } else {
            push_op(o, &mut out);
        }
    }
    out
}

fn push_op(o: &Value, out: &mut Vec<PlannedOp>) {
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
        out.extend(
            t.keys()
                .map(|k| mk(if id_shaped(k) { k.clone() } else { "?".into() })),
        );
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
    if let Some(id) = sc.pointer("/mws/object/id").and_then(Value::as_str)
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

fn withhold_if_sensitive(message: &str, secrets: &[String]) -> String {
    if secrets.iter().any(|s| message.contains(s.as_str())) {
        "(message withheld: it contained a sensitive value)".into()
    } else {
        message.to_owned()
    }
}

impl<S: disc::Store> Core<S>
where
    S::Error: std::fmt::Debug,
{
    /// [`Core::call`] with what the transport knows (turn key, MCP
    /// session). Records the call on [`Core::activity`].
    pub fn call_with(
        &self,
        name: &str,
        args: Option<Map<String, Value>>,
        who: &Ident,
        meta: &CallMeta,
    ) -> CallToolResult {
        let session = session_key(who, meta);
        let active = self.activity.start(CallStart {
            session: &session,
            explicit_turn: meta.turn.as_deref(),
            server: SERVER,
            group: group_for(name),
            tool: name,
        });
        let mut secrets = Vec::new();
        let mut planned = Vec::new();
        let mut plan_arg = None;
        if let Some(a) = &args {
            for v in a.values() {
                sensitive_strings(self, v, &mut secrets);
            }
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

        let r = self.dispatch(name, args, who);

        let sc = r.structured_content.clone().unwrap_or(Value::Null);
        let result_bytes = u64::try_from(sc.to_string().len()).unwrap_or(u64::MAX);
        if r.is_error == Some(true) {
            let err = sc.get("error").or_else(|| sc.get("mws"));
            let code = id_or_unknown(err.and_then(|e| e.get("code")));
            let code = if code == "?" {
                "tool_error".into()
            } else {
                code
            };
            let message = err
                .and_then(|e| e.get("message"))
                .and_then(Value::as_str)
                .unwrap_or("");
            active.failed(code, withhold_if_sensitive(message, &secrets));
            return r;
        }
        match name {
            "plan" => {
                let plan_id = id_or_unknown(sc.get("plan_id"));
                let n = planned.len();
                active.plan_ready(plan_id.clone(), planned, 0);
                active.finished(format!("{plan_id}, {n} ops"), result_bytes, false);
            }
            "apply" => {
                let num = |p: &str| {
                    sc.pointer(p)
                        .and_then(Value::as_u64)
                        .map_or(0, |n| u32::try_from(n).unwrap_or(u32::MAX))
                };
                let applied = num("/mws/applied_count");
                let touched = sc.pointer("/mws/items").map(arr_len).unwrap_or_default();
                let receipt = sc
                    .pointer("/data/ledger/receipt")
                    .or_else(|| sc.pointer("/mws/ledger/receipt"))
                    .and_then(Value::as_str)
                    .filter(|s| id_shaped(s))
                    .map(str::to_owned);
                let replayed = sc.pointer("/mws/replayed") == Some(&Value::Bool(true));
                let summary = format!(
                    "{}, {applied} ops, {touched} items{}",
                    receipt.as_deref().unwrap_or("no receipt"),
                    if replayed { ", replayed" } else { "" }
                );
                active.apply_result(plan_arg, applied, touched, receipt, replayed);
                active.finished(summary, result_bytes, true);
            }
            _ => active.finished(summary_of(&sc), result_bytes, false),
        }
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
        let ops = planned_ops(args.as_object().unwrap());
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
    fn groups_for_the_core_tools_and_prefixed_ones() {
        assert_eq!(group_for("brief"), "system");
        assert_eq!(group_for("find"), "items");
        assert_eq!(group_for("release"), "claims");
        assert_eq!(group_for("tickets.close"), "tickets");
        assert_eq!(group_for("logs.tail"), "logs");
        assert_eq!(group_for("mystery"), "other");
    }

    #[test]
    fn a_message_that_holds_a_sensitive_value_is_withheld() {
        let secrets = vec!["S-42".to_owned()];
        assert_eq!(
            withhold_if_sensitive("value S-42 is too long", &secrets),
            "(message withheld: it contained a sensitive value)"
        );
        assert_eq!(
            withhold_if_sensitive("1 problem(s)", &secrets),
            "1 problem(s)"
        );
    }

    #[test]
    fn summaries_carry_counts_and_ids_only() {
        let sc = json!({"rows":[{"title":"secret"}],"counts":{"open":3},"truncated":true,"next_cursor":"abc"});
        assert_eq!(summary_of(&sc), "rows 1, truncated");
        let sc = json!({"mws":{"object":{"type":"claim","id":"cl-3"}},"data":{"items":[1,2]}});
        assert_eq!(summary_of(&sc), "cl-3, items 2");
    }
}
