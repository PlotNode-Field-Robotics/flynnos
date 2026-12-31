//! Forms for small questions (FT-207): when a write needs a small answer only
//! Flynn can give, the server puts it to the caller's client as an MCP
//! elicitation, form mode. What comes back is the client's answer: the server
//! cannot tell Flynn from anything else behind the client.
//!
//! Spec: MCP 2025-11-25 `client/elicitation` (the server sends
//! `elicitation/create` with `mode: "form"` and a flat `requestedSchema`, only
//! to a client that declared the `elicitation` capability at initialization;
//! the answer is `accept` with content, `decline` or `cancel`) and MCP
//! 2026-07-28 `client/elicitation` (the same request travels inside an
//! `InputRequiredResult` of a multi round-trip request; the client declares
//! the capability in `_meta` on every request, and retries the call with the
//! answer in `inputResponses`). Both revisions forbid asking for passwords,
//! API keys, tokens or payment credentials in form mode, and ask servers to
//! check the answer against the schema they sent. This module does both.
//!
//! The one use built so far is "is this what you said?" for words an agent
//! relayed (RL-18): `apply {"ops":[{"op":"confirm_words","id":"F-58"}]}`. A
//! yes moves the decision's `words_label` from `relayed` to
//! `relayed_form_yes`. That label means only that the calling agent's client
//! returned yes to the form: not signed, not owner proof (RL-55), below a
//! passkey signature (`owner_confirmed`). The write is the calling agent's,
//! so every owner-only action (RL-56, RL-60, rule confirms) stays closed to
//! it, and rule RC-015 refuses the label from any writer but the server's own
//! form write (role `agent_form`, which no op, Portal route or import can
//! reach). Decline, cancel, "no", a timeout or a client without the
//! capability write nothing.
//!
//! In 2026-07-28 the server only accepts an `inputResponses` entry for a
//! question it asked (a random nonce in the key, single use, bound to the
//! caller, the item and the words), and a retry under the same idempotency key
//! replays the stored result.
//!
//! A second use is written and switched off ([`ASK_FORMS`]): `ask_round` with
//! `form: true` puts the round itself to him, and the picks come back labelled
//! `relayed_form_yes`, with no words, because he typed none.
//!
//! Only this module's allowlisted schemas are ever sent ([`check_schema`]).

use crate::core::{Core, Ident, arg_refused, vtok};
use crate::result::{read_ok, write_done, write_refused};
use flynnos_tron::said::ASK_OP;
use rmcp::model::{
    CallToolResult, ClientResult, ElicitRequest, ElicitRequestParams, ElicitResult,
    ElicitationAction, InputRequest, InputRequiredResult, InputResponses, ProtocolVersion,
    ServerRequest,
};
use rmcp::service::{Peer, PeerRequestOptions, RequestContext, RoleServer};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The apply op that starts a "is this what you said?" form.
pub const OP: &str = "confirm_words";
/// The label a client's yes writes (rule RC-015 guards it).
pub const LABEL: &str = flynnos_records::kinds::FORM_LABEL;
/// Why the form write was made, as the ledger keeps it.
pub const REASON: &str = "the calling agent's client returned yes to the form \"is this what you said?\"; not signed, not owner proof; words unchanged";
/// Whether `ask_round` may show its round as a form. Off until it is known
/// that his app shows forms from this server.
pub const ASK_FORMS: bool = false;
/// The most questions one form holds.
const FORM_QUESTIONS: usize = 4;
/// Question properties: a form's property names are letters only.
const PROPS: [&str; FORM_QUESTIONS] = ["q_a", "q_b", "q_c", "q_d"];
/// How long a session-mode form waits for Flynn before it counts as no answer.
pub const ASK_TIMEOUT: Duration = Duration::from_secs(300);

const WORDS_SHOWN: usize = 1200;
const MESSAGE_MAX: usize = 1500;

/// One form to put to Flynn.
#[derive(Clone, Debug, PartialEq)]
pub struct FormRequest {
    /// Names the question; the answer comes back under it (multi round trip).
    pub key: String,
    /// The text shown. It starts with `lead`.
    pub message: String,
    /// The part of `message` the server wrote itself (the rest quotes a
    /// record); the secret check scans it.
    pub lead: String,
    /// A flat object schema; passes [`check_schema`] before it is sent.
    pub schema: Value,
}

/// What the client says came of it.
#[derive(Clone, Debug, PartialEq)]
pub enum Reply {
    Accept(Value),
    Decline,
    Cancel,
}

/// The form could not be put (transport, timeout, a client that failed it).
#[derive(Clone, Debug, PartialEq)]
pub struct AskErr(pub &'static str);

/// Puts one form to the client and waits (runs on a blocking thread).
pub type Ask = Box<dyn Fn(&FormRequest) -> Result<Reply, AskErr> + Send>;

/// How a call can reach Flynn.
pub enum Mode {
    /// The client did not declare the capability (or the call came through a
    /// door that has no client in front of it): no form is sent.
    Unavailable,
    /// 2025-11-25 session: a request to the client, awaited here.
    Session(Ask),
    /// 2026-07-28: answer the call with an `InputRequiredResult`; the retry
    /// carries the answer.
    Mrtr,
}

/// What a tool call knows about reaching Flynn, set by the transport around
/// the call ([`run_with`]).
pub struct FormCtx {
    pub mode: Mode,
    /// `inputResponses` of a retried call (multi round trip), by key.
    pub answers: BTreeMap<String, Value>,
    pending: RefCell<Option<FormRequest>>,
}

impl FormCtx {
    pub fn new(mode: Mode, answers: BTreeMap<String, Value>) -> FormCtx {
        FormCtx {
            mode,
            answers,
            pending: RefCell::new(None),
        }
    }
}

thread_local! {
    static CTX: RefCell<Option<Rc<FormCtx>>> = const { RefCell::new(None) };
}

/// Runs `f` (a synchronous tool call) with `ctx` in reach of the handlers on
/// this thread. Returns the form a multi round-trip handler left to ask, if
/// any: the transport then answers with an `InputRequiredResult` instead.
pub fn run_with<R>(ctx: FormCtx, f: impl FnOnce() -> R) -> (R, Option<FormRequest>) {
    struct Clear;
    impl Drop for Clear {
        fn drop(&mut self) {
            CTX.with(|c| *c.borrow_mut() = None);
        }
    }
    let rc = Rc::new(ctx);
    CTX.with(|c| *c.borrow_mut() = Some(rc.clone()));
    let _clear = Clear;
    let r = f();
    let pending = rc.pending.borrow_mut().take();
    (r, pending)
}

fn current() -> Option<Rc<FormCtx>> {
    CTX.with(|c| c.borrow().clone())
}

/// Does the client's elicitation capability include form mode? An empty
/// `elicitation: {}` means form mode only (both revisions).
fn can_form(caps: &rmcp::model::ClientCapabilities) -> bool {
    caps.elicitation
        .as_ref()
        .is_some_and(|e| e.form.is_some() || e.url.is_none())
}

/// The form context for one request: the mode its client allows, and the
/// answers a multi round-trip retry brought.
pub fn ctx_for(
    context: &RequestContext<RoleServer>,
    answers: Option<InputResponses>,
    runtime: tokio::runtime::Handle,
) -> FormCtx {
    let answers = answers.unwrap_or_default().into_iter().collect();
    let declared = context.client_capabilities().is_some_and(|c| can_form(&c));
    if !declared {
        return FormCtx::new(Mode::Unavailable, answers);
    }
    if context.protocol_version() == Some(ProtocolVersion::V_2026_07_28) {
        return FormCtx::new(Mode::Mrtr, answers);
    }
    let peer = context.peer.clone();
    FormCtx::new(
        Mode::Session(Box::new(move |req| ask(&peer, &runtime, req))),
        answers,
    )
}

fn params_of(req: &FormRequest) -> Result<ElicitRequestParams, AskErr> {
    check_schema(&req.lead, &req.message, &req.schema)
        .map_err(|_| AskErr("the form was not allowed"))?;
    serde_json::from_value(json!({
        "mode": "form",
        "message": req.message,
        "requestedSchema": req.schema,
    }))
    .map_err(|_| AskErr("the form could not be built"))
}

fn ask(
    peer: &Peer<RoleServer>,
    runtime: &tokio::runtime::Handle,
    req: &FormRequest,
) -> Result<Reply, AskErr> {
    let params = params_of(req)?;
    let peer = peer.clone();
    runtime.block_on(async move {
        let handle = peer
            .send_request_with_option(
                ServerRequest::ElicitRequest(ElicitRequest::new(params)),
                PeerRequestOptions::with_timeout(ASK_TIMEOUT),
            )
            .await
            .map_err(|_| AskErr("the client did not take the form"))?;
        match handle.await_response().await {
            Ok(ClientResult::ElicitResult(r)) => Ok(reply_of(r)),
            Ok(_) => Err(AskErr("the client answered with something else")),
            Err(_) => Err(AskErr("no answer came back in time")),
        }
    })
}

fn reply_of(r: ElicitResult) -> Reply {
    match r.action {
        ElicitationAction::Accept => Reply::Accept(r.content.unwrap_or(Value::Null)),
        ElicitationAction::Decline => Reply::Decline,
        _ => Reply::Cancel,
    }
}

/// A multi round-trip answer from `inputResponses`.
fn reply_from_json(v: &Value) -> Option<Reply> {
    serde_json::from_value::<ElicitResult>(v.clone())
        .ok()
        .map(reply_of)
}

/// The `InputRequiredResult` that puts `form` to a 2026-07-28 client.
pub fn input_required(form: &FormRequest) -> Option<InputRequiredResult> {
    let params = params_of(form).ok()?;
    let mut reqs = BTreeMap::new();
    reqs.insert(
        form.key.clone(),
        InputRequest::Elicitation(ElicitRequest::new(params)),
    );
    Some(InputRequiredResult::from_input_requests(reqs))
}

// ---------------------------------------------------------------------------
// the schema allowlist

/// Fragments that mark a secret. A form never asks for one (both revisions of
/// the spec forbid it in form mode), so nothing the server writes into a form
/// (property names, titles, descriptions, enum values, the lead of the
/// message) may contain one, as a substring, in any case. Coarse on purpose:
/// a false refusal costs a rewording, a missed secret costs more.
const SECRET_FRAGMENTS: &[&str] = &[
    "password",
    "passwd",
    "passcode",
    "passphrase",
    "secret",
    "token",
    "key",
    "card",
    "cvv",
    "iban",
    "acct",
    "account",
    "routing",
    "pin",
    "otp",
    "code",
    "ssn",
    "credential",
    "private",
    "seed",
];

fn secret_named(s: &str) -> bool {
    let n = s.to_ascii_lowercase();
    SECRET_FRAGMENTS.iter().any(|w| n.contains(w))
}

/// The only schemas the server sends: a flat object of one to four
/// properties; each a string with a closed `enum` (two to twelve values), a
/// short string (`maxLength` at most 200, no `format`), or a boolean. No
/// defaults (a pre-filled yes is not an answer), no nesting, no arrays, no
/// numbers, and nothing the server wrote into it (`lead`, names, titles,
/// descriptions, enum values) that reads like a password, key, token or card.
/// `message` is the whole text shown; `lead` is the server-authored part of
/// it (the rest quotes a record, which is not scanned). Checked before every
/// send, so an answer can never be a secret.
pub fn check_schema(lead: &str, message: &str, schema: &Value) -> Result<(), String> {
    if lead.is_empty() || !message.starts_with(lead) {
        return Err("the message must start with its server-written lead".into());
    }
    if secret_named(lead) {
        return Err("the message lead reads like a request for a secret".into());
    }
    if message.chars().count() > MESSAGE_MAX {
        return Err(format!(
            "the message must be at most {MESSAGE_MAX} characters"
        ));
    }
    let Some(o) = schema.as_object() else {
        return Err("the schema must be an object".into());
    };
    if let Some(k) = o
        .keys()
        .find(|k| !matches!(k.as_str(), "type" | "properties" | "required"))
    {
        return Err(format!("schema key {k} is not allowed"));
    }
    if o.get("type") != Some(&json!("object")) {
        return Err("the schema type must be object".into());
    }
    let Some(props) = o.get("properties").and_then(Value::as_object) else {
        return Err("the schema needs properties".into());
    };
    if props.is_empty() || props.len() > 4 {
        return Err("a form has one to four properties".into());
    }
    if let Some(req) = o.get("required") {
        let ok = req.as_array().is_some_and(|a| {
            a.iter()
                .all(|r| r.as_str().is_some_and(|r| props.contains_key(r)))
        });
        if !ok {
            return Err("required must name properties of the schema".into());
        }
    }
    for (name, p) in props {
        let name_ok = !name.is_empty()
            && name.len() <= 32
            && name.bytes().all(|b| b.is_ascii_lowercase() || b == b'_');
        if !name_ok || secret_named(name) {
            return Err(format!("property name {name:?} is not allowed"));
        }
        let Some(p) = p.as_object() else {
            return Err(format!("property {name} must be an object"));
        };
        if let Some(k) = p.keys().find(|k| {
            !matches!(
                k.as_str(),
                "type" | "title" | "description" | "enum" | "maxLength"
            )
        }) {
            return Err(format!("property {name}: key {k} is not allowed"));
        }
        for t in ["title", "description"] {
            if let Some(v) = p.get(t) {
                let Some(s) = v.as_str().filter(|s| s.chars().count() <= 200) else {
                    return Err(format!("property {name}: {t} must be short text"));
                };
                if secret_named(s) {
                    return Err(format!("property {name}: {t} reads like a secret"));
                }
            }
        }
        match (p.get("type").and_then(Value::as_str), p.get("enum")) {
            (Some("boolean"), None) if !p.contains_key("maxLength") => {}
            (Some("string"), Some(e)) if !p.contains_key("maxLength") => {
                let ok = e.as_array().is_some_and(|a| {
                    (2..=12).contains(&a.len())
                        && a.iter().all(|v| {
                            v.as_str()
                                .is_some_and(|s| !s.is_empty() && s.len() <= 64 && !secret_named(s))
                        })
                });
                if !ok {
                    return Err(format!(
                        "property {name}: enum is two to twelve short strings"
                    ));
                }
            }
            (Some("string"), None) => {
                let max = p.get("maxLength").and_then(Value::as_u64);
                if !max.is_some_and(|m| (1..=200).contains(&m)) {
                    return Err(format!(
                        "property {name}: a free string needs maxLength 1 to 200"
                    ));
                }
            }
            _ => return Err(format!("property {name}: not an allowed shape")),
        }
    }
    Ok(())
}

/// Is `content` a valid answer to `schema`: exactly the keys it names (all of
/// `required`), each in range? The server checks what the client sent; the
/// spec asks clients to, and says servers should.
pub fn answer_fits(schema: &Value, content: &Value) -> bool {
    let (Some(props), Some(c)) = (
        schema.get("properties").and_then(Value::as_object),
        content.as_object(),
    ) else {
        return false;
    };
    if c.keys().any(|k| !props.contains_key(k)) {
        return false;
    }
    let mut required = schema
        .get("required")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str);
    if required.any(|r| !c.contains_key(r)) {
        return false;
    }
    c.iter().all(|(k, v)| {
        let p = &props[k];
        match p.get("type").and_then(Value::as_str) {
            Some("boolean") => v.is_boolean(),
            Some("string") => match (v.as_str(), p.get("enum").and_then(Value::as_array)) {
                (Some(s), Some(e)) => e.iter().any(|x| x.as_str() == Some(s)),
                (Some(s), None) => {
                    let max = p.get("maxLength").and_then(Value::as_u64).unwrap_or(0);
                    u64::try_from(s.chars().count()).is_ok_and(|n| n <= max)
                }
                _ => false,
            },
            _ => false,
        }
    })
}

// ---------------------------------------------------------------------------
// what the server remembers between a question and its answer

/// How long a 2026-07-28 question stays open for its retry.
const PENDING_TTL: Duration = Duration::from_secs(600);
const PENDING_MAX: usize = 256;
/// Open questions one caller (agent and session) may hold; its oldest goes
/// first, so one caller cannot push another's out.
const PENDING_PER_CALLER: usize = 4;
const DONE_MAX: usize = 1024;

/// A question this server put in an `InputRequiredResult`: who it was for and
/// about what. An `inputResponses` entry counts only if it answers one of
/// these, once.
struct Pending {
    agent: String,
    session: String,
    item: u64,
    words: u32,
    born: Instant,
}

static PENDING: Mutex<BTreeMap<String, Pending>> = Mutex::new(BTreeMap::new());
/// Idempotency key (with the writer) to the item and version a form write
/// used, so a retry of the same call replays the stored result, not a new
/// question.
static DONE: Mutex<BTreeMap<String, (u64, u32)>> = Mutex::new(BTreeMap::new());

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// 128 bits from the standard library's randomly seeded hasher.
fn nonce() -> String {
    use std::hash::{BuildHasher, Hasher};
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    (0..2u64)
        .map(|i| {
            let mut h = std::collections::hash_map::RandomState::new().build_hasher();
            h.write_u64(i);
            h.write_u128(t);
            format!("{:016x}", h.finish())
        })
        .collect()
}

fn remember_question(nonce: &str, p: Pending) {
    let mut m = lock(&PENDING);
    m.retain(|_, v| v.born.elapsed() < PENDING_TTL);
    while m
        .values()
        .filter(|v| v.agent == p.agent && v.session == p.session)
        .count()
        >= PENDING_PER_CALLER
    {
        let Some(oldest) = m
            .iter()
            .filter(|(_, v)| v.agent == p.agent && v.session == p.session)
            .min_by_key(|(_, v)| v.born)
            .map(|(k, _)| k.clone())
        else {
            break;
        };
        m.remove(&oldest);
    }
    while m.len() >= PENDING_MAX {
        let Some(oldest) = m.iter().min_by_key(|(_, v)| v.born).map(|(k, _)| k.clone()) else {
            break;
        };
        m.remove(&oldest);
    }
    m.insert(nonce.to_owned(), p);
}

fn done_key(agent: &str, session: &str, idem: &str) -> String {
    format!("{}:{agent}|{}:{session}|{idem}", agent.len(), session.len())
}

/// The version a form write used for this caller's call under this key, if
/// it already wrote for `item`. Another caller's key never answers.
fn done_version(agent: &str, session: &str, idem: &str, item: u64) -> Option<u32> {
    lock(&DONE)
        .get(&done_key(agent, session, idem))
        .copied()
        .filter(|(i, _)| *i == item)
        .map(|(_, v)| v)
}

fn remember_done(agent: &str, session: &str, idem: &str, item: u64, version: u32) {
    let mut d = lock(&DONE);
    if d.len() >= DONE_MAX {
        d.clear();
    }
    d.insert(done_key(agent, session, idem), (item, version));
}

/// Takes the open question `nonce` names, if it is still open and was asked of
/// this writer about this item and these words. One use.
fn take_question(nonce: &str, agent: &str, session: &str, item: u64, words: u32) -> bool {
    lock(&PENDING).remove(nonce).is_some_and(|p| {
        p.born.elapsed() < PENDING_TTL
            && p.agent == agent
            && p.session == session
            && p.item == item
            && p.words == words
    })
}

// ---------------------------------------------------------------------------
// "is this what you said?"

fn fnv(s: &str) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for b in s.bytes() {
        h ^= u32::from(b);
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

fn shown(words: &str) -> String {
    if words.chars().count() <= WORDS_SHOWN {
        return words.to_owned();
    }
    let cut: String = words.chars().take(WORDS_SHOWN).collect();
    format!("{cut} [...cut here; the full words are on the record]")
}

fn confirm_form(display: &str, title: &str, words: &str, key: String) -> FormRequest {
    let title: String = title.chars().take(120).collect();
    let lead = format!("Is this what you said? An agent wrote these words down for {display}:");
    FormRequest {
        key,
        message: format!("{lead}\n\nTitle: {title}\n\n{}", shown(words)),
        lead,
        schema: json!({
            "type": "object",
            "properties": {
                "said_it": {
                    "type": "string",
                    "title": "Is this what you said?",
                    "description": "yes: these are my words. no: that is not what I said.",
                    "enum": ["yes", "no"]
                }
            },
            "required": ["said_it"]
        }),
    }
}

/// Is this an apply call that may put a form: one that holds a
/// `confirm_words` op, or an `ask_round` with `form: true`?
pub fn is_confirm_call(args: &Value) -> bool {
    args.get("ops")
        .and_then(Value::as_array)
        .is_some_and(|ops| ops.iter().any(|o| o.get("op") == Some(&json!(OP))))
        || asks_in_a_form(args)
}

fn asks_in_a_form(args: &Value) -> bool {
    args.get("ops")
        .and_then(Value::as_array)
        .is_some_and(|ops| {
            ops.iter()
                .any(|o| o["op"] == ASK_OP && o["form"] == json!(true))
        })
}

/// The form of a registered round (its receipt's `ask` entry) and the
/// property that holds each question's answer. `None` when the round cannot
/// be a form: too many questions, or choices or text a form may not carry.
fn round_form(ask: &Value, key: String) -> Option<(FormRequest, Vec<(&'static str, u64)>)> {
    let qs = ask["qs"].as_array()?;
    if !(1..=FORM_QUESTIONS).contains(&qs.len()) {
        return None;
    }
    let lead = "Please answer what the agent asks:".to_owned();
    let mut message = lead.clone();
    let mut props = serde_json::Map::new();
    let mut names = Vec::new();
    for (name, q) in PROPS.iter().zip(qs) {
        let n = q["n"].as_u64()?;
        let rec = q["rec"].as_str()?;
        message.push_str(&format!("\n{n}. {} (recommended: {rec})", q["q"].as_str()?));
        props.insert(
            (*name).to_owned(),
            json!({"type": "string", "title": format!("Question {n}"), "enum": q["choices"]}),
        );
        names.push((*name, n));
    }
    let schema = json!({"type": "object", "properties": props,
        "required": names.iter().map(|(p, _)| *p).collect::<Vec<_>>()});
    check_schema(&lead, &message, &schema).ok()?;
    Some((
        FormRequest {
            key,
            message,
            lead,
            schema,
        },
        names,
    ))
}

fn not_applied(reason: &str, said: &str, extra: Value) -> CallToolResult {
    let mut mws = json!({"shape": "write-result/0.2", "outcome": "not_applied", "repeat": "read_first",
        "operation": "apply", "applied_count": 0, "form": {"kind": OP, "result": reason}});
    if let Some(o) = extra.as_object() {
        for (k, v) in o {
            mws[k] = v.clone();
        }
    }
    write_done(
        mws,
        json!({}),
        &format!("Not applied: {said} Nothing was written."),
        false,
    )
}

/// The one update a client's yes makes, built the same way every time so a
/// replay under the same key hashes the same.
fn confirm_update(display: &str, version: u32) -> Value {
    json!({"op": "update", "id": display, "expected_version": vtok(version),
        "set": {"words_label": LABEL}, "reason": REASON})
}

impl<S: disc::Store> Core<S>
where
    S::Error: std::fmt::Debug,
{
    /// `apply {"ops":[{"op":"confirm_words","id":"F-n"}],"idempotency_key":..}`:
    /// puts the form "is this what you said?" to the caller's client for the
    /// words of a decision an agent relayed, and when the client returns yes
    /// records `words_label: relayed_form_yes`: not signed, not owner proof.
    pub(crate) fn confirm_words(&self, args: &Value, who: &Ident) -> CallToolResult {
        if asks_in_a_form(args) {
            return self.ask_in_a_form(args, who);
        }
        let op = "apply";
        let actor = match self.writer(op, who, true) {
            Ok(a) => a,
            Err(r) => return r,
        };
        let bad = |argument: &str, message: String| {
            arg_refused(
                self.def(op),
                &[crate::validate::ArgError {
                    argument: argument.into(),
                    code: "invalid_argument",
                    message,
                }],
            )
        };
        let ops = args["ops"].as_array().map(Vec::as_slice).unwrap_or(&[]);
        let [one] = ops else {
            return bad(
                "/ops",
                format!("{OP} goes alone: one op in its own apply call"),
            );
        };
        if let Some(k) = one
            .as_object()
            .and_then(|o| o.keys().find(|k| !matches!(k.as_str(), "op" | "id")))
        {
            return bad(&format!("/ops/0/{k}"), format!("{OP} takes only op and id"));
        }
        let Some(id) = one.get("id").and_then(Value::as_str) else {
            return bad("/ops/0/id", "id is required, like \"F-58\"".into());
        };
        let Ok(n) = flynnos_items::plan::parse_id(&**self.store.schema(), id) else {
            return bad("/ops/0/id", format!("{id:?} is not an item id"));
        };
        // the record as it stands now
        let seen = self.store.read(|v, _| {
            v.items.get(&n).filter(|it| !it.voided).map(|it| {
                let f = |k: &str| it.fields.get(k).and_then(Value::as_str).map(str::to_owned);
                (
                    it.kind.clone(),
                    it.version,
                    f("title").unwrap_or_default(),
                    f("words"),
                    f("words_label"),
                    crate::core::id_str(self, v, n),
                )
            })
        });
        let Some((kind, version, title, words, label, display)) = seen else {
            return write_refused(
                op,
                "not_found",
                format!("{id} is not a live item; nothing was written"),
                json!({}),
                json!({}),
            );
        };
        // a retry of a call that already wrote: the stored result, no new question
        let idem = args["idempotency_key"].as_str().unwrap_or("");
        if let Some(v) = done_version(&actor.agent, &actor.session, idem, n) {
            let a = form_args(&confirm_update(&display, v), args);
            let mut r = self.apply_core(&a, who, true);
            tag_form(&mut r);
            return r;
        }
        let (true, Some(words)) = (kind == "decision", words.filter(|w| !w.is_empty())) else {
            return write_refused(
                op,
                "illegal_state",
                format!("{display} is not a decision with words; there is nothing to confirm"),
                json!({}),
                json!({}),
            );
        };
        match label.as_deref() {
            Some("relayed") => {}
            Some(l @ ("owner" | "owner_confirmed" | LABEL)) => {
                let mws = json!({"shape": "write-result/0.2", "outcome": "not_applied", "repeat": "read_first",
                    "operation": op, "applied_count": 0, "form": {"kind": OP, "result": "already_confirmed", "label": l}});
                return write_done(
                    mws,
                    json!({}),
                    &format!(
                        "Not applied: the words of {display} are already labelled {l}. Nothing was written."
                    ),
                    false,
                );
            }
            _ => {
                return write_refused(
                    op,
                    "illegal_state",
                    format!(
                        "the words of {display} are not labelled relayed; there is nothing to confirm"
                    ),
                    json!({}),
                    json!({}),
                );
            }
        }
        let words_hash = fnv(&words);
        let ctx = current();
        let form;
        let reply = match ctx.as_deref().map(|c| &c.mode) {
            None | Some(Mode::Unavailable) => return self.no_form_fallback(&display, &title),
            Some(Mode::Session(ask)) => {
                form = confirm_form(&display, &title, &words, format!("{OP}-{display}"));
                match ask(&form) {
                    Ok(r) => r,
                    Err(AskErr(why)) => {
                        return not_applied(
                            "unavailable",
                            &format!("the form could not be asked ({why})."),
                            json!({"legal_next": [self.question_hint(&display, &title)]}),
                        );
                    }
                }
            }
            Some(Mode::Mrtr) => {
                let prefix = format!("{OP}-{display}-");
                let ours: Vec<(&String, &Value)> = ctx
                    .as_ref()
                    .map(|c| c.answers.iter())
                    .into_iter()
                    .flatten()
                    .filter(|(k, _)| k.starts_with(OP))
                    .collect();
                match ours.as_slice() {
                    [] => {
                        let nonce = nonce();
                        remember_question(
                            &nonce,
                            Pending {
                                agent: actor.agent.clone(),
                                session: actor.session.clone(),
                                item: n,
                                words: words_hash,
                                born: Instant::now(),
                            },
                        );
                        let f = confirm_form(&display, &title, &words, format!("{prefix}{nonce}"));
                        if let Some(c) = &ctx {
                            *c.pending.borrow_mut() = Some(f);
                        }
                        return read_ok(json!({"input_required": true}));
                    }
                    [(key, answer)] => {
                        let asked = key.strip_prefix(prefix.as_str()).is_some_and(|nonce| {
                            take_question(nonce, &actor.agent, &actor.session, n, words_hash)
                        });
                        let reply = reply_from_json(answer).filter(|_| asked);
                        let Some(reply) = reply else {
                            return write_refused(
                                op,
                                "invalid_argument",
                                "an inputResponses entry answers a question this server did not ask of this caller about these words, or one already answered or expired; nothing was written. Send the call again without inputResponses to be asked.".into(),
                                json!({}),
                                json!({}),
                            );
                        };
                        form = confirm_form(&display, &title, &words, (*key).clone());
                        reply
                    }
                    _ => {
                        return write_refused(
                            op,
                            "invalid_argument",
                            "send one inputResponses entry for one question; nothing was written"
                                .into(),
                            json!({}),
                            json!({}),
                        );
                    }
                }
            }
        };
        match reply {
            Reply::Decline => not_applied(
                "declined",
                "the client returned decline to the form.",
                json!({}),
            ),
            Reply::Cancel => not_applied(
                "cancelled",
                "the client returned cancel to the form.",
                json!({}),
            ),
            Reply::Accept(content) => {
                if !answer_fits(&form.schema, &content) {
                    return write_refused(
                        op,
                        "invalid_argument",
                        "the answer did not fit the form that was sent; nothing was written".into(),
                        json!({}),
                        json!({}),
                    );
                }
                if content["said_it"] != json!("yes") {
                    return not_applied(
                        "not_his_words",
                        &format!("the client returned no to the form for {display}."),
                        json!({}),
                    );
                }
                let a = form_args(&confirm_update(&display, version), args);
                let mut r = self.apply_core(&a, who, true);
                if r.is_error != Some(true) {
                    remember_done(&actor.agent, &actor.session, idem, n, version);
                }
                tag_form(&mut r);
                r
            }
        }
    }

    /// `ask_round` with `form: true`, alone in its call: the round is written
    /// as any round is, then put to him, and his picks are relayed by the
    /// server. No answer, or a client that cannot show it (only a session
    /// client can, so far), leaves the round open with its text to show him.
    fn ask_in_a_form(&self, args: &Value, who: &Ident) -> CallToolResult {
        let op = "apply";
        let actor = match self.writer(op, who, true) {
            Ok(a) => a,
            Err(r) => return r,
        };
        let refused = |code: &'static str, message: &str| {
            write_refused(op, code, message.to_owned(), json!({}), json!({}))
        };
        if !ASK_FORMS {
            return refused(
                "not_supported",
                "forms for ask_round are switched off; nothing was written. Send ask_round without form, show him the text and relay his answer with relay_answer.",
            );
        }
        let ops = args["ops"].as_array().map(Vec::as_slice).unwrap_or(&[]);
        let [one] = ops else {
            return refused(
                "invalid_argument",
                "ask_round with form goes alone: one op in its own apply call; nothing was written",
            );
        };
        let mut round = one.clone();
        if let Some(o) = round.as_object_mut() {
            o.remove("form");
        }
        let asked = self.apply_core(&form_args(&round, args), who, false);
        let written = asked
            .structured_content
            .as_ref()
            .and_then(|s| s["data"]["comments"][0].as_str())
            .and_then(|c| Some((c.to_owned(), c.strip_prefix("cm-")?.parse::<u64>().ok()?)));
        let Some((cm, no)) = written else {
            return asked;
        };
        // the answer's own key, so a retry of this call asks nothing twice
        let idem = args["idempotency_key"].as_str().unwrap_or("");
        let key = format!("{}.answer", idem.chars().take(112).collect::<String>());
        if self.tron.key_used(&actor.agent, &key).is_some() {
            return asked;
        }
        let entry = self.store.read(|v, _| flynnos_tron::said::ask_entry(v, no));
        let form = entry.and_then(|a| round_form(&a, format!("{ASK_OP}-{cm}")));
        let ctx = current();
        let (Some((form, names)), Some(Mode::Session(ask))) =
            (form, ctx.as_deref().map(|c| &c.mode))
        else {
            return asked;
        };
        let Ok(Reply::Accept(content)) = ask(&form) else {
            return asked;
        };
        if !answer_fits(&form.schema, &content) {
            return asked;
        }
        let answers: Vec<Value> = names
            .iter()
            .map(|(p, n)| json!({"n": n, "choice": content[*p]}))
            .collect();
        let now = self.store.read(|_, now| now);
        let said_at: String = self.local(now).chars().take(16).collect();
        let relay = json!({"ops": [{"op": "relay_answer", "to": cm, "answers": answers,
            "said_at": said_at}], "idempotency_key": key});
        self.apply_core(&relay, who, true)
    }

    /// A client with no form to show: the existing way, a question for Flynn.
    fn no_form_fallback(&self, display: &str, title: &str) -> CallToolResult {
        write_refused(
            "apply",
            "not_supported",
            format!(
                "this client did not declare the elicitation capability, so no form can be shown; ask Flynn with a question item instead. Nothing was written. The words of {display} stay labelled relayed."
            ),
            json!({"legal_next": [self.question_hint(display, title)]}),
            json!({}),
        )
    }

    fn question_hint(&self, display: &str, title: &str) -> Value {
        let title: String = title.chars().take(100).collect();
        json!({"tool": "plan", "why": "ask Flynn in a question item (it shows under needs_flynn)",
            "arguments": {"ops": [{"op": "create", "kind": "question", "fields": {
                "subject": format!("Is this what you said? Words of {display}"),
                "status": "asked", "waiting_on": "owner",
                "body": format!("An agent relayed the words of {display} ({title}). Confirm they are yours, or say what to change."),
                "tags": ["words", "confirm"]}}]}})
    }
}

/// The inline apply call that carries the form write: the one update, the
/// caller's key, and the claim it holds if any.
fn form_args(update: &Value, args: &Value) -> Value {
    let mut a = json!({"ops": [update], "idempotency_key": args["idempotency_key"].clone()});
    if let Some(c) = args.get("claim") {
        a["claim"] = c.clone();
    }
    a
}

/// Says in the result that a form was answered, in the structured result and
/// in its text mirror alike.
fn tag_form(r: &mut CallToolResult) {
    if r.is_error == Some(true) {
        return;
    }
    let Some(sc) = r.structured_content.clone() else {
        return;
    };
    let mut new = sc.clone();
    new["mws"]["form"] = json!({"kind": OP, "result": "client_returned_yes", "label": LABEL,
        "note": "the calling agent's client returned yes to the form; not signed, not owner proof"});
    let (old_text, new_text) = (sc.to_string(), new.to_string());
    for c in &mut r.content {
        if let Some(t) = c.as_text()
            && let Some(head) = t.text.strip_suffix(old_text.as_str())
        {
            *c = rmcp::model::ContentBlock::text(format!("{head}{new_text}"));
        }
    }
    r.structured_content = Some(new);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form_ok() -> FormRequest {
        confirm_form("F-058", "a title", "my words", "k".into())
    }

    #[test]
    fn the_confirm_form_passes_the_allowlist() {
        let f = form_ok();
        assert_eq!(check_schema(&f.lead, &f.message, &f.schema), Ok(()));
        let s = &f.schema;
        assert!(answer_fits(s, &json!({"said_it": "yes"})));
        assert!(answer_fits(s, &json!({"said_it": "no"})));
        assert!(!answer_fits(s, &json!({"said_it": "maybe"})));
        assert!(!answer_fits(s, &json!({})));
        assert!(!answer_fits(s, &json!({"said_it": "yes", "extra": 1})));
        assert!(!answer_fits(s, &json!("yes")));
    }

    #[test]
    fn quoted_words_are_not_scanned_but_the_lead_is() {
        // a decision may well talk about keys and codes
        let f = confirm_form(
            "F-058",
            "the key code",
            "the password is in the pin box",
            "k".into(),
        );
        assert_eq!(check_schema(&f.lead, &f.message, &f.schema), Ok(()));
        let ok = f.schema.clone();
        assert!(check_schema("Enter your password:", "Enter your password: x", &ok).is_err());
        assert!(check_schema("Is this yours?", "something else", &ok).is_err());
    }

    #[test]
    fn secrets_nesting_defaults_and_odd_shapes_are_refused() {
        let wrap = |p: Value| json!({"type": "object", "properties": {"a": p}});
        let bad = [
            wrap(json!({"type": "string", "maxLength": 20, "format": "password"})),
            wrap(json!({"type": "string"})),
            wrap(json!({"type": "string", "maxLength": 900})),
            wrap(json!({"type": "number"})),
            wrap(json!({"type": "array", "items": {"type": "string"}})),
            wrap(json!({"type": "object", "properties": {}})),
            wrap(json!({"type": "boolean", "default": true})),
            wrap(json!({"type": "string", "enum": ["only"]})),
            wrap(json!({"type": "string", "enum": ["yes", "no"], "default": "yes"})),
            wrap(json!({"type": "string", "maxLength": 20, "title": "Your password"})),
            wrap(json!({"type": "string", "maxLength": 20, "description": "the card number"})),
            wrap(json!({"type": "string", "maxLength": 20, "title": "Your PIN"})),
            wrap(json!({"type": "string", "enum": ["yes", "token"]})),
            json!({"type": "object", "properties": {}}),
            json!({"type": "object", "properties": {"password": {"type": "string", "maxLength": 20}}}),
            json!({"type": "object", "properties": {"api_key": {"type": "boolean"}}}),
            json!({"type": "object", "properties": {"Token": {"type": "boolean"}}}),
            json!({"type": "object", "properties": {"my_passwd": {"type": "boolean"}}}),
            json!({"type": "object", "properties": {"cardnumber": {"type": "boolean"}}}),
            json!({"type": "object", "properties": {"zip_code": {"type": "boolean"}}}),
            json!({"type": "object", "properties": {"iban": {"type": "boolean"}}}),
            json!({"type": "object", "properties": {"a": {"type": "boolean"}}, "required": ["b"]}),
            json!({"type": "object", "properties": {"a": {"type": "boolean"}}, "additionalProperties": true}),
            json!({"type": "string"}),
        ];
        for s in bad {
            assert!(check_schema("ok", "ok", &s).is_err(), "{s}");
        }
        let fine = json!({"type": "object", "properties": {"a": {"type": "boolean"}}});
        assert!(check_schema("", "", &fine).is_err());
        assert!(check_schema("ok", &"x".repeat(MESSAGE_MAX + 1), &fine).is_err());
        assert!(check_schema("ok", "ok", &fine).is_ok());
        // the ask path refuses before sending
        let req = FormRequest {
            key: "k".into(),
            lead: "ok".into(),
            message: "ok".into(),
            schema: json!({"type": "object", "properties": {"password": {"type": "boolean"}}}),
        };
        assert!(params_of(&req).is_err());
    }

    #[test]
    fn a_round_becomes_a_form_only_when_a_form_can_hold_it() {
        let q = |n: u64, choices: Value| json!({"n": n, "q": "Paint it?", "rec": "yes", "choices": choices});
        let two = json!({"qs": [q(1, json!(["yes", "no"])), q(2, json!(["yes", "no"]))]});
        let (f, names) = round_form(&two, "k".into()).unwrap();
        assert_eq!(names, vec![("q_a", 1), ("q_b", 2)]);
        assert!(answer_fits(&f.schema, &json!({"q_a": "yes", "q_b": "no"})));
        assert!(!answer_fits(&f.schema, &json!({"q_a": "yes"})));
        let five: Vec<Value> = (1..=5).map(|n| q(n, json!(["yes", "no"]))).collect();
        assert!(round_form(&json!({"qs": five}), "k".into()).is_none());
        let long = json!({"qs": [q(1, json!(["yes", "n".repeat(65)]))]});
        assert!(round_form(&long, "k".into()).is_none());
        assert!(is_confirm_call(
            &json!({"ops": [{"op": ASK_OP, "form": true}]})
        ));
        assert!(!is_confirm_call(&json!({"ops": [{"op": ASK_OP}]})));
    }

    #[test]
    fn only_a_confirm_call_is_a_confirm_call() {
        assert!(is_confirm_call(&json!({"ops": [{"op": OP, "id": "F-1"}]})));
        assert!(!is_confirm_call(&json!({"ops": [{"op": "update"}]})));
        assert!(!is_confirm_call(&json!({"plan_id": "pl-1"})));
    }

    #[test]
    fn an_open_question_is_answered_once_by_the_one_it_was_asked_of() {
        let ask = |item| Pending {
            agent: "a".into(),
            session: "s".into(),
            item,
            words: 7,
            born: Instant::now(),
        };
        let n = nonce();
        assert_ne!(n, nonce());
        assert_eq!(n.len(), 32);
        remember_question(&n, ask(1));
        assert!(!take_question(&n, "other", "s", 1, 7), "wrong agent");
        // taking it (even wrongly) used it up
        assert!(!take_question(&n, "a", "s", 1, 7));
        for (agent, session, item, words) in [("a", "s", 2, 7), ("a", "s", 1, 8), ("a", "t", 1, 7)]
        {
            let m = nonce();
            remember_question(&m, ask(1));
            assert!(!take_question(&m, agent, session, item, words));
        }
        let m = nonce();
        remember_question(&m, ask(1));
        assert!(take_question(&m, "a", "s", 1, 7));
        assert!(!take_question(&m, "a", "s", 1, 7), "once");
        assert!(!take_question("never-asked", "a", "s", 1, 7));
    }

    #[test]
    fn another_caller_cannot_use_a_nonce_and_one_caller_cannot_crowd_out_another() {
        let ask = |agent: &str, session: &str| Pending {
            agent: agent.into(),
            session: session.into(),
            item: 5,
            words: 9,
            born: Instant::now(),
        };
        // a second agent, and a second session of the same agent, present
        // the first caller's nonce: refused, and the question is spent
        for (agent, session) in [("b-agent", "s1"), ("a-agent", "s2")] {
            let n = nonce();
            remember_question(&n, ask("a-agent", "s1"));
            assert!(!take_question(&n, agent, session, 5, 9));
            assert!(!take_question(&n, "a-agent", "s1", 5, 9));
        }
        // one caller opens many questions: it keeps its newest few, and
        // another caller's open question is never pushed out
        let theirs = nonce();
        remember_question(&theirs, ask("c-agent", "s1"));
        let mine: Vec<String> = (0..PENDING_PER_CALLER + 3).map(|_| nonce()).collect();
        for n in &mine {
            remember_question(n, ask("d-agent", "s1"));
        }
        let open = mine
            .iter()
            .filter(|n| lock(&PENDING).contains_key(*n))
            .count();
        assert_eq!(open, PENDING_PER_CALLER);
        assert!(take_question(&theirs, "c-agent", "s1", 5, 9));
    }

    #[test]
    fn a_stored_replay_answers_only_the_caller_that_made_it() {
        remember_done("r-agent", "s1", "k-replay-test", 11, 3);
        assert_eq!(done_version("r-agent", "s1", "k-replay-test", 11), Some(3));
        assert_eq!(done_version("other", "s1", "k-replay-test", 11), None);
        assert_eq!(done_version("r-agent", "s2", "k-replay-test", 11), None);
        assert_eq!(done_version("r-agent", "s1", "k-other-key", 11), None);
        assert_eq!(done_version("r-agent", "s1", "k-replay-test", 12), None);
        // names that would run together under a bare separator stay apart
        assert_ne!(done_key("a", "b|c", "k"), done_key("a|b", "c", "k"));
    }

    #[test]
    fn the_form_text_follows_the_words() {
        let a = confirm_form("F-058", "t", "one", "k".into());
        let b = confirm_form("F-058", "t", "two", "k".into());
        assert_ne!(a.message, b.message);
        assert_ne!(fnv("one"), fnv("two"));
    }

    #[test]
    fn capability_means_form_mode() {
        use rmcp::model::ClientCapabilities;
        let none = ClientCapabilities::default();
        assert!(!can_form(&none));
        let caps: ClientCapabilities = serde_json::from_value(json!({"elicitation": {}})).unwrap();
        assert!(can_form(&caps));
        let caps: ClientCapabilities =
            serde_json::from_value(json!({"elicitation": {"form": {}, "url": {}}})).unwrap();
        assert!(can_form(&caps));
        let caps: ClientCapabilities =
            serde_json::from_value(json!({"elicitation": {"url": {}}})).unwrap();
        assert!(!can_form(&caps));
    }
}
