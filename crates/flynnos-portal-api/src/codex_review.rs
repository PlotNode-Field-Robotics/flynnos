//! "I've read it" on a Codex article (FT-1031, FT-1032).
//!
//! `POST /api/v1/items/{id}/reviewed`: Flynn's receipt that he read article
//! `id` at one exact version. The write is one ordinary plugin op,
//! `review_article {id, expected_version}`, run through the same runner as
//! Capture with the writer made from the session alone (a Portal person).
//! It is planned, then the plan applied: TRON's apply without a plan takes
//! only merge-safe ops, and a plugin op is not one (FT-1104).
//! TRON's rule CDX-015 lets only Flynn (the owner, or a signed-in Portal
//! person) set the receipt, so an agent token can never write one, here or
//! through MCP. If the article changed since the version on his screen, the
//! write is a conflict (409) and nothing is written: he reads it again. A
//! conflict on a version whose receipt is already there (a retry of a press
//! that worked, whose answer was lost) is answered 200 (FT-1476).
//!
//! Body: `{"idempotency_key": "...", "version": N}`; nothing else. The route
//! checks the id shape and that it is an article id (`CDX-n`); the store
//! checks the rest.

use crate::commands::{CommandReply, Commands};
use crate::envelope::{CommandEnvelope, EnvelopeError};
use crate::item::{ItemAnswer, ItemSource, id_shape_ok};
use crate::routes::{ApiState, admit, reply};
use axum::extract::{Request, State};
use axum::response::Response;
use flynnos_auth::portal_session::{Principal, Stamp};
use http::{Method, StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

/// The largest body this route reads.
pub const MAX_REVIEWED_BYTES: usize = 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviewedBody {
    idempotency_key: String,
    version: u32,
}

fn bad(message: impl Into<String>, kind: &str) -> Response {
    reply(
        StatusCode::BAD_REQUEST,
        json!({"error": "bad_reviewed", "message": message.into(), "kind": kind}),
    )
}

fn envelope(id: &str, key: &str, version: u32) -> Result<CommandEnvelope, EnvelopeError> {
    let env = json!({
        "v": crate::envelope::VERSION,
        "mode": "plan",
        "ops": [{"op": "review_article", "id": id, "expected_version": format!("v:{version}")}],
        "idempotency_key": key,
    });
    CommandEnvelope::parse(env.to_string().as_bytes())
}

/// A refused plan whose every problem is a conflict: the op says so when
/// the version read is not the article's now.
fn stale(r: &CommandReply) -> bool {
    r.status == StatusCode::UNPROCESSABLE_ENTITY
        && r.body
            .get("problems")
            .and_then(Value::as_array)
            .is_some_and(|ps| !ps.is_empty() && ps.iter().all(|p| p["code"] == "conflict"))
}

/// Is Flynn's receipt on article `id` already at `version`? The press moved
/// the article on, so a retry of it reads as a conflict. No item source, or
/// no receipt for exactly that version: no. Blocking.
fn already_read(items: Option<&dyn ItemSource>, id: &str, version: u32) -> bool {
    matches!(
        items.map(|s| s.item(id)),
        Some(ItemAnswer::Found(v))
            if v["article"]["review"]["read"].as_u64() == Some(u64::from(version))
    )
}

/// The write itself, through `run` (the command runner as the signed-in
/// person): plan `review_article`, then apply that plan with the same key.
/// A plan refused (a conflict, a rule) is the answer as it is. Blocking.
/// Public so the daemon's tests can run it through the real runner and TRON
/// (FT-1104: a fake runner hid that an inline apply is refused).
pub fn mark_read(
    id: &str,
    key: &str,
    version: u32,
    mut run: impl FnMut(CommandEnvelope) -> CommandReply,
) -> CommandReply {
    let bad = |m: String| CommandReply {
        status: StatusCode::BAD_REQUEST,
        body: json!({"error": "bad_reviewed", "message": m, "kind": "envelope"}),
    };
    let plan = match envelope(id, key, version) {
        Ok(e) => e,
        Err(e) => return bad(e.to_string()),
    };
    let planned = run(plan);
    if stale(&planned) {
        // the article changed since the version on his screen: 409, so the
        // page asks him to read it again (FT-1104)
        return CommandReply {
            status: StatusCode::CONFLICT,
            body: json!({
                "error": "conflict",
                "message": "it changed since you read it; nothing was written",
                "problems": planned.body.get("problems").cloned().unwrap_or(Value::Null),
            }),
        };
    }
    if planned.status != StatusCode::OK {
        return planned;
    }
    let Some(pid) = planned.body.get("plan_id").and_then(Value::as_str) else {
        return CommandReply {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            body: json!({"error": "internal"}),
        };
    };
    let apply = json!({
        "v": crate::envelope::VERSION,
        "mode": "apply",
        "plan_id": pid,
        "idempotency_key": key,
    });
    match CommandEnvelope::parse(apply.to_string().as_bytes()) {
        Ok(env) => run(env),
        Err(e) => bad(e.to_string()),
    }
}

/// `POST /api/v1/items/{id}/reviewed`.
pub(crate) async fn reviewed(State(s): State<ApiState>, req: Request) -> Response {
    if req.method() != Method::POST {
        return crate::routes::gated_unknown(State(s), req).await;
    }
    let access = match admit(&s, req.headers()).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    let id = req
        .uri()
        .path()
        .strip_prefix("/api/v1/items/")
        .and_then(|p| p.strip_suffix("/reviewed"))
        .unwrap_or("")
        .to_string();
    let body = match axum::body::to_bytes(req.into_body(), MAX_REVIEWED_BYTES).await {
        Ok(b) => b,
        Err(_) => {
            let r = reply(
                StatusCode::PAYLOAD_TOO_LARGE,
                json!({"error": "too_large", "max_bytes": MAX_REVIEWED_BYTES}),
            );
            return crate::gate::with_cookie(r, &access);
        }
    };
    let r = run(&s, &access, id, &body).await;
    crate::gate::with_cookie(r, &access)
}

async fn run(s: &ApiState, access: &crate::gate::Access, id: String, body: &[u8]) -> Response {
    if !id_shape_ok(&id) || !id.starts_with("CDX-") {
        return bad("an article id looks like CDX-12", "id");
    }
    let b = match serde_json::from_slice::<ReviewedBody>(body) {
        Ok(b) => b,
        Err(e) => return bad(format!("not an I've-read-it request: {e}"), "json"),
    };
    if b.version == 0 {
        return bad("version is the article version read, 1 or more", "version");
    }
    // checked here first for the field's own message
    if let Err(e) = envelope(&id, &b.idempotency_key, b.version) {
        return match e {
            EnvelopeError::Key => bad(
                "idempotency_key must be 8 to 128 visible characters",
                "idempotency_key",
            ),
            e => bad(e.to_string(), "envelope"),
        };
    }
    // The writer comes from the session alone (M5, FT-254): the body has no
    // field that could name one.
    let stamp = Stamp::new(Principal::Portal(access.principal.clone()), None);
    let commands: Arc<dyn Commands> = Arc::clone(&s.commands);
    let items = s.items.clone();
    let work = move || -> CommandReply {
        let done = mark_read(&id, &b.idempotency_key, b.version, |env| {
            commands.run(&stamp, env)
        });
        if done.status == StatusCode::CONFLICT && already_read(items.as_deref(), &id, b.version) {
            return CommandReply {
                status: StatusCode::OK,
                body: json!({"ok": true, "already": true}),
            };
        }
        done
    };
    match tokio::task::spawn_blocking(work).await {
        Ok(done) => reply(done.status, done.body),
        Err(_) => reply(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({"error": "internal"}),
        ),
    }
}
