//! Narrow doors (FT-452): an allowlist of tools, and of `plan`/`apply` op
//! kinds, for one connection.
//!
//! A forced command in `authorized_keys` names what its key may do:
//!
//! ```text
//! flynnos-mcp --data … --agent periscope --read-only false \
//!   --allow-tools brief,get,comment,plan,apply --allow-ops link
//! ```
//!
//! The stdio client sends the list in its hello, the ledger service attaches
//! it to that client's core, and every tool call is checked in dispatch,
//! before any handler and so before TRON. A refused call is answered
//! `not_permitted` (saying what the door allows), and it is logged the way
//! every refused call is (one `mcp` line on the log feed: tool, agent, code).
//! A service too old to know the list never acknowledges it, and the client
//! then refuses to run, so a narrow door never silently opens wide.
//!
//! - A tool not in `--allow-tools` is refused.
//! - `plan` and `apply` need `--allow-ops`: every `op` in their `ops`
//!   (nested ones too, such as a `for_each` template) must be listed.
//! - `apply` with a `plan_id` takes only a plan this connection made (or the
//!   re-plan a conflict handed back to it), since a stored plan's ops are
//!   checked when it is planned.

use serde_json::{Map, Value, json};
use std::collections::{BTreeSet, VecDeque};
use std::sync::Mutex;

/// Plan ids one connection remembers (oldest dropped first).
pub const KEEP_PLANS: usize = 64;
/// The longest op name accepted in `--allow-ops`.
const MAX_OP_NAME: usize = 32;

/// What a narrow door allows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AllowSpec {
    pub tools: BTreeSet<String>,
    /// Op kinds for `plan` and `apply` (empty when neither is allowed).
    pub ops: BTreeSet<String>,
}

fn split(list: &str) -> Vec<String> {
    list.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// A name from a client or a command line, safe to quote in an error.
fn clean_name(s: &str) -> String {
    s.chars()
        .take(48)
        .map(|c| if c.is_ascii_graphic() { c } else { '?' })
        .collect()
}

fn ok_op(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= MAX_OP_NAME
        && s.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
}

impl AllowSpec {
    /// From `--allow-tools` and `--allow-ops` (comma-separated). Every tool
    /// must be one the server has; `plan` or `apply` need `--allow-ops`, and
    /// `--allow-ops` needs one of them.
    pub fn parse(tools: &str, ops: Option<&str>) -> Result<AllowSpec, String> {
        Self::build(split(tools), ops.map(split))
    }

    fn build(tools: Vec<String>, ops: Option<Vec<String>>) -> Result<AllowSpec, String> {
        let known: Vec<&str> = crate::tools::catalog().iter().map(|t| t.name).collect();
        if tools.is_empty() {
            return Err("--allow-tools needs at least one tool".into());
        }
        for t in &tools {
            if !known.contains(&t.as_str()) {
                return Err(format!(
                    "--allow-tools: {} is not a tool; tools: {}",
                    clean_name(t),
                    known.join(", ")
                ));
            }
        }
        let tools: BTreeSet<String> = tools.into_iter().collect();
        let writes_ops = tools.contains("plan") || tools.contains("apply");
        let ops: BTreeSet<String> = match ops {
            None if writes_ops => {
                return Err(
                    "--allow-tools with plan or apply needs --allow-ops (the op kinds they may carry, e.g. link)"
                        .into(),
                );
            }
            None => BTreeSet::new(),
            Some(_) if !writes_ops => {
                return Err("--allow-ops needs plan or apply in --allow-tools".into());
            }
            Some(list) => {
                if list.is_empty() {
                    return Err("--allow-ops needs at least one op kind".into());
                }
                for o in &list {
                    if !ok_op(o) {
                        return Err(format!(
                            "--allow-ops: {} is not an op kind (lower-case letters and _)",
                            clean_name(o)
                        ));
                    }
                }
                list.into_iter().collect()
            }
        };
        Ok(AllowSpec { tools, ops })
    }

    /// For the hello line.
    pub fn to_json(&self) -> Value {
        json!({"tools": self.tools, "ops": self.ops})
    }

    /// From a hello line, checked again (the service trusts no client's
    /// list it cannot read).
    pub fn from_json(v: &Value) -> Result<AllowSpec, String> {
        let list = |k: &str| -> Result<Vec<String>, String> {
            v[k].as_array()
                .ok_or_else(|| format!("allow.{k} must be a list"))?
                .iter()
                .map(|x| {
                    x.as_str()
                        .map(str::to_string)
                        .ok_or_else(|| format!("allow.{k} must be a list of names"))
                })
                .collect()
        };
        let tools = list("tools")?;
        let ops = list("ops")?;
        let writes = tools.iter().any(|t| t == "plan" || t == "apply");
        Self::build(tools, writes.then_some(ops)).map_err(|e| format!("allow: {e}"))
    }

    fn list(set: &BTreeSet<String>) -> String {
        set.iter().cloned().collect::<Vec<_>>().join(", ")
    }
}

/// Every `op` named anywhere inside `v` (nested templates included).
fn ops_in(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::Object(m) => {
            if let Some(op) = m.get("op") {
                out.push(op.as_str().unwrap_or("?").to_string());
            }
            for x in m.values() {
                ops_in(x, out);
            }
        }
        Value::Array(a) => a.iter().for_each(|x| ops_in(x, out)),
        _ => {}
    }
}

/// Every `plan_id` string anywhere inside `v`.
fn plan_ids_in(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::Object(m) => {
            for (k, x) in m {
                match x {
                    Value::String(s) if k == "plan_id" => out.push(s.clone()),
                    _ => plan_ids_in(x, out),
                }
            }
        }
        Value::Array(a) => a.iter().for_each(|x| plan_ids_in(x, out)),
        _ => {}
    }
}

/// One connection's narrow door: the list, and the plans it made.
#[derive(Debug)]
pub struct DoorAllow {
    spec: AllowSpec,
    plans: Mutex<VecDeque<String>>,
}

impl DoorAllow {
    pub fn new(spec: AllowSpec) -> DoorAllow {
        DoorAllow {
            spec,
            plans: Mutex::new(VecDeque::new()),
        }
    }

    pub fn spec(&self) -> &AllowSpec {
        &self.spec
    }

    /// Whether `tools/list` shows this tool.
    pub fn lists(&self, tool: &str) -> bool {
        self.spec.tools.contains(tool)
    }

    fn knows_plan(&self, id: &str) -> bool {
        self.plans
            .lock()
            .map(|p| p.iter().any(|x| x == id))
            .unwrap_or(false)
    }

    /// May this call go ahead? The error says what the door allows.
    pub fn check(&self, tool: &str, args: Option<&Map<String, Value>>) -> Result<(), String> {
        if !self.spec.tools.contains(tool) {
            return Err(format!(
                "this door allows only the tools {}; {} is not one of them; nothing was done",
                AllowSpec::list(&self.spec.tools),
                clean_name(tool)
            ));
        }
        if tool != "plan" && tool != "apply" {
            return Ok(());
        }
        let empty = Map::new();
        let args = args.unwrap_or(&empty);
        let mut ops = Vec::new();
        if let Some(o) = args.get("ops") {
            ops_in(o, &mut ops);
        }
        if let Some(bad) = ops.iter().find(|o| !self.spec.ops.contains(o.as_str())) {
            return Err(format!(
                "this door allows only the ops {} in plan and apply; {} is not one of them; nothing was done",
                AllowSpec::list(&self.spec.ops),
                clean_name(bad)
            ));
        }
        if tool == "apply"
            && let Some(id) = args.get("plan_id")
            && !id.as_str().is_some_and(|i| self.knows_plan(i))
        {
            return Err(
                "this door applies only a plan it made itself on this connection; plan the ops first; nothing was done"
                    .into(),
            );
        }
        Ok(())
    }

    /// After a `plan` or `apply` ran: remember the plan ids its reply
    /// hands out (a plan, or the re-plan of a conflict).
    pub fn note(&self, tool: &str, reply: Option<&Value>) {
        if tool != "plan" && tool != "apply" {
            return;
        }
        let mut ids = Vec::new();
        if let Some(r) = reply {
            plan_ids_in(r, &mut ids);
        }
        if let Ok(mut p) = self.plans.lock() {
            for id in ids {
                if !p.contains(&id) {
                    p.push_back(id);
                }
            }
            while p.len() > KEEP_PLANS {
                p.pop_front();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn periscope() -> DoorAllow {
        DoorAllow::new(AllowSpec::parse("brief, get,comment,plan,apply", Some("link")).unwrap())
    }

    fn args(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn lists_are_checked_at_start() {
        let s = AllowSpec::parse("get,find", None).unwrap();
        assert!(s.ops.is_empty());
        for (tools, ops, says) in [
            ("", None, "at least one tool"),
            ("get,delete", None, "delete is not a tool"),
            ("get,plan", None, "needs --allow-ops"),
            ("get", Some("link"), "needs plan or apply"),
            ("apply", Some(""), "at least one op kind"),
            ("apply", Some("link,Close"), "Close is not an op kind"),
        ] {
            let e = AllowSpec::parse(tools, ops).unwrap_err();
            assert!(e.contains(says), "{tools} {ops:?}: {e}");
        }
    }

    #[test]
    fn the_hello_form_round_trips_and_is_checked_again() {
        let s = AllowSpec::parse("comment,plan,apply", Some("link,comment")).unwrap();
        assert_eq!(AllowSpec::from_json(&s.to_json()), Ok(s));
        assert!(AllowSpec::from_json(&json!({"tools": ["nope"], "ops": []})).is_err());
        assert!(AllowSpec::from_json(&json!({"tools": ["plan"], "ops": []})).is_err());
        assert!(AllowSpec::from_json(&json!({"tools": "get", "ops": []})).is_err());
        assert!(AllowSpec::from_json(&json!({"tools": ["get"]})).is_err());
    }

    #[test]
    fn only_listed_tools_and_ops_pass() {
        let d = periscope();
        assert!(d.check("get", None).is_ok());
        let e = d.check("claim", None).unwrap_err();
        assert!(
            e.contains("only the tools apply, brief, comment, get, plan"),
            "{e}"
        );
        assert!(e.contains("claim is not one of them"));
        let link = args(
            json!({"ops": [{"op": "link", "from": "FT-1", "type": "references", "to": "gh:a/b#1"}]}),
        );
        assert!(d.check("plan", Some(&link)).is_ok());
        for bad in [
            json!({"ops": [{"op": "close", "id": "FT-1"}]}),
            json!({"ops": [{"op": "link"}, {"op": "update", "id": "FT-1"}]}),
            json!({"ops": [{"op": "for_each", "values": [1], "template": {"op": "link"}}]}),
            json!({"ops": [{"op": "link", "x": {"op": "void"}}]}),
            json!({"ops": [{"op": 7}]}),
        ] {
            let e = d.check("plan", Some(&args(bad.clone()))).unwrap_err();
            assert!(e.contains("only the ops link"), "{bad}: {e}");
            assert!(d.check("apply", Some(&args(bad))).is_err());
        }
    }

    #[test]
    fn apply_takes_only_this_connections_plans() {
        let d = periscope();
        let apply = args(json!({"plan_id": "pl-9", "idempotency_key": "k-12345678"}));
        let e = d.check("apply", Some(&apply)).unwrap_err();
        assert!(e.contains("a plan it made itself"), "{e}");
        // a reply of another tool hands out nothing
        d.note("get", Some(&json!({"plan_id": "pl-9"})));
        assert!(d.check("apply", Some(&apply)).is_err());
        d.note(
            "plan",
            Some(&json!({"plan_id": "pl-9", "next_call": {"arguments": {"plan_id": "pl-9"}}})),
        );
        assert!(d.check("apply", Some(&apply)).is_ok());
        // a conflict's re-plan, from an apply reply
        d.note(
            "apply",
            Some(&json!({"error": {"replan": {"plan_id": "pl-10"}}})),
        );
        assert!(
            d.check("apply", Some(&args(json!({"plan_id": "pl-10"}))))
                .is_ok()
        );
        assert!(
            d.check("apply", Some(&args(json!({"plan_id": 9}))))
                .is_err()
        );
        // bounded
        for i in 0..KEEP_PLANS {
            d.note("plan", Some(&json!({"plan_id": format!("pl-x{i}")})));
        }
        assert!(
            d.check("apply", Some(&apply)).is_err(),
            "the oldest is forgotten"
        );
        // inline ops are checked like a plan's
        assert!(
            d.check(
                "apply",
                Some(&args(json!({"ops": [{"op": "capture", "subject": "x"}]})))
            )
            .is_err()
        );
    }
}
