//! Narrow doors (FT-452): an allowlist of tools, and of `plan`/`apply` op
//! kinds, for one connection.
//!
//! A forced command in `authorized_keys` names what its key may do:
//!
//! ```text
//! restrict,from="127.0.0.1",command="flynnos-mcp --data … --agent periscope \
//!   --read-only false --allow-tools brief,get,comment,plan,apply --allow-ops link" <key>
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
//! - `plan` and `apply` need `--allow-ops`: each op's `op` (and a
//!   `for_each` template's) must be listed.
//! - `create`, `update`, `reopen`, `close` and `void` may be narrowed
//!   further (FT-1357) with `--limit`; the syntax is [`LIMIT_SYNTAX`], written
//!   once below. Without a limit an op is as wide as it always was.
//! - `apply` with a `plan_id` takes only a plan this connection made with
//!   `plan` (its ops were checked then); `release_after` needs `release`.
//! - `resources/read` follows the tools: stored files and page views need
//!   `get`, the orientation card needs `brief`.
//!
//! The list rides on the forced command, so it holds only while the key
//! cannot reach the hub some other way: every narrow key's line must start
//! with `restrict` (no port or socket forwarding, no shell).

use serde_json::{Map, Value, json};
use std::collections::{BTreeSet, VecDeque};
use std::sync::Mutex;

/// Plan ids one connection remembers (oldest dropped first).
pub const KEEP_PLANS: usize = 64;

/// What a narrow door allows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AllowSpec {
    pub tools: BTreeSet<String>,
    /// Op kinds for `plan` and `apply` (empty when neither is allowed).
    pub ops: BTreeSet<String>,
    /// Narrower rules for `create`, `reopen` and `update` (FT-1357). Empty
    /// by default: an op kind that is listed with no limit stays as wide as
    /// it always was.
    pub limits: Limits,
}

/// The one place the limit syntax lives (FT-1357). A limit is one rule for
/// one operation of `plan`/`apply`, written `--limit OP:ATTR[:ATTR...]`
/// (repeat the flag for more operations), where each `ATTR` is `name=value`
/// and values that are lists are joined with `+`:
///
/// - `kind=K`: for `create`, the only kind it may make; for an operation on
///   an existing item, the kind the target must have.
/// - `category=C`: `create` only, the only category.
/// - `fields=F+G`: the fields a `create` may carry beyond `op`, `kind` and
///   `category`, or the fields an `update` may `set`.
/// - `tag=T`: the target must carry this tag.
/// - `by=A`: the target must have been created by this agent.
///
/// Operations that can be limited: `create`, and `update`, `reopen`,
/// `close` and `void` (these act on one item by `id`: a `where` selection
/// is refused, and the target is looked up by the door's own server and
/// must match `kind`, `tag` and `by`). An operation with no limit is as wide
/// as `--allow-ops` makes it. Examples:
///
/// ```text
/// --limit create:kind=bug:category=flynnos.ci:fields=subject+body+tags+priority+parent
/// --limit reopen:tag=periscope:by=periscope
/// --limit update:fields=status+waiting_on+prs
/// --limit close:kind=question:by=updater
/// ```
pub const LIMIT_SYNTAX: &str = "OP:name=value[:name=value...] with name one of kind, category, fields (joined with +), tag, by; OP one of create, update, reopen, close, void";

/// The operations a limit can name, and the top-level keys each may carry
/// besides the rule's `fields`.
const LIMITABLE: &[(&str, &[&str])] = &[
    ("create", &["op", "kind", "category"]),
    ("update", &["op", "id", "expected_version", "set", "note"]),
    ("reopen", &["op", "id", "expected_version", "note"]),
    (
        "close",
        &["op", "id", "expected_version", "note", "resolution"],
    ),
    ("void", &["op", "id", "expected_version", "note"]),
];

/// One operation's rule.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OpRule {
    pub kind: Option<String>,
    pub category: Option<String>,
    pub fields: Option<BTreeSet<String>>,
    pub tag: Option<String>,
    pub by: Option<String>,
}

/// The limits of one door: operation -> rule. Empty means no limits.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Limits(pub std::collections::BTreeMap<String, OpRule>);

impl Limits {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Parse one `--limit` value (see [`LIMIT_SYNTAX`]).
    fn add(&mut self, text: &str) -> Result<(), String> {
        let bad = |why: &str| format!("--limit {}: {why}; syntax {LIMIT_SYNTAX}", clean_name(text));
        let mut parts = text.split(':');
        let op = parts.next().unwrap_or("");
        let Some((_, allowed)) = LIMITABLE.iter().find(|(o, _)| *o == op) else {
            return Err(bad("that operation cannot be limited"));
        };
        if self.0.contains_key(op) {
            return Err(bad("the operation is limited twice"));
        }
        let mut r = OpRule::default();
        let mut any = false;
        for a in parts {
            let (name, val) = a
                .split_once('=')
                .ok_or_else(|| bad("each part is name=value"))?;
            let one = |v: &str| {
                if plain_word(v) {
                    Ok(v.to_string())
                } else {
                    Err(bad("names use letters, digits, . _ - only"))
                }
            };
            let dup = |set: bool| {
                if set {
                    Err(bad(&format!("{name} is given twice")))
                } else {
                    Ok(())
                }
            };
            match name {
                "kind" => {
                    dup(r.kind.is_some())?;
                    r.kind = Some(one(val)?);
                }
                "category" if op == "create" => {
                    dup(r.category.is_some())?;
                    r.category = Some(one(val)?);
                }
                "fields" if op == "create" || op == "update" => {
                    dup(r.fields.is_some())?;
                    r.fields = Some(
                        val.split('+')
                            .map(&one)
                            .collect::<Result<BTreeSet<_>, _>>()?,
                    );
                }
                "tag" | "by" if op != "create" => {
                    let slot = if name == "tag" { &mut r.tag } else { &mut r.by };
                    dup(slot.is_some())?;
                    *slot = Some(one(val)?);
                }
                _ => return Err(bad(&format!("{name} does not apply to {op}"))),
            }
            any = true;
        }
        if !any {
            return Err(bad("give at least one rule"));
        }
        if op == "create" && (r.kind.is_none() || r.category.is_none() || r.fields.is_none()) {
            return Err(bad("create needs kind, category and fields"));
        }
        if op == "update" && r.fields.is_none() {
            return Err(bad("update needs fields"));
        }
        let _ = allowed;
        self.0.insert(op.to_string(), r);
        Ok(())
    }

    /// The flag values that make these limits (the hello form).
    pub fn to_flags(&self) -> Vec<String> {
        self.0
            .iter()
            .map(|(op, r)| {
                let mut s = op.clone();
                for (n, v) in [
                    ("kind", r.kind.clone()),
                    ("category", r.category.clone()),
                    (
                        "fields",
                        r.fields
                            .as_ref()
                            .map(|f| f.iter().cloned().collect::<Vec<_>>().join("+")),
                    ),
                    ("tag", r.tag.clone()),
                    ("by", r.by.clone()),
                ] {
                    if let Some(v) = v {
                        s.push_str(&format!(":{n}={v}"));
                    }
                }
                s
            })
            .collect()
    }
}

/// What a limited operation on an existing item needs to know about it:
/// its kind, tags and the agent that created it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemFacts {
    pub kind: String,
    pub tags: Vec<String>,
    pub created_by: String,
}

fn plain_word(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 48
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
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

/// Op kinds a door may list: the planner's own, TRON's, and the ones the
/// server handles itself (`comment`, `mark_seen`, `device`). Plugin ops
/// cannot be listed yet.
pub fn known_ops() -> Vec<&'static str> {
    let mut v: Vec<&'static str> = flynnos_items::gem::OPS.iter().map(|(n, _)| *n).collect();
    for o in flynnos_tron::plugin::CORE_OPS
        .iter()
        .chain(flynnos_tron::plugin::KERNEL_OPS)
        .chain(&["comment", "mark_seen", "device"])
    {
        if !v.contains(o) {
            v.push(o);
        }
    }
    v
}

impl AllowSpec {
    /// From `--allow-tools` and `--allow-ops` (comma-separated). Every tool
    /// must be one the server has and every op one it knows; `plan` or
    /// `apply` need `--allow-ops`, and `--allow-ops` needs one of them.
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
                let known = known_ops();
                for o in &list {
                    if !known.contains(&o.as_str()) {
                        return Err(format!(
                            "--allow-ops: {} is not an op kind; ops: {}",
                            clean_name(o),
                            known.join(", ")
                        ));
                    }
                }
                list.into_iter().collect()
            }
        };
        Ok(AllowSpec {
            tools,
            ops,
            limits: Limits::default(),
        })
    }

    /// Add limits from `--limit` values (see [`LIMIT_SYNTAX`]); each
    /// operation limited must be in `--allow-ops`.
    pub fn with_limits(mut self, flags: &[String]) -> Result<AllowSpec, String> {
        for f in flags {
            self.limits.add(f)?;
        }
        for op in self.limits.0.keys() {
            if !self.ops.contains(op) {
                return Err(format!("--limit {op}: {op} is not in --allow-ops"));
            }
        }
        Ok(self)
    }

    /// For the hello line.
    pub fn to_json(&self) -> Value {
        let mut v = json!({"tools": self.tools, "ops": self.ops});
        if !self.limits.is_empty() {
            v["limits"] = json!(self.limits.to_flags());
        }
        v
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
        let spec = Self::build(tools, writes.then_some(ops)).map_err(|e| format!("allow: {e}"))?;
        let Some(l) = v.get("limits") else {
            return Ok(spec);
        };
        let flags: Vec<String> = l
            .as_array()
            .ok_or("allow: limits must be a list")?
            .iter()
            .map(|x| {
                x.as_str()
                    .map(str::to_string)
                    .ok_or_else(|| "allow: limits must be a list of text".to_string())
            })
            .collect::<Result<_, _>>()?;
        spec.with_limits(&flags).map_err(|e| format!("allow: {e}"))
    }

    fn list(set: &BTreeSet<String>) -> String {
        set.iter().cloned().collect::<Vec<_>>().join(", ")
    }
}

/// The op kinds of a call's `ops`: each op's own `op`, and a `for_each`'s
/// template (and its template, and so on). Data inside an op (a link's
/// `meta` or `anchor`) is never read as an op. A value that is not a list,
/// or an op without a string `op`, gives `?`, which no door allows.
fn ops_in(ops: &Value, out: &mut Vec<String>) {
    let Some(list) = ops.as_array() else {
        out.push("?".into());
        return;
    };
    for o in list {
        let mut cur = o;
        loop {
            let name = cur.get("op").and_then(Value::as_str).unwrap_or("?");
            out.push(name.to_string());
            match (name, cur.get("template")) {
                ("for_each", Some(t)) => cur = t,
                _ => break,
            }
        }
    }
}

/// Each op of a call's `ops` as a value, `for_each` templates included.
fn op_values<'a>(ops: &'a Value, out: &mut Vec<&'a Value>) {
    for o in ops.as_array().into_iter().flatten() {
        let mut cur = o;
        loop {
            out.push(cur);
            match (cur.get("op").and_then(Value::as_str), cur.get("template")) {
                (Some("for_each"), Some(t)) => cur = t,
                _ => break,
            }
        }
    }
}

/// The tools the scoped remote profile lists (FT-138, F-061.2): the reads,
/// `comment`, and `apply` limited to [`REMOTE_SCOPED_OPS`].
pub const REMOTE_SCOPED_TOOLS: &str = "brief,find,get,history,comment,apply";
/// The only op kinds the scoped remote profile lets `apply` carry.
pub const REMOTE_SCOPED_OPS: &str = "capture";

/// One connection's narrow door: the list, and the plans it made.
#[derive(Debug)]
pub struct DoorAllow {
    spec: AllowSpec,
    plans: Mutex<VecDeque<String>>,
    /// The scoped remote profile: a refusal is `not_on_this_door` and points
    /// at the SSH door, instead of a plain `not_permitted`.
    ssh_elsewhere: bool,
}

impl DoorAllow {
    pub fn new(spec: AllowSpec) -> DoorAllow {
        DoorAllow {
            spec,
            plans: Mutex::new(VecDeque::new()),
            ssh_elsewhere: false,
        }
    }

    /// The scoped profile of the remote door: [`REMOTE_SCOPED_TOOLS`] and
    /// [`REMOTE_SCOPED_OPS`]. What it refuses lives on the SSH door.
    pub fn remote_scoped() -> DoorAllow {
        let spec = AllowSpec::parse(REMOTE_SCOPED_TOOLS, Some(REMOTE_SCOPED_OPS))
            .expect("the scoped remote profile names real tools and ops");
        DoorAllow {
            ssh_elsewhere: true,
            ..DoorAllow::new(spec)
        }
    }

    /// A fresh copy for another connection (an empty plan list).
    pub fn renewed(&self) -> DoorAllow {
        DoorAllow {
            spec: self.spec.clone(),
            plans: Mutex::new(VecDeque::new()),
            ssh_elsewhere: self.ssh_elsewhere,
        }
    }

    /// Does a refusal say "not on this door" (and point at SSH)?
    pub fn ssh_elsewhere(&self) -> bool {
        self.ssh_elsewhere
    }

    pub fn spec(&self) -> &AllowSpec {
        &self.spec
    }

    /// Whether `tools/list` shows this tool.
    pub fn lists(&self, tool: &str) -> bool {
        self.spec.tools.contains(tool)
    }

    fn lead(&self) -> &'static str {
        if self.ssh_elsewhere {
            "not on this door: the remote connector "
        } else {
            "this door "
        }
    }

    fn tail(&self) -> &'static str {
        if self.ssh_elsewhere {
            " (it is on the SSH door)"
        } else {
            ""
        }
    }

    fn knows_plan(&self, id: &str) -> bool {
        self.plans
            .lock()
            .map(|p| p.iter().any(|x| x == id))
            .unwrap_or(false)
    }

    /// [`DoorAllow::check_with`] for a door that cannot look tickets up: a
    /// limited `reopen` is refused.
    pub fn check(&self, tool: &str, args: Option<&Map<String, Value>>) -> Result<(), String> {
        self.check_with(tool, args, &|_| None)
    }

    /// The limit (FT-1357) of one op, on top of its name being listed.
    fn check_limits(
        &self,
        op: &Value,
        facts: &dyn Fn(&str) -> Option<ItemFacts>,
    ) -> Result<(), String> {
        let Some(name) = op.get("op").and_then(Value::as_str) else {
            return Ok(());
        };
        let Some(rule) = self.spec.limits.0.get(name) else {
            return Ok(());
        };
        let refuse = |why: String| {
            Err(format!(
                "{}limits {name}: {why}; nothing was done",
                self.lead()
            ))
        };
        let base = LIMITABLE
            .iter()
            .find(|(o, _)| *o == name)
            .map_or(&[][..], |(_, k)| *k);
        let extra = if name == "create" {
            rule.fields.as_ref()
        } else {
            None
        };
        if let Some(k) =
            op.as_object().into_iter().flat_map(|m| m.keys()).find(|k| {
                !base.contains(&k.as_str()) && !extra.is_some_and(|e| e.contains(k.as_str()))
            })
        {
            return refuse(format!("the field {} is not allowed", clean_name(k)));
        }
        let text = |k: &str| op.get(k).and_then(Value::as_str);
        if name == "create" {
            if text("kind") != rule.kind.as_deref() || text("category") != rule.category.as_deref()
            {
                return refuse(format!(
                    "only kind {} in category {}",
                    rule.kind.as_deref().unwrap_or("?"),
                    rule.category.as_deref().unwrap_or("?")
                ));
            }
            return Ok(());
        }
        // an operation on an existing item: one item by id, which the door's
        // own server looks up
        let Some(id) = text("id") else {
            return refuse("it must name one item by its id".into());
        };
        if name == "update" {
            let fields = rule.fields.as_ref();
            let ok = op
                .get("set")
                .and_then(Value::as_object)
                .is_some_and(|m| fields.is_some_and(|f| m.keys().all(|k| f.contains(k))));
            if !ok {
                return refuse(format!(
                    "it may set only {}",
                    fields.map_or(String::new(), |f| f
                        .iter()
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(", "))
                ));
            }
        }
        if rule.kind.is_none() && rule.tag.is_none() && rule.by.is_none() {
            return Ok(());
        }
        let Some(f) = facts(id) else {
            return refuse("the item is not one this door may act on".into());
        };
        let kind_ok = rule.kind.as_ref().is_none_or(|k| *k == f.kind);
        let tag_ok = rule.tag.as_ref().is_none_or(|t| f.tags.contains(t));
        let by_ok = rule.by.as_ref().is_none_or(|b| *b == f.created_by);
        if !(kind_ok && tag_ok && by_ok) {
            return refuse("the item is not one this door may act on".into());
        }
        Ok(())
    }

    /// May this call go ahead? The error says what the door allows. `facts`
    /// looks a ticket up by id for a limited `reopen`.
    pub fn check_with(
        &self,
        tool: &str,
        args: Option<&Map<String, Value>>,
        facts: &dyn Fn(&str) -> Option<ItemFacts>,
    ) -> Result<(), String> {
        if !self.spec.tools.contains(tool) {
            return Err(format!(
                "{}allows only the tools {}; {} is not one of them{}; nothing was done",
                self.lead(),
                AllowSpec::list(&self.spec.tools),
                clean_name(tool),
                self.tail()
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
                "{}allows only the ops {} in plan and apply; {} is not one of them{}; nothing was done",
                self.lead(),
                AllowSpec::list(&self.spec.ops),
                clean_name(bad),
                self.tail()
            ));
        }
        if !self.spec.limits.is_empty() {
            let mut all = Vec::new();
            if let Some(o) = args.get("ops") {
                op_values(o, &mut all);
            }
            for op in all {
                self.check_limits(op, facts)?;
            }
        }
        if tool == "apply"
            && let Some(id) = args.get("plan_id")
            && !id.as_str().is_some_and(|i| self.knows_plan(i))
        {
            return Err(if self.ssh_elsewhere {
                "not on this door: the remote connector applies no plans (plan is on the SSH door); nothing was done"
                    .into()
            } else {
                "this door applies only a plan it made itself on this connection; plan the ops first; nothing was done"
                    .into()
            });
        }
        if args
            .get("release_after")
            .is_some_and(|v| v != &Value::Bool(false))
            && !self.spec.tools.contains("release")
        {
            return Err(format!(
                "{}does not allow release, so apply cannot release_after{}; nothing was done",
                self.lead(),
                self.tail()
            ));
        }
        Ok(())
    }

    /// May this connection read a resource? Stored files and page views are
    /// reads like `get`; the orientation card is `brief`'s.
    pub fn check_read(&self, is_card: bool) -> Result<(), String> {
        let need = if is_card { "brief" } else { "get" };
        if self.spec.tools.contains(need) {
            Ok(())
        } else {
            Err(format!(
                "{}allows only the tools {}; reading this resource needs {need}{}",
                self.lead(),
                AllowSpec::list(&self.spec.tools),
                self.tail()
            ))
        }
    }

    /// After a call ran: a successful `plan` hands out its `plan_id`, which
    /// this connection may then apply. Nothing else is trusted (a reply can
    /// echo text the caller sent).
    pub fn note(&self, tool: &str, is_error: bool, reply: Option<&Value>) {
        if tool != "plan" || is_error {
            return;
        }
        let Some(id) = reply.and_then(|r| r.get("plan_id")).and_then(Value::as_str) else {
            return;
        };
        if let Ok(mut p) = self.plans.lock() {
            if !p.iter().any(|x| x == id) {
                p.push_back(id.to_string());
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
        assert!(AllowSpec::parse("apply", Some("link,comment,undo,for_each,mark_seen")).is_ok());
        for (tools, ops, says) in [
            ("", None, "at least one tool"),
            ("get,delete", None, "delete is not a tool"),
            ("get,plan", None, "needs --allow-ops"),
            ("get", Some("link"), "needs plan or apply"),
            ("apply", Some(""), "at least one op kind"),
            ("apply", Some("link,Close"), "Close is not an op kind"),
            ("apply", Some("link,lnik"), "lnik is not an op kind"),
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
        // data inside an op is not an op
        let meta = args(
            json!({"ops": [{"op": "link", "from": "FT-1", "type": "references",
                                        "to": "gh:a/b#1", "meta": {"op": "close"}}]}),
        );
        assert!(d.check("plan", Some(&meta)).is_ok());
        for bad in [
            json!({"ops": [{"op": "close", "id": "FT-1"}]}),
            json!({"ops": [{"op": "link"}, {"op": "update", "id": "FT-1"}]}),
            json!({"ops": [{"op": "for_each", "values": [1], "template": {"op": "link"}}]}),
            json!({"ops": [{"op": 7}]}),
            json!({"ops": {"op": "link"}}),
        ] {
            let e = d.check("plan", Some(&args(bad.clone()))).unwrap_err();
            assert!(e.contains("only the ops link"), "{bad}: {e}");
            assert!(d.check("apply", Some(&args(bad))).is_err());
        }
        // a for_each's template is checked when for_each is allowed
        let fe = DoorAllow::new(AllowSpec::parse("plan", Some("for_each,link")).unwrap());
        let t = |op: &str| {
            args(json!({"ops": [{"op": "for_each", "values": [1], "template": {"op": op}}]}))
        };
        assert!(fe.check("plan", Some(&t("link"))).is_ok());
        assert!(fe.check("plan", Some(&t("close"))).is_err());
    }

    #[test]
    fn apply_takes_only_this_connections_plans() {
        let d = periscope();
        let apply = args(json!({"plan_id": "pl-9", "idempotency_key": "k-12345678"}));
        let e = d.check("apply", Some(&apply)).unwrap_err();
        assert!(e.contains("a plan it made itself"), "{e}");
        // only a successful plan's own plan_id counts
        d.note("get", false, Some(&json!({"plan_id": "pl-9"})));
        d.note("apply", false, Some(&json!({"plan_id": "pl-9"})));
        d.note("plan", true, Some(&json!({"plan_id": "pl-9"})));
        d.note(
            "plan",
            false,
            Some(&json!({"preview": [{"meta": {"plan_id": "pl-9"}}]})),
        );
        assert!(d.check("apply", Some(&apply)).is_err());
        d.note("plan", false, Some(&json!({"plan_id": "pl-9"})));
        assert!(d.check("apply", Some(&apply)).is_ok());
        assert!(
            d.check("apply", Some(&args(json!({"plan_id": 9}))))
                .is_err()
        );
        // bounded
        for i in 0..KEEP_PLANS {
            d.note("plan", false, Some(&json!({"plan_id": format!("pl-x{i}")})));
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

    #[test]
    fn release_after_needs_release() {
        let d = periscope();
        d.note("plan", false, Some(&json!({"plan_id": "pl-1"})));
        let a = |r: Value| args(json!({"plan_id": "pl-1", "release_after": r}));
        assert!(d.check("apply", Some(&a(json!(false)))).is_ok());
        assert!(
            d.check("apply", Some(&a(json!(true))))
                .unwrap_err()
                .contains("release")
        );
        assert!(d.check("apply", Some(&a(json!("yes")))).is_err());
        let r = DoorAllow::new(AllowSpec::parse("plan,apply,release", Some("link")).unwrap());
        r.note("plan", false, Some(&json!({"plan_id": "pl-1"})));
        assert!(r.check("apply", Some(&a(json!(true)))).is_ok());
    }

    #[test]
    fn resource_reads_follow_the_tools() {
        let d = periscope();
        assert!(d.check_read(false).is_ok());
        assert!(d.check_read(true).is_ok());
        let c = DoorAllow::new(AllowSpec::parse("comment", None).unwrap());
        assert!(c.check_read(false).unwrap_err().contains("needs get"));
        assert!(c.check_read(true).unwrap_err().contains("needs brief"));
    }

    // ---- limits (FT-1357) -------------------------------------------

    const LIMITS: [&str; 3] = [
        "create:kind=bug:category=flynnos.ci:fields=subject+body+tags+priority+parent",
        "reopen:tag=periscope:by=periscope",
        "update:fields=status+waiting_on+prs",
    ];

    fn flags(f: &[&str]) -> Vec<String> {
        f.iter().map(|s| s.to_string()).collect()
    }

    fn limited() -> DoorAllow {
        let s = AllowSpec::parse(
            "brief,find,get,comment,plan,apply",
            Some("link,update,create,reopen,close"),
        )
        .unwrap()
        .with_limits(&flags(&LIMITS))
        .unwrap();
        DoorAllow::new(s)
    }

    fn facts(id: &str) -> Option<ItemFacts> {
        let f = |kind: &str, tags: &[&str], by: &str| {
            Some(ItemFacts {
                kind: kind.into(),
                tags: tags.iter().map(|t| t.to_string()).collect(),
                created_by: by.into(),
            })
        };
        match id {
            "FT-5" => f("bug", &["ci", "periscope"], "periscope"),
            "FT-6" => f("bug", &["ci"], "periscope"),
            "FT-7" => f("bug", &["periscope"], "desk-a"),
            "FT-8" => f("question", &[], "updater"),
            "FT-9" => f("task", &[], "updater"),
            _ => None,
        }
    }

    fn run(d: &DoorAllow, op: Value) -> Result<(), String> {
        let a = args(json!({"ops": [op]}));
        d.check_with("plan", Some(&a), &facts)
    }

    #[test]
    fn a_door_without_limits_is_as_wide_as_before() {
        let d = DoorAllow::new(
            AllowSpec::parse("get,plan,apply", Some("link,update,create,reopen")).unwrap(),
        );
        assert!(
            run(
                &d,
                json!({"op": "create", "kind": "idea", "subject": "x", "tags": ["a"]})
            )
            .is_ok()
        );
        assert!(run(&d, json!({"op": "reopen", "where": {"filter": {}}})).is_ok());
        assert!(
            run(
                &d,
                json!({"op": "update", "id": "FT-9", "set": {"priority": "high"}})
            )
            .is_ok()
        );
        assert!(d.spec().to_json().get("limits").is_none());
    }

    #[test]
    fn create_is_one_kind_in_one_category_with_listed_fields_only() {
        let d = limited();
        let ok = json!({"op": "create", "kind": "bug", "category": "flynnos.ci",
                        "subject": "s", "body": "b", "tags": ["ci"], "priority": "high",
                        "parent": "FT-1114"});
        assert!(run(&d, ok.clone()).is_ok());
        for (k, v) in [
            ("kind", json!("task")),
            ("category", json!("home")),
            ("status", json!("done")),
            ("fields", json!({"subject": "x"})),
            ("claim", json!({"id": "x"})),
            ("due", json!("2027-01-01")),
        ] {
            let mut o = ok.clone();
            o[k] = v;
            assert!(run(&d, o).is_err(), "{k}");
        }
        assert!(run(&d, json!({"op": "create", "kind": "bug", "subject": "s"})).is_err());
        // inside a for_each too
        let a = args(json!({"ops": [{"op": "for_each", "values": [1],
                                    "template": {"op": "create", "kind": "idea"}}]}));
        let wide = DoorAllow::new(
            AllowSpec::parse("plan", Some("for_each,create"))
                .unwrap()
                .with_limits(&flags(&[LIMITS[0]]))
                .unwrap(),
        );
        assert!(wide.check_with("plan", Some(&a), &facts).is_err());
    }

    #[test]
    fn an_operation_on_an_item_is_one_item_that_matches_the_rule() {
        let d = limited();
        let r =
            |id: &str| json!({"op": "reopen", "id": id, "expected_version": "v:2", "note": "n"});
        assert!(run(&d, r("FT-5")).is_ok());
        assert!(run(&d, r("FT-6")).is_err(), "no periscope tag");
        assert!(run(&d, r("FT-7")).is_err(), "made by someone else");
        assert!(run(&d, r("FT-404")).is_err(), "no such item");
        assert!(
            run(
                &d,
                json!({"op": "reopen", "where": {"filter": {"state": "closed"}}})
            )
            .is_err()
        );
        assert!(run(&d, json!({"op": "reopen", "id": "FT-5", "status": "x"})).is_err());
        // a door that cannot look items up refuses every one
        let a = args(json!({"ops": [r("FT-5")]}));
        assert!(d.check("plan", Some(&a)).is_err());
    }

    #[test]
    fn a_second_door_can_limit_close_to_the_questions_it_made() {
        // the fleet updater's rule (FT-1387): the same syntax, another op
        let s = AllowSpec::parse("get,plan,apply", Some("close"))
            .unwrap()
            .with_limits(&flags(&["close:kind=question:by=updater"]))
            .unwrap();
        let d = DoorAllow::new(s);
        let c = |id: &str| json!({"op": "close", "id": id, "resolution": "answered"});
        assert!(run(&d, c("FT-8")).is_ok());
        assert!(run(&d, c("FT-9")).is_err(), "not a question");
        assert!(run(&d, c("FT-5")).is_err(), "someone else's");
        assert!(run(&d, json!({"op": "close", "where": {}})).is_err());
    }

    #[test]
    fn update_is_one_item_and_listed_fields_only() {
        let d = limited();
        assert!(
            run(
                &d,
                json!({"op": "update", "id": "FT-9", "expected_version": "v:1",
                           "set": {"status": "review", "waiting_on": "x"}, "note": "n"})
            )
            .is_ok()
        );
        assert!(
            run(
                &d,
                json!({"op": "update", "id": "FT-9", "set": {"priority": "high"}})
            )
            .is_err()
        );
        assert!(
            run(
                &d,
                json!({"op": "update", "where": {}, "set": {"status": "x"}})
            )
            .is_err()
        );
        assert!(
            run(
                &d,
                json!({"op": "update", "id": "FT-9", "set": {"status": "x"}, "claim": 1})
            )
            .is_err()
        );
    }

    #[test]
    fn limits_travel_in_the_hello_and_are_checked_again() {
        let s = limited().spec().clone();
        assert_eq!(AllowSpec::from_json(&s.to_json()), Ok(s.clone()));
        let mut j = s.to_json();
        j["limits"][0] = json!("create:kind=bad kind!:category=c:fields=f");
        assert!(AllowSpec::from_json(&j).is_err());
        for bad in [
            "create:kind=bug:category=c",
            "create:kind=bug:category=c:fields=f+g h",
            "create:kind=bug:category=c:fields=f:fields=g",
            "create:tag=x:kind=bug:category=c:fields=f",
            "reopen",
            "reopen:fields=a",
            "reopen:tag=a;b",
            "link:tag=a",
            "update:by=a",
            "close:kind=",
        ] {
            let e = AllowSpec::parse("plan", Some("create,reopen,close,update,link"))
                .unwrap()
                .with_limits(&flags(&[bad]));
            assert!(e.is_err(), "{bad}");
        }
        // a limit needs its op in --allow-ops, and each op is limited once
        let e = AllowSpec::parse("plan", Some("link"))
            .unwrap()
            .with_limits(&flags(&[LIMITS[0]]))
            .unwrap_err();
        assert!(e.contains("not in --allow-ops"), "{e}");
        let e = AllowSpec::parse("plan", Some("reopen"))
            .unwrap()
            .with_limits(&flags(&[LIMITS[1], LIMITS[1]]))
            .unwrap_err();
        assert!(e.contains("twice"), "{e}");
    }
}
