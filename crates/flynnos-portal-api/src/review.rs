//! The Review stack (Portal stage 5, server side): two session-gated routes.
//!
//! * `GET /api/v1/review`: the one stack of things waiting for a yes or a no
//!   (F-065.2): unverified facts and proposals only, never routine agent
//!   writes (F-057.1). Today that is the unconfirmed assets; the daemon
//!   builds the answer from a list of providers, and HA link suggestions
//!   (stage 10) and adopt-a-sticker proposals (stage 12) are more entries in
//!   that list, with no change here. The answer is whatever the
//!   [`ReviewSource`] returns; the page reads `items[]`.
//! * `POST /api/v1/review/act`: one decision on one card.
//!
//! # The act body
//!
//! `{"id": "AS-7", "action": "confirm" | "reject" | "ask" | "undo",
//! "expected_version": "v:3", "idempotency_key": "...",
//! "reason"?: "...", "question"?: "...", "receipt"?: "rc-12"}`; nothing else.
//!
//! | action    | needs | runs (through the same runner as `/api/v1/command`) |
//! |-----------|-------|------------------------------------------------------|
//! | `confirm` | `id`, `expected_version` | the `confirm` op |
//! | `reject`  | `id`, `expected_version`; `reason` optional | the `ignore` op, with the reason (a plain default when none is given) |
//! | `ask`     | `id`; `question` optional | a `comment` on the item for the agents to read, starting with [`ASK_PREFIX`]; it changes nothing else, so the card stays in the stack, marked as asked, until an agent answers by changing the item |
//! | `undo`    | `receipt` | the `undo` op for the receipt an earlier act returned (the write's own undo window, 15 minutes; only for the writer) |
//!
//! There is no second write path: confirm, reject and undo are planned and
//! applied in one request as the signed-in person (the writer comes from the
//! session alone, so the ledger records Flynn on the Portal, with the
//! session's passkey label), and a stale `expected_version` answers 409
//! `conflict` with nothing written. The key makes the request safe to send
//! again only for `ask`; a confirm or reject sent twice finds the card gone
//! or changed and answers as the second one would (a conflict).
//!
//! The act answer is the runner's, plus `action`, `id` and, when the write
//! was recorded, `receipt` (what `undo` takes).

use crate::commands::Commands;
use crate::envelope::CommandEnvelope;
use crate::routes::{ApiState, admit, reply};
use axum::extract::{Request, State};
use axum::response::Response;
use flynnos_auth::portal_session::{Principal, Stamp};
use http::{Method, StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

/// What starts the comment an `ask` writes. The daemon uses it to mark a
/// card as asked, so it is one string in one place.
pub const ASK_PREFIX: &str = "Question from Flynn (Review stack): ";
/// The question when none was typed.
pub const DEFAULT_QUESTION: &str = "How do you know this, and how sure are you?";
/// The reason a reject carries when none was typed.
pub const DEFAULT_REJECT_REASON: &str = "Rejected in the Review stack";
/// The largest act body.
const MAX_BODY: usize = 4 * 1024;
/// Text bounds, in characters.
pub const MAX_REASON_CHARS: usize = 300;
pub const MAX_QUESTION_CHARS: usize = 1000;

/// Where the stack comes from. Blocking.
pub trait ReviewSource: Send + Sync + 'static {
    /// The stack as JSON: `{"head": N, "total": N, "items": [...]}`.
    fn stack(&self) -> Value;
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ActBody {
    #[serde(default)]
    id: Option<String>,
    action: String,
    #[serde(default)]
    expected_version: Option<String>,
    idempotency_key: String,
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    question: Option<String>,
    #[serde(default)]
    receipt: Option<String>,
}

fn bad(message: impl Into<String>) -> Response {
    reply(
        StatusCode::BAD_REQUEST,
        json!({"error": "bad_review_act", "message": message.into()}),
    )
}

fn plain_id(s: &str) -> bool {
    // PREFIX-N, such as AS-12: upper-case letters, a dash, digits
    let Some((p, n)) = s.split_once('-') else {
        return false;
    };
    (2..=4).contains(&p.len())
        && p.bytes().all(|b| b.is_ascii_uppercase())
        && (1..=12).contains(&n.len())
        && n.bytes().all(|b| b.is_ascii_digit())
}

fn plain_version(s: &str) -> bool {
    s.strip_prefix("v:")
        .is_some_and(|n| (1..=10).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit()))
}

fn plain_receipt(s: &str) -> bool {
    s.strip_prefix("rc-")
        .is_some_and(|n| (1..=12).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit()))
}

/// What a checked act runs: the ops, the reason, and whether the ops need a
/// plan first (an inline apply takes only merge-safe ops, and a comment is).
struct Steps {
    ops: Vec<Value>,
    reason: Option<String>,
    planned: bool,
    action: &'static str,
}

fn steps(b: &ActBody) -> Result<Steps, Response> {
    let id = b.id.as_deref().map(str::trim);
    let need_id = || match id {
        Some(i) if plain_id(i) => Ok(i.to_string()),
        _ => Err(bad("id is an item id such as AS-12")),
    };
    let need_version = || match b.expected_version.as_deref() {
        Some(v) if plain_version(v) => Ok(v.to_string()),
        _ => Err(bad(
            "expected_version is the version the card was read at, such as v:3",
        )),
    };
    let text = |v: &Option<String>, max: usize, what: &str| -> Result<Option<String>, Response> {
        match v.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
            None => Ok(None),
            Some(t) if t.chars().count() <= max => Ok(Some(t.to_string())),
            Some(_) => Err(bad(format!("{what} is at most {max} characters"))),
        }
    };
    // an action only takes the fields it uses
    let only = |extra: &[(&str, bool)]| -> Result<(), Response> {
        for (name, present) in extra {
            if *present {
                return Err(bad(format!("{name} is not used by {}", b.action)));
            }
        }
        Ok(())
    };
    match b.action.as_str() {
        "confirm" => {
            only(&[
                ("reason", b.reason.is_some()),
                ("question", b.question.is_some()),
                ("receipt", b.receipt.is_some()),
            ])?;
            Ok(Steps {
                ops: vec![json!({"op": "confirm", "id": need_id()?,
                                  "expected_version": need_version()?})],
                reason: Some("Confirmed in the Review stack (Portal)".into()),
                planned: true,
                action: "confirm",
            })
        }
        "reject" => {
            only(&[
                ("question", b.question.is_some()),
                ("receipt", b.receipt.is_some()),
            ])?;
            let reason = text(&b.reason, MAX_REASON_CHARS, "reason")?
                .unwrap_or_else(|| DEFAULT_REJECT_REASON.into());
            Ok(Steps {
                ops: vec![json!({"op": "ignore", "id": need_id()?,
                                  "expected_version": need_version()?})],
                reason: Some(reason),
                planned: true,
                action: "reject",
            })
        }
        "ask" => {
            only(&[
                ("expected_version", b.expected_version.is_some()),
                ("reason", b.reason.is_some()),
                ("receipt", b.receipt.is_some()),
            ])?;
            let q = text(&b.question, MAX_QUESTION_CHARS, "question")?
                .unwrap_or_else(|| DEFAULT_QUESTION.into());
            Ok(Steps {
                ops: vec![json!({"op": "comment", "id": need_id()?,
                                  "body": format!("{ASK_PREFIX}{q}")})],
                reason: None,
                planned: false,
                action: "ask",
            })
        }
        "undo" => {
            only(&[
                ("id", b.id.is_some()),
                ("expected_version", b.expected_version.is_some()),
                ("reason", b.reason.is_some()),
                ("question", b.question.is_some()),
            ])?;
            let rc = match b.receipt.as_deref() {
                Some(r) if plain_receipt(r) => r.to_string(),
                _ => return Err(bad("receipt is a receipt id such as rc-12")),
            };
            Ok(Steps {
                ops: vec![json!({"op": "undo", "receipt": rc})],
                reason: Some("Undone from the Review stack (Portal)".into()),
                planned: true,
                action: "undo",
            })
        }
        _ => Err(bad("action is confirm, reject, ask or undo")),
    }
}

fn envelope(
    mode: &str,
    ops: Option<&[Value]>,
    plan_id: Option<&str>,
    key: &str,
    reason: Option<&str>,
) -> Result<CommandEnvelope, String> {
    let mut e = json!({"v": crate::envelope::VERSION, "mode": mode, "idempotency_key": key});
    if let Some(o) = ops {
        e["ops"] = json!(o);
    }
    if let Some(p) = plan_id {
        e["plan_id"] = json!(p);
    }
    if let Some(r) = reason {
        e["reason"] = json!(r);
    }
    CommandEnvelope::parse(e.to_string().as_bytes()).map_err(|e| e.to_string())
}

/// Run the steps through the command runner as `stamp`: plan then apply the
/// plan, or one inline apply. Blocking.
fn run(commands: &dyn Commands, stamp: &Stamp, s: &Steps, key: &str) -> crate::CommandReply {
    let refuse = |m: String| crate::CommandReply {
        status: StatusCode::BAD_REQUEST,
        body: json!({"error": "bad_review_act", "message": m}),
    };
    if !s.planned {
        return match envelope("apply", Some(&s.ops), None, key, s.reason.as_deref()) {
            Ok(env) => commands.run(stamp, env),
            Err(m) => refuse(m),
        };
    }
    let planned = match envelope("plan", Some(&s.ops), None, key, s.reason.as_deref()) {
        Ok(env) => commands.run(stamp, env),
        Err(m) => return refuse(m),
    };
    if planned.status != StatusCode::OK {
        return planned;
    }
    let Some(pid) = planned.body.get("plan_id").and_then(Value::as_str) else {
        return crate::CommandReply {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            body: json!({"error": "internal"}),
        };
    };
    match envelope("apply", None, Some(pid), key, None) {
        Ok(env) => commands.run(stamp, env),
        Err(m) => refuse(m),
    }
}

/// The gate, then the source. `Err` is the response to send as it is.
async fn gated(
    s: &ApiState,
    headers: &http::HeaderMap,
) -> Result<(crate::gate::Access, Arc<dyn ReviewSource>), Response> {
    let access = admit(s, headers).await?;
    match s.review.clone() {
        Some(r) => Ok((access, r)),
        None => Err(crate::gate::with_cookie(
            reply(
                StatusCode::NOT_IMPLEMENTED,
                json!({"error": "not_implemented"}),
            ),
            &access,
        )),
    }
}

/// `GET /api/v1/review`.
pub(crate) async fn stack(State(s): State<ApiState>, req: Request) -> Response {
    if req.method() != Method::GET {
        return crate::routes::gated_unknown(State(s), req).await;
    }
    let (access, src) = match gated(&s, req.headers()).await {
        Ok(x) => x,
        Err(r) => return r,
    };
    let r = tokio::task::spawn_blocking(move || reply(StatusCode::OK, src.stack()))
        .await
        .unwrap_or_else(|_| {
            reply(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({"error": "internal"}),
            )
        });
    crate::gate::with_cookie(r, &access)
}

/// `POST /api/v1/review/act`.
pub(crate) async fn act(State(s): State<ApiState>, req: Request) -> Response {
    if req.method() != Method::POST {
        return crate::routes::gated_unknown(State(s), req).await;
    }
    // the page rules (origin check) ran in the guard layer; the gate is next,
    // before any of the body is read. It needs a source too (501 without),
    // so a build with no review answers the same as the read route.
    let (access, _src) = match gated(&s, req.headers()).await {
        Ok(x) => x,
        Err(r) => return r,
    };
    let body = match axum::body::to_bytes(req.into_body(), MAX_BODY).await {
        Ok(b) => b,
        Err(_) => {
            return crate::gate::with_cookie(
                reply(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    json!({"error": "too_large", "max_bytes": MAX_BODY}),
                ),
                &access,
            );
        }
    };
    let r = match serde_json::from_slice::<ActBody>(&body) {
        Err(e) => bad(format!("not a review act: {e}")),
        Ok(b) => match steps(&b) {
            Err(r) => r,
            Ok(st) => {
                // The writer comes from the session alone (M5, FT-254): the
                // body has no field that could name one.
                let stamp = Stamp::new(Principal::Portal(access.principal.clone()), None);
                let commands: Arc<dyn Commands> = Arc::clone(&s.commands);
                let key = b.idempotency_key.clone();
                let id = b.id.clone();
                match tokio::task::spawn_blocking(move || {
                    let done = run(&*commands, &stamp, &st, &key);
                    (done, st.action)
                })
                .await
                {
                    Ok((done, action)) => {
                        let mut out = done.body;
                        if done.status.is_success()
                            && let Some(o) = out.as_object_mut()
                        {
                            o.insert("action".into(), json!(action));
                            if let Some(id) = id {
                                o.insert("id".into(), json!(id));
                            }
                        }
                        reply(done.status, out)
                    }
                    Err(_) => reply(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        json!({"error": "internal"}),
                    ),
                }
            }
        },
    };
    crate::gate::with_cookie(r, &access)
}

#[cfg(test)]
pub(crate) mod fixed {
    use super::*;
    use std::sync::Mutex;

    /// A source with a fixed answer that counts its reads.
    pub struct FixedReview {
        pub stack: Value,
        pub reads: Mutex<u32>,
    }

    impl ReviewSource for FixedReview {
        fn stack(&self) -> Value {
            *self.reads.lock().unwrap() += 1;
            self.stack.clone()
        }
    }
}
