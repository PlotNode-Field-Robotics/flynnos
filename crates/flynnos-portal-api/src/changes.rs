//! Recent changes and undo by change set (Portal stage 5, F-065.2, F-024.6).
//!
//! * `GET /api/v1/changes`: the recent change sets (one TRON receipt `rc-N`
//!   each), newest first: who made it, when, why, how many items it touched,
//!   and whether this session may undo it now (and if not, the plain reason:
//!   too late, someone else's write, already undone, not a kind undo covers).
//!   Every row carries `v`, an opaque version of what the row showed.
//! * `POST /api/v1/changes/undo`: body `{receipt, v, idempotency_key,
//!   reason?}`. `receipt` and `v` come from a row the person was shown; a
//!   receipt that is not in the list is refused (404 `not_listed`), and a `v`
//!   that no longer matches (the items moved on, or it was undone) is a 409
//!   `changed_since_listed` that tells the page to refresh. After that the
//!   undo is one `undo` op, planned and then applied (TRON takes an undo only
//!   as plan then apply) through the same [`Commands`] runner as every other
//!   Portal write, so TRON's own undo (its window, its rights, its
//!   per-item version pins) decides, the shared write checks run, and the
//!   result is an ordinary recorded change by the signed-in person with a
//!   reason. There is no second undo here, and no way to widen who may undo
//!   what. Undoing an undo is whatever TRON allows (an undo is a receipt like
//!   any other and is listed the same way).
//!
//! **Neither `v` nor "it is listed" is authorisation.** They only make sure the
//! person acts on what they were shown. Whether the undo happens is TRON's
//! decision at apply time (writer or owner, the window, every item's version);
//! a stale or replayed click is refused there as well. A retry of an undo that
//! already went through finds the row changed (`changed_since_listed`, worded
//! so that it does not claim someone else moved it); TRON replays the same
//! idempotency key without writing twice.
//!
//! The data comes from a [`ChangeSource`] the daemon supplies; this crate has
//! no ledger. Without one the routes answer 501 after the gate. The origin
//! check ran in the guard layer before any of this.

use crate::envelope::{CommandEnvelope, Mode};
use crate::routes::{ApiState, admit, reply};
use axum::extract::{Request, State};
use axum::response::Response;
use flynnos_auth::portal_session::{Principal, Stamp};
use http::{Method, StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

/// The largest undo body.
const MAX_BODY: usize = 2048;
/// The longest reason a person may give.
pub const MAX_REASON_CHARS: usize = 200;
/// The reason written when the person gives none.
pub const DEFAULT_REASON: &str = "Undone from Recent changes (Portal)";

/// Why an undo was refused before TRON was asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangeRefusal {
    pub status: StatusCode,
    /// `not_listed`, `changed_since_listed`, `too_late`, `not_permitted`...
    pub code: &'static str,
    /// A plain sentence for the person.
    pub message: String,
}

/// Where the change list comes from. Blocking.
pub trait ChangeSource: Send + Sync + 'static {
    /// The list as JSON for the signed-in person `who`:
    /// `{now_ms, window_s, changes: [...]}` (see the daemon's `portal_changes`).
    fn list(&self, who: &Stamp) -> Value;
    /// Whether `who` may be offered undo of `receipt` (`rc-N`) as it was
    /// listed under version `v`. `Ok` only when it is in the list now with
    /// that very version and TRON's own checks would let it through. This is
    /// a guard against acting on a stale page, not an authorisation: TRON
    /// decides again when the undo is applied.
    fn check(&self, who: &Stamp, receipt: &str, v: &str) -> Result<(), ChangeRefusal>;
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UndoBody {
    receipt: String,
    v: String,
    idempotency_key: String,
    #[serde(default)]
    reason: Option<String>,
}

fn bad(message: impl Into<String>) -> Response {
    reply(
        StatusCode::BAD_REQUEST,
        json!({"error": "bad_request", "message": message.into()}),
    )
}

/// The gate, then the source. `Err` is the response to send as it is.
async fn gated(
    s: &ApiState,
    headers: &http::HeaderMap,
) -> Result<(crate::gate::Access, Arc<dyn ChangeSource>), Response> {
    let access = admit(s, headers).await?;
    match s.changes.clone() {
        Some(c) => Ok((access, c)),
        None => Err(crate::gate::with_cookie(
            reply(
                StatusCode::NOT_IMPLEMENTED,
                json!({"error": "not_implemented"}),
            ),
            &access,
        )),
    }
}

fn internal() -> Response {
    reply(
        StatusCode::INTERNAL_SERVER_ERROR,
        json!({"error": "internal"}),
    )
}

/// `GET /api/v1/changes`.
pub(crate) async fn list(State(s): State<ApiState>, req: Request) -> Response {
    if req.method() != Method::GET {
        return crate::routes::gated_unknown(State(s), req).await;
    }
    let (access, src) = match gated(&s, req.headers()).await {
        Ok(x) => x,
        Err(r) => return r,
    };
    let r = if req.uri().query().is_some_and(|q| !q.is_empty()) {
        bad("this route takes no parameters")
    } else {
        let stamp = Stamp::new(Principal::Portal(access.principal.clone()), None);
        tokio::task::spawn_blocking(move || reply(StatusCode::OK, src.list(&stamp)))
            .await
            .unwrap_or_else(|_| internal())
    };
    crate::gate::with_cookie(r, &access)
}

/// `POST /api/v1/changes/undo`.
pub(crate) async fn undo(State(s): State<ApiState>, req: Request) -> Response {
    if req.method() != Method::POST {
        return crate::routes::gated_unknown(State(s), req).await;
    }
    // the page rules (origin check) ran in the guard layer; the gate is next,
    // before any of the body is read
    let (access, src) = match gated(&s, req.headers()).await {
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
    let r = match serde_json::from_slice::<UndoBody>(&body) {
        Err(e) => bad(format!("not an undo request: {e}")),
        Ok(b) => match envelope_for(b) {
            Err(r) => r,
            Ok((receipt, v, env)) => {
                // the writer comes from the session alone (M5, FT-254)
                let stamp = Stamp::new(Principal::Portal(access.principal.clone()), None);
                let commands = Arc::clone(&s.commands);
                tokio::task::spawn_blocking(move || {
                    if let Err(no) = src.check(&stamp, &receipt, &v) {
                        return reply(
                            no.status,
                            json!({"error": no.code, "message": no.message, "refresh": true}),
                        );
                    }
                    // an undo is never an inline apply: plan it (TRON checks
                    // the window and every field it would put back), then
                    // apply that plan under the same key
                    let planned = commands.run(&stamp, env.clone());
                    let plan_id = planned.body.get("plan_id").and_then(Value::as_str);
                    let Some(plan_id) = plan_id.filter(|_| planned.status == StatusCode::OK) else {
                        return reply(planned.status, planned.body);
                    };
                    let apply = CommandEnvelope {
                        mode: Mode::Apply,
                        ops: vec![],
                        plan_id: Some(plan_id.to_string()),
                        ..env
                    };
                    let done = commands.run(&stamp, apply);
                    reply(done.status, done.body)
                })
                .await
                .unwrap_or_else(|_| internal())
            }
        },
    };
    crate::gate::with_cookie(r, &access)
}

/// The plan envelope an undo starts as, and the receipt and version to check
/// first.
fn envelope_for(b: UndoBody) -> Result<(String, String, CommandEnvelope), Response> {
    let receipt = b.receipt.trim().to_string();
    let n = receipt
        .strip_prefix("rc-")
        .filter(|d| !d.is_empty() && d.len() <= 18 && d.bytes().all(|c| c.is_ascii_digit()))
        .and_then(|d| d.parse::<u64>().ok())
        .filter(|n| *n > 0);
    if n.is_none() {
        return Err(bad("receipt is a receipt id like rc-12"));
    }
    if b.v.is_empty() || b.v.len() > 64 || !b.v.bytes().all(|c| c.is_ascii_graphic()) {
        return Err(bad("v is the version the list showed"));
    }
    let reason = match b.reason.as_deref().map(str::trim).filter(|r| !r.is_empty()) {
        None => DEFAULT_REASON.to_string(),
        Some(r) if r.chars().count() > MAX_REASON_CHARS => {
            return Err(bad(format!(
                "reason is at most {MAX_REASON_CHARS} characters"
            )));
        }
        Some(r) => r.to_string(),
    };
    let env = json!({
        "v": crate::envelope::VERSION,
        "mode": "plan",
        "ops": [{"op": "undo", "receipt": receipt}],
        "idempotency_key": b.idempotency_key,
        "reason": reason,
    });
    let env =
        CommandEnvelope::parse(env.to_string().as_bytes()).map_err(|e| bad(format!("{e}")))?;
    Ok((receipt, b.v, env))
}

#[cfg(test)]
pub(crate) mod fixed {
    use super::*;
    use std::sync::Mutex;

    /// A source with a fixed list and a fixed verdict that remembers what it
    /// was asked.
    pub struct FixedChanges {
        pub list: Value,
        pub verdict: Mutex<Result<(), ChangeRefusal>>,
        pub asked: Mutex<Vec<(String, String, String)>>,
    }

    impl FixedChanges {
        pub fn new() -> Self {
            FixedChanges {
                list: json!({"now_ms": 1, "window_s": 900, "changes": []}),
                verdict: Mutex::new(Ok(())),
                asked: Mutex::new(vec![]),
            }
        }
    }

    impl ChangeSource for FixedChanges {
        fn list(&self, who: &Stamp) -> Value {
            let mut l = self.list.clone();
            l["for"] = json!(who.writer_name());
            l
        }
        fn check(&self, who: &Stamp, receipt: &str, v: &str) -> Result<(), ChangeRefusal> {
            self.asked.lock().unwrap().push((
                who.writer_name().to_string(),
                receipt.to_string(),
                v.to_string(),
            ));
            self.verdict.lock().unwrap().clone()
        }
    }
}
