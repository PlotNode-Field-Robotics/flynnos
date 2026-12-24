//! Refused plans kept as drafts (FT-1643): one bad value no longer costs a
//! resend of every op. A `plan` the item planner refuses keeps its ops here
//! for a while, and `{"op":"fix_draft","draft":"dr-..","edits":[..]}`, alone
//! in `ops`, sends only the corrections.
//!
//! A draft is never a way around a check. The fix is expanded back into the
//! full list of ops at the top of dispatch, before the narrow door, the
//! schema, the scopes, the planner and the gate, so each of them judges the
//! ops as if they had been sent whole. Only the ops are kept (with their
//! reasons), never a claim token, in memory, for the principal that sent
//! them; nothing is written and nothing is echoed back.

use crate::core::{Core, Ident};
use crate::result::{self, error, write_refused};
use flynnos_items::model::Actor;
use flynnos_sextant::Resolved;
use flynnos_tron::Principal;
use rmcp::model::{CallToolResult, ContentBlock};
use serde_json::{Map, Value, json};
use std::collections::hash_map::RandomState;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::hash::{BuildHasher, Hasher};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

const OP: &str = "fix_draft";
/// How long a draft lives.
pub const TTL_MS: i64 = 600_000;
/// Smaller refused ops are cheap to send again and are not kept.
const MIN_BYTES: usize = 600;
pub const PER_AGENT: usize = 4;
pub const TOTAL: usize = 32;
pub const ONE_BYTES: usize = 256 * 1024;
pub const TOTAL_BYTES: usize = 2 * 1024 * 1024;
/// Most places a ready call names.
const EDITS_SHOWN: usize = 20;
const FORMS: &str = "edits: {at,set}, {at,unset:[keys]}, {at:\"/ops/N\",drop:true}, {add:{op},at?}; at counts the ops as refused";

/// The blanks a ready call holds. A fix that still has one is refused, so a
/// call sent back as given never writes one over real data.
const FILL_VALUE: &str = "<fixed value>";
const FILL_EDITS: &str = "<your edits>";
const FILL_KEY: &str = "<key>";

/// Is a blank left anywhere in `v`? Only the whole text counts: a sentence
/// that quotes one is real text.
fn unfilled(v: &Value) -> bool {
    match v {
        Value::String(s) => s == FILL_VALUE || s == FILL_EDITS,
        Value::Array(a) => a.iter().any(unfilled),
        Value::Object(m) => m.iter().any(|(k, v)| k == FILL_KEY || unfilled(v)),
        _ => false,
    }
}

struct Draft {
    id: String,
    by: Principal,
    ops: Vec<Value>,
    bytes: usize,
    until: i64,
}

/// The drafts, oldest first.
#[derive(Default)]
pub(crate) struct Kept {
    list: VecDeque<Draft>,
    made: u64,
}

/// Shared by every client of a service.
pub(crate) type Drafts = Arc<Mutex<Kept>>;

impl Kept {
    fn get(&mut self, id: &str, by: &Principal, now: i64) -> Option<Vec<Value>> {
        self.list.retain(|d| d.until > now);
        self.list
            .iter()
            .find(|d| d.id == id && d.by == *by)
            .map(|d| d.ops.clone())
    }

    fn remove(&mut self, id: &str) {
        self.list.retain(|d| d.id != id);
    }

    /// Keep `ops`; the oldest make room. `None`: too big to keep.
    fn put(&mut self, by: Principal, ops: Vec<Value>, bytes: usize, now: i64) -> Option<String> {
        if bytes > ONE_BYTES {
            return None;
        }
        self.list.retain(|d| d.until > now);
        let of_agent = |d: &Draft| d.by.agent() == by.agent();
        while self.list.iter().filter(|d| of_agent(d)).count() >= PER_AGENT {
            let oldest = self.list.iter().position(of_agent)?;
            self.list.remove(oldest);
        }
        while self.list.len() >= TOTAL
            || self.list.iter().map(|d| d.bytes).sum::<usize>() + bytes > TOTAL_BYTES
        {
            self.list.pop_front()?;
        }
        // random, so an id from before a restart names nothing after it
        self.made += 1;
        let mut h = RandomState::new().build_hasher();
        h.write_u64(self.made);
        let id = format!("dr-{:016x}", h.finish());
        self.list.push_back(Draft {
            id: id.clone(),
            by,
            ops,
            bytes,
            until: now + TTL_MS,
        });
        Some(id)
    }
}

fn lock(d: &Drafts) -> MutexGuard<'_, Kept> {
    d.lock().unwrap_or_else(PoisonError::into_inner)
}

fn is_fix(op: &Value) -> bool {
    let named = |o: &Value| o.get("op").and_then(Value::as_str) == Some(OP);
    named(op) || op.get("template").is_some_and(named)
}

/// What is wrong with a fix, and where in the call.
type Bad = (String, String);

/// `/ops/N...` as `N`, when `N` is one of `len` ops (`len` too, if `end`).
fn index_of(at: &str, len: usize, end: bool) -> Option<usize> {
    let n = at.strip_prefix("/ops/")?.split('/').next()?;
    if n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n: usize = n.parse().ok()?;
    (n < len || (end && n == len)).then_some(n)
}

/// The draft's ops with `edits` made. Every `at` means the ops as they were
/// refused: fields change first, then ops are dropped and inserted.
fn edited(ops: Vec<Value>, edits: &[Value]) -> Result<Vec<Value>, Bad> {
    let len = ops.len();
    let mut doc = json!({ "ops": ops });
    let mut drops = BTreeSet::new();
    let mut inserts: BTreeMap<usize, Vec<Value>> = BTreeMap::new();
    for (k, e) in edits.iter().enumerate() {
        let bad = |why: &str| (format!("/ops/0/edits/{k}"), format!("{why}; {FORMS}"));
        let e = e.as_object().ok_or_else(|| bad("an edit is an object"))?;
        let only = |keys: &[&str]| e.keys().all(|x| keys.contains(&x.as_str()));
        let at = match e.get("at") {
            None => None,
            Some(v) => Some(v.as_str().ok_or_else(|| bad("at is a string"))?),
        };
        if let Some(add) = e.get("add") {
            if !only(&["add", "at"]) || !add.is_object() {
                return Err(bad("add takes one op object, and at"));
            }
            let n = match at {
                None => len,
                Some(a) => index_of(a, len, true)
                    .filter(|n| a == format!("/ops/{n}"))
                    .ok_or_else(|| bad("add goes before /ops/N"))?,
            };
            inserts.entry(n).or_default().push(add.clone());
            continue;
        }
        let at = at.ok_or_else(|| bad("an edit needs at or add"))?;
        let n = index_of(at, len, false)
            .ok_or_else(|| bad(&format!("at is /ops/N... with N under {len}")))?;
        if let Some(drop) = e.get("drop") {
            if !only(&["at", "drop"]) || drop != &json!(true) || at != format!("/ops/{n}") {
                return Err(bad("drop is {at:\"/ops/N\",drop:true}"));
            }
            drops.insert(n);
            continue;
        }
        let target = doc
            .pointer_mut(at)
            .and_then(Value::as_object_mut)
            .ok_or_else(|| bad("there is no object at at"))?;
        match (e.get("set"), e.get("unset")) {
            (Some(Value::Object(set)), None) if only(&["at", "set"]) => {
                for (key, v) in set {
                    target.insert(key.clone(), v.clone());
                }
            }
            (None, Some(Value::Array(keys))) if only(&["at", "unset"]) => {
                for key in keys {
                    key.as_str()
                        .and_then(|key| target.remove(key))
                        .ok_or_else(|| bad("unset names a key that is not there"))?;
                }
            }
            _ => return Err(bad("give one of set {..}, unset [..] or drop")),
        }
    }
    let Value::Array(ops) = doc["ops"].take() else {
        return Err(("/ops".into(), "the draft holds no list".into()));
    };
    let mut out = Vec::with_capacity(ops.len());
    for (n, op) in ops.into_iter().enumerate() {
        out.extend(inserts.remove(&n).unwrap_or_default());
        if !drops.contains(&n) {
            out.push(op);
        }
    }
    out.extend(inserts.into_values().flatten());
    if out.iter().any(is_fix) {
        return Err(("/ops".into(), "a fix cannot add another fix_draft".into()));
    }
    Ok(out)
}

/// The deepest object of `ops` on the way to a problem's path, and the key
/// under it that the path goes on to.
fn place(ops: &[Value], path: &str) -> Option<(String, String)> {
    let n = index_of(path, ops.len(), false)?;
    let mut at = format!("/ops/{n}");
    let mut here = &ops[n];
    let mut rest = path[at.len()..].split('/').skip(1).peekable();
    while let Some(part) = rest.peek() {
        // a create's fields may sit at its top level, the path says /fields
        if *part == "fields" && here.get("fields").is_none() {
            rest.next();
            continue;
        }
        let next = match here {
            Value::Object(m) => m.get(*part),
            Value::Array(a) => part.parse::<usize>().ok().and_then(|i| a.get(i)),
            _ => None,
        };
        match next {
            Some(v @ (Value::Object(_) | Value::Array(_))) => {
                at.push('/');
                at.push_str(part);
                here = v;
                rest.next();
            }
            _ => break,
        }
    }
    let mut key = rest.next().unwrap_or(FILL_KEY).to_owned();
    // `set` works on objects only: an element of a list means the whole list
    let top = format!("/ops/{n}");
    while here.is_array() {
        key = at.split_off(at.rfind('/')? + 1);
        at.pop();
        here = ops[n].pointer(&at[top.len()..])?;
    }
    if at == top && here.get("template").is_some() && here.get(&key).is_none() {
        at.push_str("/template");
    }
    Some((at, key))
}

/// Edits to fill in, one per refused place: names only, never a value.
fn blanks(ops: &[Value], problems: &Value) -> Value {
    let mut at: BTreeMap<String, Map<String, Value>> = BTreeMap::new();
    for p in problems.as_array().into_iter().flatten() {
        let found = p["path"].as_str().and_then(|path| place(ops, path));
        if let Some((here, key)) = found
            && (at.len() < EDITS_SHOWN || at.contains_key(&here))
        {
            at.entry(here).or_default().insert(key, json!(FILL_VALUE));
        }
    }
    if at.is_empty() {
        return json!(FILL_EDITS);
    }
    at.into_iter()
        .map(|(at, set)| json!({"at": at, "set": set}))
        .collect()
}

/// The `expected_version` edits that turn `ops` into the re-plan `again`.
fn version_edits(ops: &[Value], again: &Value) -> Vec<Value> {
    ops.iter()
        .enumerate()
        .filter_map(|(n, o)| {
            let v = again.get(n)?.get("expected_version")?;
            (o.get("expected_version") != Some(v))
                .then(|| json!({"at": format!("/ops/{n}"), "set": {"expected_version": v}}))
        })
        .collect()
}

/// Put the draft into a refusal: `error.draft`, and the fix call in
/// `replan` and `legal_next` in place of every op echoed again.
fn offer(sc: &mut Value, ops: &[Value], id: &str, args: &Value) {
    let call = |edits: Value| {
        let mut a = json!({"ops": [{"op": OP, "draft": id, "edits": edits}]});
        if let Some(claim) = args.pointer("/claim/id") {
            a["claim"] = json!({"id": claim, "token": "<your claim token>"});
        }
        if let Some(p) = args.get("preview") {
            a["preview"] = p.clone();
        }
        a
    };
    let err = &mut sc["error"];
    err["draft"] = json!({"id": id, "ops": ops.len(), "expires_in_s": TTL_MS / 1000});
    let code = err["code"].as_str().unwrap_or("").to_owned();
    // a safe re-plan of a conflict: only the versions change
    let safe = err
        .pointer("/replan/arguments/ops")
        .map(|again| version_edits(ops, again));
    if let Some(edits) = &safe {
        err["replan"] = json!({"tool": "plan", "arguments": call(json!(edits))});
    }
    let mut next = err["legal_next"].as_array().cloned().unwrap_or_default();
    if code == "conflict" {
        let blank = blanks(ops, &err["problems"]);
        for n in &mut next {
            if n["tool"] == "plan" {
                n["args"] = call(safe.as_ref().map_or_else(|| blank.clone(), |e| json!(e)));
                n["why"] = json!(format!("{}. {FORMS}", n["why"].as_str().unwrap_or("")));
            }
        }
    } else {
        // the ready re-plan that echoed every op, versions filled in
        let echoed = next
            .iter()
            .position(|n| n["tool"] == "plan" && n["args"]["ops"].is_array());
        let (edits, why) = match echoed {
            Some(i) => {
                let n = next.remove(i);
                let why = n["why"].as_str().unwrap_or("").to_owned();
                (json!(version_edits(ops, &n["args"]["ops"])), why)
            }
            None => (
                blanks(ops, &err["problems"]),
                "fix only what was refused; the other ops are kept in the draft".to_owned(),
            ),
        };
        let fix = json!({"tool": "plan", "args": call(edits), "why": format!("{why}. {FORMS}")});
        // a lock or a limit has its own first step
        if matches!(
            code.as_str(),
            "locked" | "stale_generation" | "claim_expired" | "claim_not_found" | "too_many"
        ) {
            next.push(fix);
        } else {
            next.insert(0, fix);
        }
    }
    err["legal_next"] = Value::Array(next);
}

impl<S: disc::Store> Core<S>
where
    S::Error: std::fmt::Debug,
{
    /// Who a draft belongs to: the principal `plan` would run as.
    fn draft_owner(&self, who: &Ident, handle: Option<&str>) -> Option<Principal> {
        let actor = who.actor.as_ref()?;
        let session = match self
            .sextant
            .as_ref()
            .map(|s| s.resolve(&actor.agent, handle))
        {
            Some(Resolved::Ok(s)) => s.id,
            _ => actor.session.clone(),
        };
        Some(self.principal(&Actor {
            agent: actor.agent.clone(),
            session,
        }))
    }

    /// Turn a `plan` call's `fix_draft` back into the full ops, in `args`,
    /// and return the draft's id. Runs before every check on the ops, and
    /// consumes nothing. A door without the tool refuses the call itself.
    pub(crate) fn expand_draft(
        &self,
        name: &str,
        args: &mut Option<Map<String, Value>>,
        who: &Ident,
    ) -> Result<Option<String>, CallToolResult> {
        if !matches!(name, "plan" | "apply")
            || self.door_allow.as_ref().is_some_and(|d| !d.lists(name))
        {
            return Ok(None);
        }
        let Some(args) = args.as_mut() else {
            return Ok(None);
        };
        let Some(ops) = args.get("ops").and_then(Value::as_array) else {
            return Ok(None);
        };
        let Some(fix) = ops.iter().find(|o| is_fix(o)) else {
            return Ok(None);
        };
        if name == "apply" {
            return Err(write_refused(
                "apply",
                "invalid_argument",
                "fix_draft goes to plan, then apply the plan_id; nothing was written".into(),
                json!({"legal_next": [{"tool": "plan", "args": {"ops": "<the same fix_draft op>"},
                    "why": "plan the fix first"}]}),
                json!({}),
            ));
        }
        let refuse = |(path, message): Bad| {
            error(
                "invalid_argument",
                format!("{message}; no plan was made, the draft is kept"),
                json!({"problems": [{"path": path, "code": "invalid_argument", "message": message}]}),
                &[],
            )
        };
        let shape = fix.as_object().filter(|f| {
            ops.len() == 1
                && f.get("op").and_then(Value::as_str) == Some(OP)
                && f.keys()
                    .all(|k| matches!(k.as_str(), "op" | "draft" | "edits"))
        });
        let Some(fix) = shape else {
            return Err(refuse((
                "/ops".into(),
                "fix_draft is the only op in its call, with draft and edits; add other ops with {add:{op}}".into(),
            )));
        };
        if fix.get("edits").is_some_and(unfilled) {
            return Err(refuse((
                "/ops/0/edits".into(),
                "the edits still hold a blank from the ready call; put your own key and value in its place".into(),
            )));
        }
        let edits = match fix.get("edits") {
            None => &[][..],
            Some(Value::Array(e)) => e,
            Some(_) => {
                return Err(refuse((
                    "/ops/0/edits".into(),
                    format!("edits is a list; {FORMS}"),
                )));
            }
        };
        let id = fix.get("draft").and_then(Value::as_str).unwrap_or("");
        let handle = args.get("session").and_then(Value::as_str);
        let now = self.store.read(|_, now| now);
        let kept = self
            .draft_owner(who, handle)
            .and_then(|by| lock(&self.drafts).get(id, &by, now));
        let Some(kept) = kept else {
            return Err(error(
                "plan_not_found",
                "no such draft for you: it expired, was used or replaced, or the server restarted; send the full ops",
                json!({"legal_next": [{"tool": "plan", "args": {"ops": "<the full ops>"},
                    "why": "send the full ops"}]}),
                &[],
            ));
        };
        let id = id.to_owned();
        let full = edited(kept, edits).map_err(refuse)?;
        args.insert("ops".into(), Value::Array(full));
        Ok(Some(id))
    }

    /// Keep a refused plan's ops and say so in the refusal `r`. `used` is
    /// the draft this call came from, which the new one replaces.
    pub(crate) fn keep_draft(
        &self,
        mut r: CallToolResult,
        args: &Value,
        by: Principal,
        used: Option<&str>,
    ) -> CallToolResult {
        let Some(ops) = args.get("ops").and_then(Value::as_array) else {
            return r;
        };
        let Some(old) = r.structured_content.clone() else {
            return r;
        };
        let bytes = args["ops"].to_string().len();
        if used.is_none() && bytes <= MIN_BYTES {
            return r;
        }
        let now = self.store.read(|_, now| now);
        let id = {
            let mut kept = lock(&self.drafts);
            let id = kept.put(by, ops.clone(), bytes, now);
            if let (Some(_), Some(used)) = (&id, used) {
                kept.remove(used);
            }
            id
        };
        let Some(id) = id else { return r };
        let mut new = old.clone();
        // the next steps a plain refusal would have been given, which
        // `refine` leaves alone once the fix is among them
        let code = new["error"]["code"].as_str().unwrap_or("").to_owned();
        if code != "invalid_argument"
            && new["error"]["legal_next"] == Value::Array(result::legal_next(&code))
        {
            let named = args
                .as_object()
                .map(|m| result::named_ids(m, 5))
                .unwrap_or_default();
            new["error"]["legal_next"] =
                Value::Array(result::legal_next_for("plan", &named, &new["error"]));
        }
        offer(&mut new, ops, &id, args);
        let (old_text, new_text) = (old.to_string(), new.to_string());
        for c in &mut r.content {
            if let Some(head) = c.as_text().and_then(|t| t.text.strip_suffix(&old_text)) {
                *c = ContentBlock::text(format!("{head}{new_text}"));
            }
        }
        r.structured_content = Some(new);
        r
    }

    /// The draft a successful plan came from is used up.
    pub(crate) fn drop_draft(&self, id: &str) {
        lock(&self.drafts).remove(id);
    }
}
