//! Forms for small questions (FT-207): when a write needs a small answer only
//! Flynn can give, the server asks it as an MCP elicitation, form mode.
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
//! yes moves the decision's `words_label` from `relayed` to `owner_by_form`.
//! That label sits below a passkey signature (`owner_confirmed`). It is the
//! server's own record that a form was answered, never owner proof (RL-55):
//! the write still runs as the calling agent, so every owner-only action
//! (RL-56, RL-60, rule confirms) stays closed to it. Decline, cancel, "no", a
//! timeout or a client without the capability write nothing.
//!
//! Only this module's allowlisted schemas are ever sent ([`check_schema`]).

use crate::core::{Core, Ident, arg_refused, vtok};
use crate::result::{read_ok, write_done, write_refused};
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
use std::time::Duration;

/// The apply op that starts a "is this what you said?" form.
pub const OP: &str = "confirm_words";
/// The label a form answer writes; reserved to this module.
pub const LABEL: &str = "owner_by_form";
/// How long a session-mode form waits for Flynn before it counts as no answer.
pub const ASK_TIMEOUT: Duration = Duration::from_secs(300);

const WORDS_SHOWN: usize = 1200;
const MESSAGE_MAX: usize = 1500;

/// One form to put to Flynn.
#[derive(Clone, Debug, PartialEq)]
pub struct FormRequest {
    /// Names the question; the answer comes back under it (multi round trip).
    pub key: String,
    pub message: String,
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
    check_schema(&req.message, &req.schema).map_err(|_| AskErr("the form was not allowed"))?;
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

/// Words that mark a secret. A form never asks for one (both revisions of the
/// spec forbid it in form mode), so no property of a form may be named like
/// one.
const SECRET_WORDS: &[&str] = &[
    "password",
    "passwd",
    "passcode",
    "passphrase",
    "secret",
    "token",
    "apikey",
    "api_key",
    "key",
    "credential",
    "private",
    "seed",
    "pin",
    "otp",
    "cvv",
    "card",
    "ssn",
    "account",
    "routing",
];

fn secret_named(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    SECRET_WORDS.iter().any(|w| {
        n.split(|c: char| !c.is_ascii_alphanumeric())
            .any(|p| p == *w)
            || n == *w
    })
}

/// The only schemas the server sends: a flat object of one to four
/// properties; each a string with a closed `enum` (two to twelve values), a
/// short string (`maxLength` at most 200, no `format`), or a boolean. No
/// defaults (a pre-filled yes is not an answer), no nesting, no arrays, no
/// numbers, and no property or title that reads like a password, key, token or
/// card. Checked before every send, so an answer can never be a secret.
pub fn check_schema(message: &str, schema: &Value) -> Result<(), String> {
    if message.is_empty() || message.chars().count() > MESSAGE_MAX {
        return Err(format!("the message must be 1 to {MESSAGE_MAX} characters"));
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
                        && a.iter()
                            .all(|v| v.as_str().is_some_and(|s| !s.is_empty() && s.len() <= 64))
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
    let required = schema
        .get("required")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str);
    if required.into_iter().any(|r| !c.contains_key(r)) {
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
// the reserved label

/// The JSON pointer of the first string in `ops` that is the reserved form
/// label, wherever it sits (a `set`, a create's `fields`, a `for_each`
/// template). Only [`Core::confirm_words`] may write it, so the planner's
/// front doors refuse any batch that carries it.
pub fn reserved_label_at(ops: &Value) -> Option<String> {
    fn walk(v: &Value, path: &mut Vec<String>) -> Option<String> {
        match v {
            Value::String(s) if s == LABEL => Some(
                path.iter()
                    .map(|p| format!("/{}", p.replace('~', "~0").replace('/', "~1")))
                    .collect(),
            ),
            Value::Array(a) => a.iter().enumerate().find_map(|(i, x)| {
                path.push(i.to_string());
                let r = walk(x, path);
                path.pop();
                r
            }),
            Value::Object(o) => o.iter().find_map(|(k, x)| {
                path.push(k.clone());
                let r = walk(x, path);
                path.pop();
                r
            }),
            _ => None,
        }
    }
    walk(ops, &mut Vec::new())
}

/// The refusal for a batch that tries to write the reserved label.
pub fn reserved_label_problem(at: String) -> crate::validate::ArgError {
    crate::validate::ArgError {
        argument: at,
        code: "not_permitted",
        message: format!(
            "{LABEL} is written only by the server, after Flynn answers a form; send {{\"op\":\"{OP}\",\"id\":\"F-n\"}} in its own apply call to ask him"
        ),
    }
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

fn confirm_form(display: &str, title: &str, words: &str) -> FormRequest {
    let title: String = title.chars().take(120).collect();
    FormRequest {
        key: format!("{OP}-{display}-{:08x}", fnv(words)),
        message: format!(
            "Is this what you said? An agent wrote these words down for {display} ({title}):\n\n{}",
            shown(words)
        ),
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

/// The single `confirm_words` op of an apply call, when there is one.
pub fn is_confirm_call(args: &Value) -> bool {
    args.get("ops")
        .and_then(Value::as_array)
        .is_some_and(|ops| ops.iter().any(|o| o.get("op") == Some(&json!(OP))))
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

impl<S: disc::Store> Core<S>
where
    S::Error: std::fmt::Debug,
{
    /// `apply {"ops":[{"op":"confirm_words","id":"F-n"}],"idempotency_key":..}`:
    /// asks Flynn "is this what you said?" for the words of a decision an
    /// agent relayed, and on his yes records `words_label: owner_by_form`.
    pub(crate) fn confirm_words(&self, args: &Value, who: &Ident) -> CallToolResult {
        let op = "apply";
        if let Err(r) = self.writer(op, who, true) {
            return r;
        }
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
        let form = confirm_form(&display, &title, &words);
        let ctx = current();
        let reply = match ctx.as_deref().map(|c| &c.mode) {
            None | Some(Mode::Unavailable) => return self.no_form_fallback(&display, &title),
            Some(Mode::Session(ask)) => match ask(&form) {
                Ok(r) => r,
                Err(AskErr(why)) => {
                    return not_applied(
                        "unavailable",
                        &format!("the form could not be asked ({why})."),
                        json!({"legal_next": [self.question_hint(&display, &title)]}),
                    );
                }
            },
            Some(Mode::Mrtr) => {
                let answered = ctx
                    .as_ref()
                    .and_then(|c| c.answers.get(&form.key))
                    .and_then(reply_from_json);
                match answered {
                    Some(r) => r,
                    None => {
                        if let Some(c) = &ctx {
                            *c.pending.borrow_mut() = Some(form);
                        }
                        return read_ok(json!({"input_required": true}));
                    }
                }
            }
        };
        match reply {
            Reply::Decline => not_applied("declined", "Flynn declined the form.", json!({})),
            Reply::Cancel => not_applied("cancelled", "Flynn dismissed the form.", json!({})),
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
                        &format!("Flynn said these are not his words ({display})."),
                        json!({}),
                    );
                }
                let mut a = json!({
                    "ops": [{"op": "update", "id": display, "expected_version": vtok(version),
                        "set": {"words_label": LABEL},
                        "reason": "owner-by-form: Flynn answered yes to \"is this what you said?\" in an elicitation form; words unchanged; not owner proof"}],
                    "idempotency_key": args["idempotency_key"].clone(),
                });
                if let Some(c) = args.get("claim") {
                    a["claim"] = c.clone();
                }
                let mut r = self.apply_core(&a, who, true);
                tag_form(&mut r);
                r
            }
        }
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
    new["mws"]["form"] = json!({"kind": OP, "result": "confirmed", "label": LABEL,
        "note": "below a passkey signature; not owner proof"});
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

    fn form_ok() -> (String, Value) {
        let f = confirm_form("F-058", "a title", "my words");
        (f.message, f.schema)
    }

    #[test]
    fn the_confirm_form_passes_the_allowlist() {
        let (m, s) = form_ok();
        assert_eq!(check_schema(&m, &s), Ok(()));
        assert!(answer_fits(&s, &json!({"said_it": "yes"})));
        assert!(answer_fits(&s, &json!({"said_it": "no"})));
        assert!(!answer_fits(&s, &json!({"said_it": "maybe"})));
        assert!(!answer_fits(&s, &json!({})));
        assert!(!answer_fits(&s, &json!({"said_it": "yes", "extra": 1})));
        assert!(!answer_fits(&s, &json!("yes")));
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
            json!({"type": "object", "properties": {}}),
            json!({"type": "object", "properties": {"password": {"type": "string", "maxLength": 20}}}),
            json!({"type": "object", "properties": {"api_key": {"type": "boolean"}}}),
            json!({"type": "object", "properties": {"Token": {"type": "boolean"}}}),
            json!({"type": "object", "properties": {"a": {"type": "boolean"}}, "required": ["b"]}),
            json!({"type": "object", "properties": {"a": {"type": "boolean"}}, "additionalProperties": true}),
            json!({"type": "string"}),
        ];
        for s in bad {
            assert!(check_schema("ok", &s).is_err(), "{s}");
        }
        let fine = json!({"type": "object", "properties": {"a": {"type": "boolean"}}});
        assert!(check_schema("", &fine).is_err());
        assert!(check_schema(&"x".repeat(MESSAGE_MAX + 1), &fine).is_err());
        assert!(check_schema("ok", &fine).is_ok());
        // the ask path refuses before sending
        let req = FormRequest {
            key: "k".into(),
            message: "ok".into(),
            schema: json!({"type": "object", "properties": {"password": {"type": "boolean"}}}),
        };
        assert!(params_of(&req).is_err());
    }

    #[test]
    fn the_reserved_label_is_found_anywhere() {
        let ops = json!([{"op": "update", "id": "F-1", "set": {"words_label": LABEL}}]);
        assert_eq!(
            reserved_label_at(&ops).as_deref(),
            Some("/0/set/words_label")
        );
        let nested = json!([{"op": "for_each", "template": {"fields": {"a": [LABEL]}}}]);
        assert!(reserved_label_at(&nested).is_some());
        assert!(
            reserved_label_at(&json!([{"op": "update", "set": {"words_label": "relayed"}}]))
                .is_none()
        );
    }

    #[test]
    fn only_a_confirm_call_is_a_confirm_call() {
        assert!(is_confirm_call(&json!({"ops": [{"op": OP, "id": "F-1"}]})));
        assert!(!is_confirm_call(&json!({"ops": [{"op": "update"}]})));
        assert!(!is_confirm_call(&json!({"plan_id": "pl-1"})));
    }

    #[test]
    fn the_form_key_follows_the_words() {
        let a = confirm_form("F-058", "t", "one");
        let b = confirm_form("F-058", "t", "two");
        assert_ne!(a.key, b.key);
        assert_eq!(a.key, confirm_form("F-058", "other title", "one").key);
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
