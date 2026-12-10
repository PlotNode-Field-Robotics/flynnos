//! The tickets view's data over MCP: [`McpTickets`] implements
//! [`TicketsBackend`] with `find`, `get`, `history`, `plan`, `apply`,
//! `comment`, `release` and the inline `mark_seen` apply, on a link of its
//! own (a second ssh connection, so the polling worker is never held up).
//!
//! Who writes. PORTAL is Flynn at the Mac, so its key's forced command says
//! `--human flynn` (F-032): every write is stamped `flynn` with the role
//! `human`, shown as "Flynn (via Mac app)" ([`display_agent`]). That role is
//! never the owner (TRON gives the owner role only after an owner proof, which
//! never travels over MCP, F-015). So [`TicketsBackend::is_owner`] is false
//! and the view disables the owner-only actions (answering a question,
//! closing an unanswered one, releasing someone else's claim); everything
//! else writes with no Touch ID. A key that still says `--agent portal`
//! writes as that agent, as before.
//!
//! Read-only. When the key's forced command says `--read-only true` the
//! server refuses every write with `read_only`. That is remembered in a flag
//! the lens reads to show a banner, instead of failing silently.
//!
//! Calls block the UI thread for one round trip. The link is made on first
//! use, with a short timeout, and made again once if it was dropped.

use crate::client::{LinkError, McpClient};
use crate::config::CommandSpec;
use flynnos_ui_core::tickets::data::{
    self, Attachment, Change, CheckItem, Comment, FieldChange, FieldType, Group, Holder, Lane,
    LinkVm, Row, Ticket, Value as Val,
};
use flynnos_ui_core::tickets::{
    BackendError, ClaimRef, Cmp, Effects, Op, Overlap, Page, PickItem, PickKind, Plan, Query,
    Receipt, Replanned, SavedView, StateFilter, TicketsBackend,
};
use flynnos_ui_core::viewer::{Picture, ViewDoc, ViewFormat, ViewSource};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

type Res<T> = Result<T, BackendError>;

const CONNECT: Duration = Duration::from_secs(12);
const CALL: Duration = Duration::from_secs(15);

/// The columns a list row needs.
const ROW_FIELDS: &[&str] = &[
    "id",
    "v",
    "kind",
    "subject",
    "status",
    "lane",
    "group",
    "priority",
    "due",
    "urgency",
    "tags",
    "category",
    "waiting_on",
    "resolution",
    "choices",
    "recommendation",
    "sparked_by",
    "claimed",
    "blocked",
    "overdue",
];

/// The server's limits (`find` schema): fields per query and rows per page.
const MAX_FIELDS: usize = 20;
const MAX_LIMIT: usize = 200;
/// Rows of the most recently updated tickets a windowed query returns.
const RECENT_PAGE: usize = 20;
const _: () = assert!(ROW_FIELDS.len() <= MAX_FIELDS);

/// Tools that change the ledger: when one of these gets no answer, the
/// write may or may not have happened.
const WRITES: &[&str] = &["apply", "comment", "release", "upload"];

fn outcome_unknown(why: &str) -> BackendError {
    BackendError::new("outcome_unknown", format!("outcome unknown: {why}"))
        .fix("retry the same action: it reuses the same idempotency key, so it cannot write twice")
}

/// A tap on the tickets link's tool calls, for the key sweep
/// (`portal --sweep`): when switched on it counts every call and keeps each
/// refusal (tool, code, message) until drained. Off by default, so the app
/// never collects anything, and without the `sweep` feature it is not even
/// compiled in.
#[cfg(feature = "sweep")]
pub mod tap {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    use flynnos_ui_core::tickets::BackendError;

    static ON: AtomicBool = AtomicBool::new(false);
    static CALLS: AtomicU64 = AtomicU64::new(0);
    static FAULTS: Mutex<Vec<Fault>> = Mutex::new(Vec::new());

    /// One refused or failed tool call.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct Fault {
        pub tool: String,
        pub code: String,
        pub message: String,
    }

    /// Starts collecting.
    pub fn enable() {
        ON.store(true, Ordering::Release);
    }

    /// Tool calls made since the tap was switched on.
    pub fn calls() -> u64 {
        CALLS.load(Ordering::Acquire)
    }

    /// The faults since the last drain.
    pub fn drain() -> Vec<Fault> {
        std::mem::take(&mut *FAULTS.lock().unwrap_or_else(|e| e.into_inner()))
    }

    pub(super) fn note(tool: &str, err: Option<&BackendError>) {
        if !ON.load(Ordering::Acquire) {
            return;
        }
        CALLS.fetch_add(1, Ordering::AcqRel);
        if let Some(e) = err {
            fault(tool, e);
        }
    }

    /// A refusal inside a call that already counted (a per-query error).
    pub(super) fn fault(tool: &str, e: &BackendError) {
        if !ON.load(Ordering::Acquire) {
            return;
        }
        {
            FAULTS
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .push(Fault {
                    tool: tool.to_string(),
                    code: e.code.clone(),
                    message: e.message.clone(),
                });
        }
    }
}

#[cfg(not(feature = "sweep"))]
mod tap {
    use flynnos_ui_core::tickets::BackendError;

    pub(super) fn note(_tool: &str, _err: Option<&BackendError>) {}
    pub(super) fn fault(_tool: &str, _e: &BackendError) {}
}

pub struct McpTickets {
    spec: CommandSpec,
    client: Option<McpClient>,
    /// Set when the server refused a write as `read_only`.
    read_only: Arc<AtomicBool>,
    today: Mutex<String>,
    /// Saved views, kept on this Mac (the server has no such ops yet).
    saved: crate::saved_views::ViewStore,
    /// Plans made here for view ops, by id.
    local_plans: Vec<LocalPlan>,
    next_local: u64,
}

/// A plan made here for view ops: its id, the ops as planned, when it lapses.
struct LocalPlan {
    id: String,
    ops: Vec<crate::saved_views::ViewOp>,
    until: std::time::Instant,
}

const LOCAL_PLAN_SECS: u64 = 600;

impl McpTickets {
    pub fn new(spec: CommandSpec) -> McpTickets {
        McpTickets {
            spec,
            client: None,
            read_only: Arc::new(AtomicBool::new(false)),
            today: Mutex::new(String::new()),
            saved: crate::saved_views::ViewStore::open(crate::saved_views::default_path()),
            local_plans: Vec::new(),
            next_local: 1,
        }
    }

    /// Keeps the saved views in this file (tests; PORTAL uses the config folder).
    #[doc(hidden)]
    pub fn with_views_file(mut self, path: Option<std::path::PathBuf>) -> McpTickets {
        self.saved = crate::saved_views::ViewStore::open(path);
        self
    }

    /// One raw tool call on this link (for tests and tooling).
    #[doc(hidden)]
    pub fn tool(&mut self, tool: &str, args: Value) -> Res<Value> {
        self.call(tool, args)
    }

    /// The flag the lens reads for its read-only banner.
    pub fn read_only_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.read_only)
    }

    fn link(&mut self) -> Res<&mut McpClient> {
        if self.client.is_none() {
            let c = McpClient::connect(&self.spec, CONNECT).map_err(link_err)?;
            self.client = Some(c);
        }
        Ok(self.client.as_mut().expect("just set"))
    }

    /// One tool call. A dropped link is made again once; a refused call comes
    /// back as its body so callers can read the details.
    fn raw(&mut self, tool: &str, args: Value) -> Res<(bool, Value)> {
        for attempt in 0..2 {
            let r = self.link()?.call_full(tool, args.clone(), CALL);
            match r {
                Ok(x) => return Ok(x),
                Err(LinkError::Closed(_) | LinkError::Timeout) if attempt == 0 => {
                    self.client = None;
                }
                Err(e @ (LinkError::Closed(_) | LinkError::Timeout)) if WRITES.contains(&tool) => {
                    // the request may have reached the server
                    self.client = None;
                    return Err(outcome_unknown(&e.to_string()));
                }
                Err(e) => {
                    self.client = None;
                    return Err(link_err(e));
                }
            }
        }
        Err(BackendError::new("unavailable", "no link to ARCADE"))
    }

    fn call(&mut self, tool: &str, args: Value) -> Res<Value> {
        let r = self.call_inner(tool, args);
        tap::note(tool, r.as_ref().err());
        r
    }

    fn call_inner(&mut self, tool: &str, args: Value) -> Res<Value> {
        let (is_err, body) = self.raw(tool, args)?;
        if body["mws"]["outcome"] == "unknown" {
            return Err(outcome_unknown(
                body["mws"]["message"]
                    .as_str()
                    .unwrap_or("the server could not say"),
            ));
        }
        if is_err {
            let e = refusal(&body);
            if e.code == "read_only" {
                self.read_only.store(true, Ordering::Release);
            }
            return Err(e);
        }
        Ok(body)
    }

    /// `find` with one query; its result.
    fn find_one(&mut self, q: Value) -> Res<Value> {
        let body = self.call("find", json!({"queries": [q]}))?;
        let r = body["results"][0].clone();
        if r.is_null()
            || body["skipped_queries"]
                .as_array()
                .is_some_and(|a| !a.is_empty())
        {
            return Err(BackendError::new(
                "unavailable",
                "the server skipped the query (it did not fit the reply budget)",
            )
            .fix("narrow the filter or look at fewer tickets"));
        }
        if r.get("error").is_some() {
            let e = refusal(&json!({"error": r["error"]}));
            tap::fault("find", &e);
            return Err(e);
        }
        Ok(r)
    }

    fn refresh_today(&mut self) {
        if let Ok(b) = self.call("brief", json!({"limit": 1}))
            && let Some(t) = b["today"].as_str().filter(|t| t.len() >= 10)
        {
            *self.today.lock().unwrap_or_else(|e| e.into_inner()) = t[..10].to_string();
        }
    }
}

fn link_err(e: LinkError) -> BackendError {
    match e {
        LinkError::Tool(c, m) => BackendError::new(&c, m),
        other => BackendError::new("unavailable", other.to_string())
            .fix("check the ssh link to ARCADE (System panel)"),
    }
}

/// A refused call's body as a [`BackendError`]: code, message, `fix`, and a
/// conflict's per-field overlap.
fn refusal(body: &Value) -> BackendError {
    let e = &body["error"];
    let code = e["code"].as_str().unwrap_or("error");
    // a refused plan's own words: each problem's message (the summary line,
    // "1 problem(s); no plan was made", says nothing about what is wrong)
    let problems: Vec<&Value> = e["problems"]
        .as_array()
        .map(|a| a.iter().filter(|p| p["message"].is_string()).collect())
        .unwrap_or_default();
    let said: Vec<&str> = problems
        .iter()
        .take(3)
        .filter_map(|p| p["message"].as_str())
        .collect();
    let joined;
    let msg = if said.is_empty() {
        e["message"]
            .as_str()
            .or_else(|| e["argument_errors"][0]["message"].as_str())
            .unwrap_or("refused")
    } else {
        joined = if problems.len() > said.len() {
            format!(
                "{} (and {} more)",
                said.join("; "),
                problems.len() - said.len()
            )
        } else {
            said.join("; ")
        };
        &joined
    };
    let mut be = BackendError::new(code, msg);
    if let Some(f) = e["fix"]
        .as_str()
        .or_else(|| problems.first().and_then(|p| p["fix"].as_str()))
        .or_else(|| e["legal_next"][0]["why"].as_str())
    {
        be = be.fix(f);
    }
    if code == "read_only" {
        be = be.fix("this PORTAL key can only read; the server refused the write");
    }
    let overlap: Vec<Overlap> = e["conflicts"]
        .as_array()
        .map(|cs| {
            cs.iter()
                .flat_map(|c| {
                    let by = display_agent(c["changed_by"]["agent"].as_str().unwrap_or(""));
                    let at = hhmm(c["changed_by"]["t_local"].as_str());
                    // the current value is in the one current_state, trimmed to
                    // the fields the write wanted; an overlap row carries it for
                    // a field that is not a stored field
                    let cur = c["current_state"]["fields"].clone();
                    let ov = c["overlap"].clone();
                    c["overlap"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default()
                        .into_iter()
                        .filter_map(|o| o["field"].as_str().map(str::to_owned))
                        .map(move |field| Overlap {
                            original: String::new(),
                            current: cur[&field]
                                .as_str()
                                .or_else(|| {
                                    ov.as_array()?
                                            .iter()
                                            .find(|o| o["field"].as_str() == Some(field.as_str()))?
                                            ["value"]
                                            .as_str()
                                })
                                .unwrap_or("")
                                .to_string(),
                            by: by.clone(),
                            at: at.clone(),
                            reason: None,
                            field,
                        })
                        .collect::<Vec<_>>()
                })
                .collect()
        })
        .unwrap_or_default();
    be.overlap(overlap)
}

fn hhmm(t_local: Option<&str>) -> String {
    t_local
        .and_then(|t| t.get(11..16))
        .unwrap_or("")
        .to_string()
}

/// `v:12` as 12.
fn ver(v: &Value) -> u32 {
    v.as_str()
        .and_then(|s| s.strip_prefix("v:"))
        .and_then(|n| n.parse().ok())
        .or_else(|| v.as_u64().and_then(|n| u32::try_from(n).ok()))
        .unwrap_or(0)
}

fn vtok(v: u32) -> String {
    format!("v:{v}")
}

fn s(v: &Value) -> Option<String> {
    v.as_str().map(str::to_owned).filter(|x| !x.is_empty())
}

fn strs(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

fn group_of(g: &str) -> Group {
    match g {
        "backlog" => Group::Backlog,
        "active" => Group::Active,
        "waiting" => Group::Waiting,
        "done" => Group::Done,
        "canceled" => Group::Canceled,
        _ => Group::Todo,
    }
}

fn lane_for(lane: Option<&str>, group: Group) -> Lane {
    lane.and_then(Lane::from_id).unwrap_or(match group {
        Group::Backlog => Lane::Ideas,
        Group::Todo => Lane::Todo,
        Group::Active => Lane::InProgress,
        Group::Waiting => Lane::BlockedWaiting,
        Group::Done | Group::Canceled => Lane::Done,
    })
}

/// `updated` is a time string in a row and `{agent, t_local}` in a ticket.
fn updated_of(v: &Value) -> String {
    match v {
        Value::String(t) => t.clone(),
        Value::Object(_) => hhmm(v["t_local"].as_str()),
        _ => String::new(),
    }
}

/// How a ledger agent name is shown: the owner's own writes through this app
/// are stamped `flynn` and read "Flynn (via Mac app)"; every other name stays
/// as the ledger has it. Display only: claims are released by id.
pub fn display_agent(agent: &str) -> String {
    if agent == "flynn" {
        data::HUMAN_LABEL.to_string()
    } else {
        agent.to_string()
    }
}

/// The same for an entry that carries its role (history, changes): the label
/// only where the role is `human`, so an agent that was somehow called `flynn`
/// is never shown as Flynn.
fn display_by_role(agent: &str, role: &str) -> String {
    if role == "human" {
        display_agent(agent)
    } else {
        agent.to_string()
    }
}

/// The holder of a live claim, from `claim` (null or an object).
fn holder_of(v: &Value) -> Option<Holder> {
    // `claim` is null or `{id, holder, session, expires_in_s, generation, note}`
    let agent = display_agent(v["holder"].as_str()?);
    Some(Holder {
        claim: v["id"].as_str().unwrap_or("").to_string(),
        agent,
        expires_in_s: v["expires_in_s"]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(0),
    })
}

/// A row from a `find` row or a `get` item (`computed` and `fields` nested).
fn row_of(j: &Value) -> Row {
    let f = if j["fields"].is_object() {
        &j["fields"]
    } else {
        j
    };
    let c = if j["computed"].is_object() {
        &j["computed"]
    } else {
        j
    };
    let pick = |k: &str| {
        if f.get(k).is_some_and(|x| !x.is_null()) {
            &f[k]
        } else {
            &j[k]
        }
    };
    let group = group_of(c["group"].as_str().unwrap_or("todo"));
    Row {
        id: j["id"].as_str().unwrap_or("").to_string(),
        v: ver(&j["v"]),
        kind: j["kind"].as_str().unwrap_or("").to_string(),
        subject: s(pick("subject")).unwrap_or_default(),
        status: s(pick("status")).unwrap_or_default(),
        group,
        lane: lane_for(c["lane"].as_str(), group),
        category: s(pick("category")).unwrap_or_default(),
        priority: s(pick("priority")).unwrap_or_else(|| "none".into()),
        tags: strs(pick("tags")),
        due: s(pick("due")),
        // a list row says only whether a claim is live; the ticket names it
        holder: holder_of(&j["claim"])
            .map(|h| h.agent)
            .or_else(|| (j["claimed"] == true).then(|| "claimed".to_string())),
        overdue: c["overdue"].as_bool().unwrap_or(false),
        repeats: j["repeats"].as_bool().unwrap_or(false),
        urgency: c["urgency"].as_f64().unwrap_or(0.0).round() as i32,
        blocked_by: if j["blocked_by"].is_array() {
            strs(&j["blocked_by"])
        } else if j["blocked"] == true {
            vec!["?".to_string()]
        } else {
            Vec::new()
        },
        waiting_on: s(pick("waiting_on")),
        resolution: s(pick("resolution")),
        choices: pick("choices").as_array().map_or(0, Vec::len),
        recommendation: s(pick("recommendation")),
        sparked_by: s(pick("sparked_by")),
        updated: updated_of(&j["updated"]),
        unseen: u32::from(j["unseen"].as_bool().unwrap_or(false)),
    }
}

// ---- values -----------------------------------------------------------------

fn field_type(kind: &str, name: &str) -> Option<FieldType> {
    data::editable_fields(kind)
        .into_iter()
        .find(|d| d.name == name)
        .map(|d| d.ty)
}

fn value_of(ty: Option<FieldType>, j: &Value) -> Option<Val> {
    Some(match (ty, j) {
        (_, Value::Null) => return None,
        (Some(FieldType::Money), o) if o.is_object() => Val::Money {
            amount: o["amount"].as_str().unwrap_or("0").to_string(),
            currency: o["currency"].as_str().unwrap_or("USD").to_string(),
        },
        (_, Value::Number(n)) => Val::Int(n.as_i64().unwrap_or(0)),
        (Some(FieldType::Checklist), Value::Array(a)) => Val::Checklist(
            a.iter()
                .map(|i| CheckItem {
                    text: i["text"].as_str().unwrap_or("").to_string(),
                    done: i["done"].as_bool().unwrap_or(false),
                })
                .collect(),
        ),
        (_, Value::Array(a)) => Val::List(
            a.iter()
                .map(|x| x.as_str().map_or_else(|| x.to_string(), str::to_owned))
                .collect(),
        ),
        (_, Value::String(t)) => Val::Text(t.clone()),
        (_, other) => Val::Text(other.to_string()),
    })
}

fn json_of(v: &Val) -> Value {
    match v {
        Val::Text(t) => json!(t),
        Val::Int(n) => json!(n),
        Val::Money { amount, currency } => json!({"amount": amount, "currency": currency}),
        Val::List(l) => json!(l),
        Val::Checklist(c) => {
            json!(
                c.iter()
                    .map(|i| json!({"text": i.text, "done": i.done}))
                    .collect::<Vec<_>>()
            )
        }
    }
}

/// A filter value: `true` and `false` are booleans, the rest text.
fn filter_value(v: &str) -> Value {
    match v {
        "true" => json!(true),
        "false" => json!(false),
        t => json!(t),
    }
}

/// The server orders by `id`, `updated` or `urgency` only.
fn order_of(q: &Query) -> String {
    match q.order.first() {
        Some(k) if matches!(k.field.as_str(), "id" | "updated" | "urgency") => {
            format!("{}{}", if k.desc { "-" } else { "" }, k.field)
        }
        _ => "-urgency".into(),
    }
}

fn query_json(q: &Query) -> Res<Value> {
    let mut m = Map::new();
    m.insert(
        "state".into(),
        json!(match q.state {
            StateFilter::Open => "open",
            StateFilter::Closed => "closed",
            StateFilter::Any => "any",
        }),
    );
    let mut filter = Map::new();
    for t in &q.terms {
        // `updated` is an order key only: the server has no such filter key
        // (it answers invalid_argument), so the term is left out (see `find`).
        if t.field == "updated" {
            continue;
        }
        if t.field == "kind" && t.cmp == Cmp::Eq {
            m.insert("kinds".into(), json!([t.value]));
            continue;
        }
        let v = filter_value(&t.value);
        let cond = match t.cmp {
            Cmp::Eq => v,
            Cmp::Not => json!({"ne": v}),
            Cmp::Lt => json!({"lt": v}),
            Cmp::Gt => json!({"gt": v}),
            Cmp::Has => json!({"contains": v}),
        };
        filter.insert(t.field.clone(), cond);
    }
    if !filter.is_empty() {
        m.insert("filter".into(), Value::Object(filter));
    }
    if !q.text.trim().is_empty() {
        m.insert("text".into(), json!(q.text.trim()));
    }
    m.insert("order".into(), json!(order_of(q)));
    Ok(Value::Object(m))
}

// ---- plan ops ----------------------------------------------------------------

fn put_reason(o: &mut Map<String, Value>, r: &Option<String>) {
    if let Some(r) = r {
        o.insert("reason".into(), json!(r));
    }
}

fn op_json(op: &Op) -> Res<Value> {
    let mut o = Map::new();
    let mut set = |k: &str, v: Value| {
        o.insert(k.into(), v);
    };
    match op {
        Op::Update {
            id,
            version,
            set: sets,
            unset,
            ..
        } => {
            set("op", json!("update"));
            set("id", json!(id));
            set("expected_version", json!(vtok(*version)));
            if !sets.is_empty() {
                let m: Map<String, Value> =
                    sets.iter().map(|(k, v)| (k.clone(), json_of(v))).collect();
                set("set", Value::Object(m));
            }
            if !unset.is_empty() {
                set("unset", json!(unset));
            }
        }
        Op::Close {
            id,
            version,
            status,
            resolution,
            ..
        } => {
            set("op", json!("close"));
            set("id", json!(id));
            set("expected_version", json!(vtok(*version)));
            set("resolution", json!(resolution));
            if let Some(s) = status {
                set("status", json!(s));
            }
        }
        Op::Reopen { id, version, .. } => {
            set("op", json!("reopen"));
            set("id", json!(id));
            set("expected_version", json!(vtok(*version)));
        }
        Op::Create { kind, fields } => {
            set("op", json!("create"));
            set("kind", json!(kind));
            let m: Map<String, Value> = fields
                .iter()
                .map(|(k, v)| (k.clone(), json_of(v)))
                .collect();
            set("fields", Value::Object(m));
        }
        Op::Link { from, ty, to, .. } => {
            set("op", json!("link"));
            set("from", json!(from));
            set("type", json!(ty));
            set("to", json!(to));
        }
        Op::Unlink { link, .. } => {
            set("op", json!("unlink"));
            set("link", json!(link));
        }
        Op::Ask {
            on,
            subject,
            choices,
            recommendation,
            ..
        } => {
            set("op", json!("ask"));
            set("on", json!([on]));
            let mut f = Map::new();
            f.insert("subject".into(), json!(subject));
            f.insert("choices".into(), json!(choices));
            if let Some(r) = recommendation {
                f.insert("recommendation".into(), json!(r));
            }
            set("fields", Value::Object(f));
        }
        Op::Answer {
            id,
            version,
            answer,
            ..
        } => {
            set("op", json!("answer"));
            set("id", json!(id));
            set("expected_version", json!(vtok(*version)));
            set("answer", json!(answer));
        }
        // saved views are kept on this Mac (saved_views.rs), never sent
        Op::SaveView { .. } | Op::DeleteView { .. } => {
            return Err(BackendError::new(
                "internal",
                "a saved-view op reached the server path",
            ));
        }
        Op::Undo { receipt } => {
            set("op", json!("undo"));
            set("receipt", json!(receipt));
        }
    }
    put_reason(&mut o, &op.reason().map(str::to_owned));
    Ok(Value::Object(o))
}

/// One readable line per preview entry of a plan.
fn preview_line(p: &Value) -> String {
    let id = p["id"].as_str().unwrap_or("");
    match p["op"].as_str().unwrap_or("") {
        "update" => {
            let ch: Vec<String> = p["changes"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|c| {
                            let show = |v: &Value| match v {
                                Value::Null => "-".to_string(),
                                Value::String(t) => t.clone(),
                                o => o.to_string(),
                            };
                            format!(
                                "{}: {} → {}",
                                c["field"].as_str().unwrap_or("?"),
                                show(&c["from"]),
                                show(&c["to"])
                            )
                        })
                        .collect()
                })
                .unwrap_or_default();
            format!("{id} {}", ch.join(", "))
        }
        "create" => format!(
            "new {} · {}",
            p["kind"].as_str().unwrap_or("ticket"),
            p["fields"]["subject"].as_str().unwrap_or("")
        ),
        "close" => format!(
            "{id} close ({} → {})",
            p["status"]["from"].as_str().unwrap_or("?"),
            p["status"]["to"].as_str().unwrap_or("?")
        ),
        "link" => format!(
            "link {} {} {}",
            p["from"].as_str().unwrap_or(""),
            p["type"].as_str().unwrap_or(""),
            p["to"].as_str().unwrap_or("")
        ),
        other => format!("{id} {other}").trim().to_string(),
    }
}

fn plan_of(p: &Value) -> Plan {
    let rows = p["preview"].as_array().cloned().unwrap_or_default();
    let mut knock = Vec::new();
    let mut ends = None;
    for r in &rows {
        for u in strs(&r["unblocks"]) {
            knock.push(format!("{u} unblocked"));
        }
        for c in strs(&r["open_children"]) {
            knock.push(format!("{c} is still open under it"));
        }
        if let Some(a) = r["ends_claim"]["agent"]
            .as_str()
            .or(r["ends_claim"].as_str())
        {
            ends = Some(display_agent(a));
        }
        if r["op"] == "close"
            && let (Some(a), Some(b)) = (r["status"]["from"].as_str(), r["status"]["to"].as_str())
        {
            knock.push(format!("{} {a} → {b}", r["id"].as_str().unwrap_or("")));
        }
    }
    let n = |k: &str| u32::try_from(p["counts"][k].as_u64().unwrap_or(0)).unwrap_or(0);
    Plan {
        plan_id: p["plan_id"].as_str().unwrap_or("").to_string(),
        expires_in_s: u32::try_from(p["expires_in_s"].as_u64().unwrap_or(0)).unwrap_or(0),
        preview: rows.iter().map(preview_line).collect(),
        effects: Effects {
            created: n("create"),
            updated: n("update"),
            linked: n("link"),
            closed: n("close"),
            spawned: n("spawned"),
        },
        knock_ons: knock,
        warnings: p["warnings"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|w| {
                        w["message"]
                            .as_str()
                            .or_else(|| w["code"].as_str())
                            .or_else(|| w.as_str())
                            .unwrap_or("warning")
                            .to_string()
                    })
                    .collect()
            })
            .unwrap_or_default(),
        ends_claim: ends,
        replanned: p["replanned"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|r| Replanned {
                        id: r["id"].as_str().unwrap_or("").to_string(),
                        from: ver(&r["from"]),
                        to: ver(&r["to"]),
                        others_changed: strs(&r["others_changed"]),
                    })
                    .collect()
            })
            .unwrap_or_default(),
    }
}

fn receipt_of(body: &Value, what: &str, undoable: bool) -> Receipt {
    let d = &body["data"];
    let n = body["mws"]["applied_count"].as_u64().unwrap_or(0);
    Receipt {
        id: d["ledger"]["receipt"].as_str().unwrap_or("").to_string(),
        summary: format!("{what} · {n} change{}", if n == 1 { "" } else { "s" }),
        created: strs(&d["created_ids"]),
        undoable: undoable && !d["undo"].is_null(),
    }
}

/// A ticket from `get view=full` and its `history`.
fn ticket_of(item: &Value, hist: &Value) -> Ticket {
    let row = row_of(item);
    let f = &item["fields"];
    let mut fields: BTreeMap<String, Val> = BTreeMap::new();
    let base: Vec<&str> = data::BASE_FIELDS.iter().map(|d| d.name).collect();
    if let Some(m) = f.as_object() {
        for (k, v) in m {
            if !base.contains(&k.as_str())
                && let Some(val) = value_of(field_type(&row.kind, k), v)
            {
                fields.insert(k.clone(), val);
            }
        }
    }
    // the view names the link type and the other end itself; the label is
    // the link's own note. Attachments are listed in their own section.
    let mut links: Vec<LinkVm> = item["links"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter(|l| l["type"] != "attachment")
                .map(|l| LinkVm {
                    id: l["lk"].as_str().unwrap_or("").to_string(),
                    ty: l["type"].as_str().unwrap_or("link").to_string(),
                    inward: false,
                    other: l["to"].as_str().unwrap_or("").to_string(),
                    label: l["note"].as_str().unwrap_or("").to_string(),
                })
                .collect()
        })
        .unwrap_or_default();
    links.extend(
        item["linked_from"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|l| l["type"] != "attachment")
            .map(|l| LinkVm {
                id: l["lk"].as_str().unwrap_or("").to_string(),
                ty: l["type"].as_str().unwrap_or("link").to_string(),
                inward: true,
                other: l["from"].as_str().unwrap_or("").to_string(),
                label: l["note"].as_str().unwrap_or("").to_string(),
            }),
    );
    // the server's full get carries the count and the last comment
    let last = &item["comments"]["last"];
    let count = item["comments"]["count"].as_u64().unwrap_or(0) as u32;
    let comments = if last.is_object() {
        vec![Comment {
            no: u32::try_from(last["no"].as_u64().unwrap_or(u64::from(count))).unwrap_or(count),
            by: display_agent(last["by"].as_str().unwrap_or("")),
            at: hhmm(last["t_local"].as_str()),
            body: last["body"].as_str().unwrap_or("").to_string(),
        }]
    } else {
        Vec::new()
    };
    let entries = hist["items"][0]["entries"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    // `changed_since_seen` is `{fields, by, reasons, changes:[{v, op, by, t,
    // changed, receipt, role, reason | reasons}]}`; the writes are Flynn's
    // to see, so none of them is his own.
    let changes: Vec<Change> = item["changed_since_seen"]["changes"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|c| {
                    let version = ver(&c["v"]);
                    let at = entries
                        .iter()
                        .find(|e| ver(&e["v"]) == version)
                        .map(|e| hhmm(e["t_local"].as_str()))
                        .unwrap_or_default();
                    let mut reasons = strs(&c["reasons"]);
                    reasons.extend(s(&c["reason"]));
                    Change {
                        version,
                        receipt: c["receipt"].as_str().unwrap_or("").to_string(),
                        agent: display_by_role(
                            c["by"].as_str().unwrap_or(""),
                            c["role"].as_str().unwrap_or("agent"),
                        ),
                        role: c["role"].as_str().unwrap_or("agent").to_string(),
                        op: c["op"].as_str().unwrap_or("").to_string(),
                        fields: strs(&c["changed"])
                            .into_iter()
                            .map(|f| FieldChange {
                                field: f.rsplit('/').next().unwrap_or(&f).to_string(),
                                from: None,
                                to: None,
                            })
                            .collect(),
                        reasons,
                        mine: false,
                        at: Some(at).filter(|a| !a.is_empty()),
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    Ticket {
        body: s(&f["body"]).unwrap_or_default(),
        origin_note: s(&f["origin_note"]).unwrap_or_default(),
        start: s(&f["start"]),
        planned: s(&f["planned"]),
        fields,
        holder: holder_of(&item["claim"]),
        epic: None,
        project: None,
        links,
        attachments: item["attachments"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|a| Attachment {
                blob: a["blob"].as_str().unwrap_or("").to_string(),
                filename: a["filename"].as_str().unwrap_or("").to_string(),
                mime: a["mime"].as_str().unwrap_or("").to_string(),
                lk: a["lk"].as_str().unwrap_or("").to_string(),
            })
            .filter(|a| a.blob.starts_with("blob:sha256:"))
            .collect(),
        comments,
        created: hhmm(item["created"]["t_local"].as_str()),
        created_by: display_agent(item["created"]["agent"].as_str().unwrap_or("")),
        updated_by: display_agent(item["updated"]["agent"].as_str().unwrap_or("")),
        history_len: u32::try_from(hist["items"][0]["total"].as_u64().unwrap_or(0)).unwrap_or(0),
        seen: ver(&item["seen"]),
        changes,
        row,
    }
}

fn builtin(id: &str, name: &str, terms: &[(&str, &str)]) -> SavedView {
    SavedView {
        id: id.into(),
        name: name.into(),
        query: Query {
            terms: terms
                .iter()
                .map(|(f, v)| flynnos_ui_core::tickets::Term {
                    field: (*f).into(),
                    cmp: Cmp::Eq,
                    value: (*v).into(),
                })
                .collect(),
            ..Query::default()
        },
        builtin: true,
        shared: false,
        v: 0,
    }
}

/// The largest picture PORTAL decodes (pixels): far over what a window asks.
const MAX_PICTURE_PX: u64 = 2048 * 4096;

/// A PNG from GRID as RGB, under size caps.
fn decode_png(png: &[u8]) -> Result<Picture, String> {
    // the size from the header first: nothing is allocated for a picture
    // over the caps (a decompression bomb)
    let (w, h) =
        image::ImageReader::with_format(std::io::Cursor::new(png), image::ImageFormat::Png)
            .into_dimensions()
            .map_err(|e| format!("the page picture has no readable size: {e}"))?;
    if w > 2048 || h > 4096 || u64::from(w) * u64::from(h) > MAX_PICTURE_PX {
        return Err(format!("the page picture is {w}x{h}, over the cap"));
    }
    let mut r = image::ImageReader::with_format(std::io::Cursor::new(png), image::ImageFormat::Png);
    let mut lim = image::Limits::default();
    lim.max_image_width = Some(2048);
    lim.max_image_height = Some(4096);
    lim.max_alloc = Some(MAX_PICTURE_PX * 4 + 1024 * 1024);
    r.limits(lim);
    let img = r
        .decode()
        .map_err(|e| format!("the page picture does not decode: {e}"))?
        .to_rgba8();
    Ok(Picture {
        width: img.width(),
        height: img.height(),
        rgba: std::sync::Arc::new(img.into_raw()),
    })
}

/// Standard base64 (padding optional, whitespace ignored).
pub fn b64_decode(s: &str) -> Option<Vec<u8>> {
    fn val(c: u8) -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    }
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in s.bytes().filter(|c| !c.is_ascii_whitespace()) {
        if c == b'=' {
            break;
        }
        acc = (acc << 6) | val(c)?;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

/// Standard base64 with padding.
pub fn b64_encode(b: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            s.push(if i <= c.len() {
                A[(n >> (18 - 6 * i) & 63) as usize] as char
            } else {
                '='
            });
        }
    }
    s
}

fn hex_of(blob: &str) -> Result<&str, String> {
    blob.strip_prefix("blob:sha256:")
        .filter(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| format!("{blob} is not a stored file"))
}

fn msg(e: BackendError) -> String {
    if e.code == "conflict" {
        return format!("conflict: {}", e.message);
    }
    match e.fix {
        Some(f) => format!("{} ({f})", e.message),
        None => e.message,
    }
}

impl McpTickets {
    /// A stored text file's bytes (`resources/read flynn://blob/...`, up to
    /// 1 MiB), if they are UTF-8.
    fn read_blob_text(&mut self, hex: &str) -> Option<String> {
        let uri = format!("flynn://blob/sha256:{hex}");
        let v = self.link().ok()?.read_resource(&uri, CALL).ok()?;
        let b = b64_decode(v["contents"][0]["blob"].as_str()?)?;
        if b.len() > 1024 * 1024 {
            return None;
        }
        String::from_utf8(b).ok()
    }
}

/// The shared viewer over MCP: `get @view/...`, `resources/read
/// flynn://view/...`, and a save as `upload` + plan/apply `revise`.
impl ViewSource for McpTickets {
    fn view_open(&mut self, blob: &str) -> Result<ViewDoc, String> {
        let hex = hex_of(blob)?;
        let body = self
            .call(
                "get",
                json!({"ids": [format!("@view/sha256:{hex}")], "max_bytes": 200_000}),
            )
            .map_err(msg)?;
        let f = &body["items"][0]["fields"];
        if !f.is_object() {
            return Err("GRID does not know this file".into());
        }
        let format = ViewFormat::parse(f["format"].as_str().unwrap_or(""));
        let mut note = f["renders_note"].as_str().map(str::to_owned);
        let v = &f["view"];
        if v["kind"] == "failed" || v["kind"] == "error" || v["kind"] == "deferred" {
            note.get_or_insert_with(|| v["reason"].as_str().unwrap_or("not shown").to_owned());
        }
        // get carries at most ~190 KB of text; an editable file (exact UTF-8
        // up to 1 MiB, GRID says) is read whole from its bytes instead, so
        // the editor never saves a cut copy
        let mut text = f["text"].as_str().map(str::to_owned);
        let mut editable = f["editable"] == true;
        if editable && f["text_truncated"] == true {
            match self.read_blob_text(hex) {
                Some(t) => text = Some(t),
                None => editable = false,
            }
        }
        Ok(ViewDoc {
            format,
            media: f["media"].as_str().unwrap_or("").to_owned(),
            size: f["size"].as_u64().unwrap_or(0),
            pages: f["pages"]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(1),
            text,
            editable,
            note,
        })
    }

    fn view_comment(&mut self, owner: &str, text: &str, key: &str) -> Result<(), String> {
        TicketsBackend::comment(self, owner, text, key)
            .map(|_| ())
            .map_err(msg)
    }

    fn view_page(&mut self, blob: &str, page: u32, width: u32) -> Result<Picture, String> {
        let hex = hex_of(blob)?;
        let uri = format!("flynn://view/sha256:{hex}/page/{page}?width={width}");
        let mut last = String::new();
        for attempt in 0..2 {
            let r = self.link().map_err(msg)?.read_resource(&uri, CALL);
            match r {
                Ok(v) => {
                    let b = v["contents"][0]["blob"]
                        .as_str()
                        .ok_or("GRID sent no picture")?;
                    let png = b64_decode(b).ok_or("the picture is not base64")?;
                    return decode_png(&png);
                }
                Err(LinkError::Closed(_) | LinkError::Timeout) if attempt == 0 => {
                    self.client = None;
                }
                Err(e) => {
                    last = e.to_string();
                    if matches!(e, LinkError::Closed(_) | LinkError::Timeout) {
                        self.client = None;
                    }
                    break;
                }
            }
        }
        Err(last)
    }

    fn view_texts(&mut self, blob: &str) -> Result<Vec<String>, String> {
        let hex = hex_of(blob)?;
        let body = self
            .call(
                "get",
                json!({"ids": [format!("@view/sha256:{hex}/text")], "max_bytes": 200_000}),
            )
            .map_err(msg)?;
        let f = &body["items"][0]["fields"];
        if let Some(t) = f["view"]["texts"].as_array() {
            return Ok(t
                .iter()
                .map(|x| x.as_str().unwrap_or("").to_owned())
                .collect());
        }
        if let Some(t) = f["text"].as_str() {
            return Ok(vec![t.to_owned()]);
        }
        Err(f["view"]["reason"].as_str().unwrap_or("no text").to_owned())
    }

    fn view_save(
        &mut self,
        lk: &str,
        from: &str,
        filename: &str,
        text: &str,
        key: &str,
    ) -> Result<(String, String), String> {
        let up = self
            .call(
                "upload",
                json!({"files": [{"base64": b64_encode(text.as_bytes()), "filename": filename}],
                    "idempotency_key": format!("{key}-up")}),
            )
            .map_err(msg)?;
        let new = up["data"]["blobs"][0]["blob"]
            .as_str()
            .ok_or("the upload returned no blob")?
            .to_owned();
        let plan = self
            .call(
                "plan",
                json!({"ops": [{"op": "revise", "link": lk, "from": from, "blob": new}]}),
            )
            .map_err(msg)?;
        // a revise that would do nothing, or anything the plan warns about,
        // is not applied unseen
        if let Some(w) = plan["warnings"].as_array().and_then(|w| w.first()) {
            return Err(format!(
                "not saved: {}",
                w["message"].as_str().unwrap_or("the plan has a warning")
            ));
        }
        let r = self
            .call(
                "apply",
                json!({"plan_id": plan["plan_id"], "idempotency_key": key}),
            )
            .map_err(msg)?;
        let replayed = r["mws"]["replayed"] == true;
        if !replayed && r["mws"]["applied_count"].as_u64().unwrap_or(0) == 0 {
            return Err("not saved: the server applied nothing".into());
        }
        // the new attachment link: on the ticket this save touched only
        let ticket = r["mws"]["items"][0]["id"].as_str().map(str::to_owned);
        let new_lk = ticket
            .and_then(|id| self.call("get", json!({"ids": [id], "view": "work"})).ok())
            .and_then(|g| {
                g["items"][0]["attachments"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|a| a["blob"] == new.as_str())
                    .and_then(|a| a["lk"].as_str())
                    .map(str::to_owned)
            })
            // saved; the window reloads the ticket to find it
            .unwrap_or_default();
        Ok((new, new_lk))
    }
}

impl TicketsBackend for McpTickets {
    fn is_owner(&self) -> bool {
        // MCP carries no owner proof (F-015); see the module docs.
        false
    }

    fn views(&mut self) -> Res<Vec<SavedView>> {
        self.saved.reload();
        let mut v = vec![
            builtin("inbox", "inbox", &[("lane", "ideas")]),
            builtin("ready", "ready", &[("ready", "true")]),
            builtin("overdue", "overdue", &[("overdue", "true")]),
            builtin(
                "waiting-on-owner",
                "waiting on Flynn",
                &[("lane", "needs_flynn")],
            ),
        ];
        v.extend(self.saved.list().iter().cloned());
        Ok(v)
    }

    fn capture(&mut self, subjects: &[String], key: &str) -> Res<Receipt> {
        let ops: Vec<Value> = subjects
            .iter()
            .map(|s| json!({"op": "capture", "subject": s}))
            .collect();
        let b = self.call("apply", json!({"ops": ops, "idempotency_key": key}))?;
        Ok(receipt_of(&b, "captured", true))
    }

    fn today(&self) -> String {
        let t = self.today.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if t.is_empty() {
            crate::text::local_date_today()
        } else {
            t
        }
    }

    fn find(&mut self, query: &Query) -> Res<Page> {
        if self
            .today
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_empty()
        {
            self.refresh_today();
        }
        let mut q = query_json(query)?;
        q["fields"] = json!(ROW_FIELDS);
        q["seen"] = json!(true);
        q["limit"] = json!(query.limit.clamp(1, MAX_LIMIT));
        // The server cannot filter on `updated`, and a row carries no update
        // time to filter on here. So a query that asked for a recent window
        // (the lanes' Done window) gets the most recently updated page,
        // newest first, and no more.
        let windowed = query.terms.iter().any(|t| t.field == "updated");
        if windowed {
            q["order"] = json!("-updated");
            q["limit"] = json!(RECENT_PAGE);
        }
        if let Some(c) = &query.cursor {
            q["cursor"] = json!(c);
        }
        // only tickets: the ledger also holds Codex articles, projects and
        // steps (their own views; no lanes, no ticket links). `find` takes
        // at most 10 kinds, fewer than the tickets plugin has, so the rest
        // are dropped here. A page left empty by that, with more to come,
        // reads the next one (a few at most).
        let mut dropped_any = false;
        let mut pages_read = 0;
        loop {
            let r = self.find_one(q.clone())?;
            pages_read += 1;
            let all = r["rows"].as_array().map_or(0, Vec::len);
            let rows: Vec<Row> = r["rows"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(row_of)
                        .filter(|row| data::kind_info(&row.kind).is_some())
                        .collect()
                })
                .unwrap_or_default();
            dropped_any |= rows.len() < all;
            let next = if windowed { None } else { s(&r["next_cursor"]) };
            if rows.is_empty()
                && pages_read < 5
                && let Some(c) = &next
            {
                q["cursor"] = json!(c);
                continue;
            }
            return Ok(Page {
                // the server's total counts other kinds too: when some were
                // dropped, claim only what is listed (more come by cursor)
                count: if dropped_any {
                    rows.len()
                } else {
                    r["counts"]["total"]
                        .as_u64()
                        .map_or(rows.len(), |n| n as usize)
                },
                next_cursor: next,
                truncated: r["truncated"].as_bool().unwrap_or(false),
                rows,
            });
        }
    }

    fn get(&mut self, id: &str) -> Res<Ticket> {
        let b = self.call("get", json!({"ids": [id], "view": "full", "seen": true}))?;
        let item = b["items"][0].clone();
        if item.is_null() {
            return Err(BackendError::new(
                "not_found",
                format!("{id} was not found"),
            ));
        }
        let hist = self
            .call("history", json!({"ids": [id], "limit": 50}))
            .unwrap_or(Value::Null);
        Ok(ticket_of(&item, &hist))
    }

    fn categories(&mut self) -> Res<Vec<String>> {
        let b = self.call("get", json!({"ids": ["@categories"]}))?;
        Ok(b["items"][0]["fields"]["categories"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|c| c["code"].as_str().or_else(|| c.as_str()).map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default())
    }

    fn pick(&mut self, kind: PickKind, text: &str) -> Res<Vec<PickItem>> {
        let mut q = json!({"state": "any", "limit": 20, "fields": ["id", "subject"]});
        match kind {
            PickKind::Ticket => {}
            PickKind::Asset => {
                q["kinds"] = json!(["asset"]);
                q["fields"] = json!(["id", "name"]);
            }
        }
        if !text.trim().is_empty() {
            q["text"] = json!(text.trim());
        }
        let r = self.find_one(q)?;
        Ok(r["rows"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|x| PickItem {
                        id: x["id"].as_str().unwrap_or("").to_string(),
                        label: x["subject"]
                            .as_str()
                            .or_else(|| x["fields"]["subject"].as_str())
                            // an asset's label is its name
                            .or_else(|| x["name"].as_str())
                            .unwrap_or("")
                            .to_string(),
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    fn plan(&mut self, ops: &[Op]) -> Res<Plan> {
        let is_view = |o: &Op| matches!(o, Op::SaveView { .. } | Op::DeleteView { .. });
        if ops.iter().any(is_view) {
            if !ops.iter().all(is_view) {
                return Err(BackendError::new(
                    "unsupported",
                    "saved views are kept on this Mac: change them on their own",
                ));
            }
            let now = std::time::Instant::now();
            self.local_plans.retain(|p| p.until > now);
            self.saved.reload();
            let mut preview = Vec::new();
            let mut planned = Vec::new();
            for o in ops {
                match o {
                    Op::SaveView {
                        name,
                        query,
                        shared,
                        ..
                    } => {
                        preview.push(format!("save view {name}"));
                        planned.push(crate::saved_views::ViewOp::Save {
                            name: name.clone(),
                            query: query.clone(),
                            shared: *shared,
                            expect: self.saved.version_of_name(name),
                        });
                    }
                    Op::DeleteView { id, version, .. } => {
                        let name = self
                            .saved
                            .find(id)
                            .map_or_else(|| id.clone(), |v| v.name.clone());
                        preview.push(format!("delete view {name}"));
                        planned.push(crate::saved_views::ViewOp::Delete {
                            id: id.clone(),
                            expect: *version,
                        });
                    }
                    _ => {}
                }
            }
            // ids only ever count up, so a lapsed or applied plan's id is never reused
            let plan_id = format!("local-{}", self.next_local);
            self.next_local += 1;
            self.local_plans.push(LocalPlan {
                id: plan_id.clone(),
                ops: planned,
                until: now + Duration::from_secs(LOCAL_PLAN_SECS),
            });
            return Ok(Plan {
                plan_id,
                expires_in_s: LOCAL_PLAN_SECS as u32,
                preview,
                ..Plan::default()
            });
        }
        let ops: Vec<Value> = ops.iter().map(op_json).collect::<Res<_>>()?;
        let b = self.call("plan", json!({"ops": ops}))?;
        Ok(plan_of(&b))
    }

    fn apply(&mut self, plan_id: &str, key: &str) -> Res<Receipt> {
        if plan_id.starts_with("local-") {
            let now = std::time::Instant::now();
            let Some(i) = self.local_plans.iter().position(|p| p.id == plan_id) else {
                return Err(BackendError::new(
                    "not_found",
                    "that plan is gone or was already applied; make the change again",
                ));
            };
            let plan = self.local_plans.remove(i);
            if plan.until <= now {
                return Err(BackendError::new(
                    "expired",
                    "that plan lapsed; make the change again",
                ));
            }
            let done = self.saved.apply(&plan.ops).map_err(|e| {
                let code = if e.starts_with("conflict") {
                    "conflict"
                } else {
                    "invalid_argument"
                };
                BackendError::new(code, &e)
            })?;
            let mut created = Vec::new();
            let mut said = Vec::new();
            for d in done {
                match d {
                    crate::saved_views::Done::Saved { id, name } => {
                        said.push(format!("saved view {name}"));
                        created.push(id);
                    }
                    crate::saved_views::Done::Deleted { name } => {
                        said.push(format!("deleted view {name}"));
                    }
                }
            }
            return Ok(Receipt {
                id: format!("rc-{plan_id}"),
                summary: said.join(", "),
                created,
                undoable: false,
            });
        }
        let b = self.call("apply", json!({"plan_id": plan_id, "idempotency_key": key}))?;
        Ok(receipt_of(&b, "applied", true))
    }

    fn comment(&mut self, id: &str, body: &str, key: &str) -> Res<Receipt> {
        let b = self.call(
            "comment",
            json!({"comments": [{"id": id, "body": body}], "idempotency_key": key}),
        )?;
        Ok(receipt_of(&b, "commented", false))
    }

    fn release(&mut self, claims: &[ClaimRef], reason: &str, key: &str) -> Res<Receipt> {
        let cl: Vec<Value> = claims
            .iter()
            .map(|c| match &c.token {
                Some(t) => json!({"claim": c.claim, "token": t}),
                None => json!({"claim": c.claim}),
            })
            .collect();
        let mut args = json!({"claims": cl, "idempotency_key": key});
        if !reason.trim().is_empty() {
            args["reason"] = json!(reason);
        }
        let b = self.call("release", args)?;
        Ok(receipt_of(&b, "released", false))
    }

    fn complete_path(&mut self, partial: &str) -> Vec<String> {
        crate::local_files::complete(partial)
    }

    fn attach_file(&mut self, id: &str, path: &str, key: &str, confirmed: bool) -> Res<String> {
        let (name, bytes) = crate::local_files::read_for_upload(path)
            .map_err(|m| BackendError::new("invalid_argument", m))?;
        let up = self.call(
            "upload",
            json!({"files": [{"base64": b64_encode(&bytes), "filename": name}],
                "idempotency_key": format!("{key}-up")}),
        )?;
        let blob = up["data"]["blobs"][0]["blob"]
            .as_str()
            .ok_or_else(|| BackendError::new("unavailable", "the upload returned no blob"))?
            .to_owned();
        let plan = self.call(
            "plan",
            json!({"ops": [{"op": "attach", "id": id, "blob": blob, "filename": name}]}),
        )?;
        let Some(plan_id) = plan["plan_id"].as_str().map(str::to_owned) else {
            return Err(BackendError::new("unexpected", "the server made no plan"));
        };
        // warnings are shown, and applied only once Flynn confirms
        let warnings: Vec<String> = plan["warnings"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|w| w["message"].as_str().map(str::to_owned))
            .collect();
        if !warnings.is_empty() && !confirmed {
            return Err(BackendError::new("confirm", warnings.join("; ")));
        }
        let r = self.call("apply", json!({"plan_id": plan_id, "idempotency_key": key}))?;
        if r["mws"]["replayed"] != true && r["mws"]["applied_count"].as_u64().unwrap_or(0) == 0 {
            return Err(BackendError::new(
                "unavailable",
                "the server attached nothing",
            ));
        }
        Ok(name)
    }

    fn mark_seen(&mut self, items: Option<&[(String, u32)]>, key: &str) -> Res<usize> {
        if self.read_only.load(Ordering::Acquire) {
            // nothing can be written on this key; not worth an error per ticket
            return Ok(0);
        }
        let op = match items {
            None => json!({"op": "mark_seen", "all": true}),
            Some(list) => {
                let m: Map<String, Value> = list
                    .iter()
                    .map(|(id, v)| (id.clone(), json!(vtok(*v))))
                    .collect();
                json!({"op": "mark_seen", "items": m})
            }
        };
        let b = self.call("apply", json!({"ops": [op], "idempotency_key": key}))?;
        Ok(b["data"]["moved"].as_u64().unwrap_or(0) as usize)
    }
}

/// Fresh full tickets views over one shared link: the key sweep starts every
/// probe from a new view (a new model) without a new child process each time.
#[cfg(feature = "sweep")]
pub struct TicketsFactory {
    backend: std::rc::Rc<std::cell::RefCell<McpTickets>>,
    read_only: Arc<AtomicBool>,
}

#[cfg(feature = "sweep")]
impl TicketsFactory {
    pub fn new(spec: CommandSpec) -> TicketsFactory {
        let backend = McpTickets::new(spec);
        let read_only = backend.read_only_flag();
        TicketsFactory {
            backend: std::rc::Rc::new(std::cell::RefCell::new(backend)),
            read_only,
        }
    }

    /// A new tickets view; it loads its list at once, on the shared link.
    pub fn lens(&self) -> Box<dyn flynnos_ui_core::Lens> {
        Box::new(LiveTicketsLens {
            inner: flynnos_ui_core::tickets::TicketsLens::new(Box::new(self.backend.clone())),
            read_only: Arc::clone(&self.read_only),
        })
    }
}

/// The full tickets view with PORTAL's read-only banner: when the server has
/// refused a write as `read_only`, the status line says so and stays up.
pub struct LiveTicketsLens {
    inner: flynnos_ui_core::tickets::TicketsLens,
    read_only: Arc<AtomicBool>,
}

/// What the banner says.
pub const READ_ONLY_BANNER: &str =
    "READ-ONLY · this PORTAL key cannot write; the server refuses edits";

impl LiveTicketsLens {
    /// The lens over a new link of its own. It loads the list at once.
    pub fn new(spec: CommandSpec) -> LiveTicketsLens {
        let backend = McpTickets::new(spec);
        let read_only = backend.read_only_flag();
        LiveTicketsLens {
            inner: flynnos_ui_core::tickets::TicketsLens::new(Box::new(backend)),
            read_only,
        }
    }
}

impl flynnos_ui_core::Lens for LiveTicketsLens {
    fn id(&self) -> &'static str {
        self.inner.id()
    }
    fn register(
        &self,
        r: &mut flynnos_ui_core::Registrar<'_>,
    ) -> Result<(), flynnos_ui_core::RegistryError> {
        self.inner.register(r)
    }
    fn panel_body(&self, panel: flynnos_ui_core::PanelId) -> Option<flynnos_ui_core::view::Body> {
        let mut b = self.inner.panel_body(panel);
        if self.read_only.load(Ordering::Acquire)
            && let Some(flynnos_ui_core::view::Body::Tickets(vm)) = &mut b
        {
            vm.status = Some(flynnos_ui_core::Span::new(
                READ_ONLY_BANNER,
                flynnos_ui_core::Role::Warn,
            ));
        }
        b
    }
    fn run(
        &mut self,
        a: &flynnos_ui_core::actions::ActionId,
    ) -> flynnos_ui_core::lens::LensOutcome {
        self.inner.run(a)
    }
    fn wants_text(&self, o: &str) -> bool {
        self.inner.wants_text(o)
    }
    fn text_key(
        &mut self,
        o: &str,
        k: flynnos_ui_core::KeyPress,
    ) -> Option<flynnos_ui_core::lens::LensOutcome> {
        self.inner.text_key(o, k)
    }
    fn paste(&mut self, o: Option<&str>, t: &str) -> Option<flynnos_ui_core::lens::LensOutcome> {
        self.inner.paste(o, t)
    }
    fn overlay_body(&self, o: &str) -> Option<flynnos_ui_core::view::Body> {
        self.inner.overlay_body(o)
    }
    fn overlay_alive(&self, o: &str) -> bool {
        self.inner.overlay_alive(o)
    }
    fn overlay_closed(&mut self, o: &str) {
        self.inner.overlay_closed(o);
    }
    fn tick(&mut self, ms: u64) {
        self.inner.tick(ms);
    }
    fn cell_px(&mut self, w: u16, h: u16) {
        self.inner.cell_px(w, h);
    }
    fn screen_size(&mut self, cols: u16, rows: u16) {
        self.inner.screen_size(cols, rows);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #255: a refused plan shows what is wrong (each problem's message and
    /// its fix), not "1 problem(s); no plan was made".
    #[test]
    fn a_refused_plan_shows_its_problems() {
        let body = json!({"error": {"code": "illegal_state",
            "message": "1 problem(s); no plan was made, nothing was written",
            "problems": [{"path": "/ops/0/id", "code": "illegal_state",
                "message": "FT-7 is closed", "fix": "reopen it first"}]}});
        let e = refusal(&body);
        assert_eq!(e.message, "FT-7 is closed");
        assert_eq!(e.fix.as_deref(), Some("reopen it first"));
        let many: Vec<Value> = (1..=5)
            .map(|i| json!({"message": format!("p{i}")}))
            .collect();
        let e =
            refusal(&json!({"error": {"code": "x", "message": "5 problem(s)", "problems": many}}));
        assert_eq!(e.message, "p1; p2; p3 (and 2 more)");
        // no problems: the message as before
        let e = refusal(&json!({"error": {"code": "x", "message": "plain"}}));
        assert_eq!(e.message, "plain");
    }

    /// A conflict row now carries `overlap` (no `changed`); the portal's
    /// overlap rows come from it.
    #[test]
    fn a_conflict_row_overlap_fills_the_portal_overlap() {
        let body = json!({"error": {"code": "conflict", "message": "changed",
            "conflicts": [{"at": "/ops/0", "changed_by": {"agent": "claude",
                "t_local": "2026-12-06T15:40:00.000-07:00"},
                "overlap": [{"field": "priority", "by": "claude"}],
                "current_state": {"fields": {"priority": "urgent"}}}]}});
        let e = refusal(&body);
        assert_eq!(e.overlap.len(), 1);
        assert_eq!(e.overlap[0].field, "priority");
        assert_eq!(e.overlap[0].current, "urgent");
        assert_eq!(e.overlap[0].at, "15:40");
    }
}

#[cfg(test)]
mod saved_view_tests {
    use super::*;

    fn backend(name: &str) -> (McpTickets, std::path::PathBuf) {
        let d = std::env::temp_dir().join(format!("portal-sv-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let p = d.join("saved-views.json");
        let spec = CommandSpec {
            program: "/nonexistent/flynnos-mcp".into(),
            args: vec![],
        };
        (McpTickets::new(spec).with_views_file(Some(p.clone())), p)
    }

    fn save(name: &str) -> Op {
        Op::SaveView {
            name: name.into(),
            query: Query::default(),
            shared: false,
            reason: None,
        }
    }

    #[test]
    fn a_saved_view_is_planned_and_applied_here_and_listed() {
        let (mut b, p) = backend("a");
        // no server is needed: the link is never opened
        let plan = b.plan(&[save("my tasks")]).unwrap();
        assert_eq!(plan.preview, ["save view my tasks"]);
        assert!(!plan.needs_preview());
        let rc = b.apply(&plan.plan_id, "k1").unwrap();
        assert_eq!(rc.created, ["VW-1"]);
        let views = b.views().unwrap();
        assert!(
            views
                .iter()
                .any(|v| v.id == "VW-1" && v.name == "my tasks" && !v.builtin)
        );
        assert!(views.iter().any(|v| v.builtin), "the built-ins stay");
        // it outlives the backend
        let (c, _) = (
            McpTickets::new(CommandSpec {
                program: "x".into(),
                args: vec![],
            })
            .with_views_file(Some(p.clone())),
            (),
        );
        let mut c = c;
        assert!(c.views().unwrap().iter().any(|v| v.name == "my tasks"));
        // and deletes
        let plan = b
            .plan(&[Op::DeleteView {
                id: "VW-1".into(),
                version: 1,
                reason: None,
            }])
            .unwrap();
        assert_eq!(plan.preview, ["delete view my tasks"]);
        b.apply(&plan.plan_id, "k2").unwrap();
        assert!(!b.views().unwrap().iter().any(|v| v.id == "VW-1"));
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    #[test]
    fn local_plan_ids_are_never_reused_and_an_applied_plan_is_gone() {
        let (mut b, p) = backend("ids");
        let a = b.plan(&[save("a")]).unwrap().plan_id;
        let bb = b.plan(&[save("b")]).unwrap().plan_id;
        b.apply(&a, "k").unwrap();
        let c = b.plan(&[save("c")]).unwrap().plan_id;
        assert!(c != bb && c != a, "{a} {bb} {c}");
        // applying c saves c, not b
        b.apply(&c, "k").unwrap();
        let names: Vec<String> = b.views().unwrap().into_iter().map(|v| v.name).collect();
        assert!(names.contains(&"c".to_string()) && names.contains(&"a".to_string()));
        assert!(!names.contains(&"b".to_string()));
        // a plan applies once
        assert!(b.apply(&a, "k").is_err());
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }

    #[test]
    fn a_view_op_mixed_with_a_server_op_is_refused_in_words() {
        let (mut b, p) = backend("m");
        let mixed = [
            save("x"),
            Op::Close {
                id: "FT-1".into(),
                version: 1,
                status: None,
                resolution: "done".into(),
                reason: None,
            },
        ];
        let e = b.plan(&mixed).unwrap_err();
        assert!(e.to_string().contains("on their own"), "{e}");
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
    }
}
