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
//! - `apply` with a `plan_id` takes only a plan this connection made with
//!   `plan` (its ops were checked then); `release_after` needs `release`.
//! - `resources/read` follows the tools: stored files and page views need
//!   `get`, the orientation card needs `brief`.
//!
//! The list rides on the forced command, so it holds only while the key
//! cannot reach the hub some other way: every narrow key's line must start
//! with `restrict` (no port or socket forwarding, no shell). As a second
//! guard the hub reads its own user's `authorized_keys`: an agent named in a
//! forced command that carries `--allow-tools` is a narrow agent, and a
//! hello for it must carry that same list ([`narrow_agents`],
//! [`check_hello`]).

use serde_json::{Map, Value, json};
use std::collections::{BTreeSet, VecDeque};
use std::sync::Mutex;

/// Plan ids one connection remembers (oldest dropped first).
pub const KEEP_PLANS: usize = 64;
/// The largest `authorized_keys` the hub reads.
const MAX_AUTHORIZED_KEYS: u64 = 1024 * 1024;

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
        if args
            .get("release_after")
            .is_some_and(|v| v != &Value::Bool(false))
            && !self.spec.tools.contains("release")
        {
            return Err(
                "this door does not allow release, so apply cannot release_after; nothing was done"
                    .into(),
            );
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
                "this door allows only the tools {}; reading this resource needs {need}",
                AllowSpec::list(&self.spec.tools)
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

/// One narrow key from `authorized_keys`: the agent its forced command
/// names, the key's fingerprint, and the list the command carries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Narrow {
    pub agent: String,
    pub fp: Option<String>,
    pub spec: AllowSpec,
}

/// The narrow keys in an `authorized_keys` text: every line whose forced
/// command runs `flynnos-mcp` with `--agent NAME` and `--allow-tools`. A
/// line that does not parse is skipped (it is sshd's file, not ours to
/// judge).
pub fn narrow_agents(authorized_keys: &str) -> Vec<Narrow> {
    let mut out = Vec::new();
    for line in authorized_keys.lines() {
        let Some(start) = line.find("command=\"") else {
            continue;
        };
        let rest = &line[start + "command=\"".len()..];
        // the command ends at the first quote not escaped with a backslash
        let mut cmd = String::new();
        let mut esc = false;
        let mut end = rest.len();
        for (i, c) in rest.char_indices() {
            match (esc, c) {
                (false, '\\') => esc = true,
                (false, '"') => {
                    end = i + 1;
                    break;
                }
                (_, c) => {
                    cmd.push(c);
                    esc = false;
                }
            }
        }
        let words: Vec<&str> = cmd.split_whitespace().collect();
        if !words.first().is_some_and(|w| w.ends_with("flynnos-mcp")) {
            continue;
        }
        let val = |flag: &str| {
            words
                .iter()
                .position(|w| *w == flag)
                .and_then(|i| words.get(i + 1))
                .copied()
        };
        // after the options: the key type, then its base64 blob
        let after: Vec<&str> = rest[end..].split_whitespace().collect();
        let fp = after
            .iter()
            .position(|w| w.starts_with("ssh-") || w.starts_with("ecdsa-") || w.starts_with("sk-"))
            .and_then(|i| after.get(i + 1))
            .and_then(|b| crate::keyid::fingerprint_of_blob(b));
        if let (Some(agent), Some(tools)) = (val("--agent"), val("--allow-tools"))
            && let Ok(spec) = AllowSpec::parse(tools, val("--allow-ops"))
        {
            out.push(Narrow {
                agent: agent.to_string(),
                fp,
                spec,
            });
        }
    }
    out
}

/// The hub's second guard: a hello that names a narrow key's agent, or
/// signs in with a narrow key, must carry that key's list exactly, so a
/// hello cannot simply leave the list out. `narrow` is [`narrow_agents`]
/// of the hub user's `authorized_keys`.
pub fn check_hello(
    narrow: &[Narrow],
    agent: Option<&str>,
    key_fp: Option<&str>,
    allow: Option<&AllowSpec>,
) -> Result<(), String> {
    let hits: Vec<&Narrow> = narrow
        .iter()
        .filter(|n| {
            Some(n.agent.as_str()) == agent || (n.fp.is_some() && n.fp.as_deref() == key_fp)
        })
        .collect();
    if hits.is_empty() {
        return Ok(());
    }
    // every matching key's list must be this one
    match allow {
        Some(a) if hits.iter().all(|n| &n.spec == a) => Ok(()),
        _ => Err(format!(
            "agent {} or its key is a narrow door (a forced command with --allow-tools); this hello does not carry that list",
            clean_name(agent.unwrap_or("-"))
        )),
    }
}

/// The hub user's `authorized_keys` (`$HOME/.ssh/authorized_keys`), for
/// [`narrow_agents`]; empty when there is none or it is too large.
pub fn read_authorized_keys() -> String {
    let Some(home) = std::env::var_os("HOME") else {
        return String::new();
    };
    let path = std::path::Path::new(&home).join(".ssh/authorized_keys");
    match std::fs::metadata(&path) {
        Ok(m) if m.is_file() && m.len() <= MAX_AUTHORIZED_KEYS => {
            std::fs::read_to_string(&path).unwrap_or_default()
        }
        _ => String::new(),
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

    #[test]
    fn narrow_keys_come_from_the_forced_commands() {
        // synthetic key blobs (not real keys): any base64 has a fingerprint
        let keys = r#"
# a comment
restrict,from="127.0.0.1",command="/usr/local/bin/flynnos-mcp --data /d/disc.seg --agent periscope --read-only false --allow-tools brief,get,comment,plan,apply --allow-ops link" ssh-ed25519 QUFBQTE= door
restrict,from="127.0.0.1",command="/usr/local/bin/flynnos-mcp --data /d/disc.seg --agent copy --read-only true" ssh-ed25519 QUFBQTI= copy
restrict,command="/usr/local/bin/flynnos-mcp --agent copy-notify --allow-tools brief,comment" ssh-ed25519 QUFBQTM= notify
command="/usr/bin/other --agent x --allow-tools get" ssh-ed25519 QUFBQTQ= other
command="/usr/local/bin/flynnos-mcp --agent bad --allow-tools sudo" ssh-ed25519 QUFBQTU= bad
ssh-ed25519 QUFBQTY= plain
"#;
        let n = narrow_agents(keys);
        let names: Vec<&str> = n.iter().map(|k| k.agent.as_str()).collect();
        assert_eq!(names, ["periscope", "copy-notify"]);
        let fp = n[0].fp.clone().expect("the key's fingerprint");
        assert_eq!(fp, crate::keyid::fingerprint_of_blob("QUFBQTE=").unwrap());
        let p = AllowSpec::parse("brief,get,comment,plan,apply", Some("link")).unwrap();
        // a hello for a narrow agent must carry its list
        assert!(check_hello(&n, Some("periscope"), None, Some(&p)).is_ok());
        let e = check_hello(&n, Some("periscope"), None, None).unwrap_err();
        assert!(e.contains("narrow door"), "{e}");
        let wider = AllowSpec::parse("brief,get,comment,plan,apply,claim", Some("link")).unwrap();
        assert!(check_hello(&n, Some("periscope"), None, Some(&wider)).is_err());
        // so must a hello signed in with a narrow key, whatever agent it names
        assert!(check_hello(&n, Some("code"), Some(&fp), None).is_err());
        assert!(check_hello(&n, None, Some(&fp), Some(&p)).is_ok());
        // other agents and keys, and no agent, are not narrowed by it
        let other = crate::keyid::fingerprint_of_blob("QUFBQTI=").unwrap();
        assert!(check_hello(&n, Some("copy"), Some(&other), None).is_ok());
        assert!(check_hello(&n, None, None, None).is_ok());
        // an escaped quote does not end the command early
        let esc = r#"command="/usr/local/bin/flynnos-mcp --session \"x\" --agent e --allow-tools get" ssh-ed25519 QUFBQTE= k"#;
        let e = narrow_agents(esc);
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].fp.as_deref(), Some(fp.as_str()));
    }
}
