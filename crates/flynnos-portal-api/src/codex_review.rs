//! "I've read it" on a Codex article (FT-1031, FT-1032).
//!
//! `POST /api/v1/items/{id}/reviewed`: Flynn's receipt that he read article
//! `id` at one exact version. The write is one ordinary plugin op,
//! `review_article {id, expected_version}`, run through the same runner as
//! Capture with the writer made from the session alone (a Portal person).
//! TRON's rule CDX-015 lets only Flynn (the owner, or a signed-in Portal
//! person) set the receipt, so an agent token can never write one, here or
//! through MCP. If the article changed since the version on his screen, the
//! write is a conflict (409) and nothing is written: he reads it again.
//!
//! Body: `{"idempotency_key": "...", "version": N}`; nothing else. The route
//! checks the id shape and that it is an article id (`CDX-n`); the store
//! checks the rest.

use crate::commands::{CommandReply, Commands};
use crate::envelope::{CommandEnvelope, EnvelopeError};
use crate::item::id_shape_ok;
use crate::routes::{ApiState, admit, reply};
use axum::extract::{Request, State};
use axum::response::Response;
use flynnos_auth::portal_session::{Principal, Stamp};
use http::{Method, StatusCode};
use serde::Deserialize;
use serde_json::json;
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

fn envelope(id: &str, key: String, version: u32) -> Result<CommandEnvelope, EnvelopeError> {
    let env = json!({
        "v": crate::envelope::VERSION,
        "mode": "apply",
        "ops": [{"op": "review_article", "id": id, "expected_version": format!("v:{version}")}],
        "idempotency_key": key,
    });
    CommandEnvelope::parse(env.to_string().as_bytes())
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
    let env = match envelope(&id, b.idempotency_key, b.version) {
        Ok(e) => e,
        Err(EnvelopeError::Key) => {
            return bad(
                "idempotency_key must be 8 to 128 visible characters",
                "idempotency_key",
            );
        }
        Err(e) => return bad(e.to_string(), "envelope"),
    };
    // The writer comes from the session alone (M5, FT-254): the body has no
    // field that could name one.
    let stamp = Stamp::new(Principal::Portal(access.principal.clone()), None);
    let commands: Arc<dyn Commands> = Arc::clone(&s.commands);
    match tokio::task::spawn_blocking(move || -> CommandReply { commands.run(&stamp, env) }).await {
        Ok(done) => reply(done.status, done.body),
        Err(_) => reply(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({"error": "internal"}),
        ),
    }
}
