//! "Read this for me" (Portal stage 8, photo to fact, FT-292).
//!
//! `POST /api/v1/items/{id}/read-me`: marks an item that has a photo or a PDF
//! attached for Claude to read. No model runs on the box: the mark is one
//! ordinary `tag` op (the tag [`READ_ME_TAG`]) run through the same runner as
//! Capture, with the writer made from the session alone. Claude finds marked
//! items with the ordinary `find` filter `{"tags": {"contains": "read-me"}}`,
//! reads the files through MCP and writes what it sees as ordinary field
//! updates, which the ledger stamps as AI guesses.
//!
//! Body: `{"idempotency_key": "...", "blob"?: "blob:sha256:<64 hex>"}`; nothing
//! else. The route checks, from the item source, that the item exists and that
//! the file (or, with no `blob`, at least one attachment) is an image or a PDF;
//! otherwise 404 `not_found` or 422 `nothing_to_read` and nothing is written.
//! The blob, when given, is recorded in the change's reason so the history
//! says which file was meant. Marking an item that is already marked changes
//! nothing and is safe to repeat.

use crate::commands::{CommandReply, Commands};
use crate::envelope::{CommandEnvelope, EnvelopeError};
use crate::item::{ItemAnswer, id_shape_ok};
use crate::routes::{ApiState, admit, reply};
use axum::extract::{Request, State};
use axum::response::Response;
use flynnos_auth::portal_session::{Principal, Stamp};
use http::{Method, StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

/// The tag that means "Claude, read the files on this item".
pub const READ_ME_TAG: &str = "read-me";
/// The largest body this route reads.
pub const MAX_READ_ME_BYTES: usize = 2 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadMeBody {
    idempotency_key: String,
    #[serde(default)]
    blob: Option<String>,
}

fn bad(message: impl Into<String>, kind: &str) -> Response {
    reply(
        StatusCode::BAD_REQUEST,
        json!({"error": "bad_read_me", "message": message.into(), "kind": kind}),
    )
}

/// `blob:sha256:` and 64 lowercase hex digits.
fn blob_shape_ok(b: &str) -> bool {
    b.strip_prefix("blob:sha256:")
        .is_some_and(|h| h.len() == 64 && h.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')))
}

/// A file Claude can read: a photo or a PDF.
fn readable(mime: &str) -> bool {
    mime.starts_with("image/") || mime == "application/pdf"
}

/// Is there something to read on this item answer (the one `blob`, or any)?
/// An attachment row is `{link, hash, filename, caption, size, mime}`.
fn has_readable(item: &Value, blob: Option<&str>) -> bool {
    item["attachments"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .any(|a| {
            // attachments carry the bare hash; the request names `blob:sha256:<hex>`
            blob.is_none_or(|b| {
                b.strip_prefix("blob:sha256:")
                    .is_some_and(|h| a["hash"].as_str() == Some(h))
            }) && a["mime"].as_str().is_some_and(readable)
        })
}

fn envelope(id: &str, key: String, blob: Option<&str>) -> Result<CommandEnvelope, EnvelopeError> {
    let reason = match blob {
        Some(b) => format!("Read this for me: {b}"),
        None => "Read the files on this item for me".to_string(),
    };
    let env = json!({
        "v": crate::envelope::VERSION,
        "mode": "apply",
        "ops": [{"op": "tag", "id": id, "tags": [READ_ME_TAG]}],
        "idempotency_key": key,
        "reason": reason,
    });
    CommandEnvelope::parse(env.to_string().as_bytes())
}

/// `POST /api/v1/items/{id}/read-me`.
pub(crate) async fn read_me(State(s): State<ApiState>, req: Request) -> Response {
    if req.method() != Method::POST {
        return crate::routes::gated_unknown(State(s), req).await;
    }
    // the page rules (origin check) ran in the guard layer; the gate is next,
    // before any of the body is read
    let access = match admit(&s, req.headers()).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    let id = req
        .uri()
        .path()
        .strip_prefix("/api/v1/items/")
        .and_then(|p| p.strip_suffix("/read-me"))
        .unwrap_or("")
        .to_string();
    let body = match axum::body::to_bytes(req.into_body(), MAX_READ_ME_BYTES).await {
        Ok(b) => b,
        Err(_) => {
            let r = reply(
                StatusCode::PAYLOAD_TOO_LARGE,
                json!({"error": "too_large", "max_bytes": MAX_READ_ME_BYTES}),
            );
            return crate::gate::with_cookie(r, &access);
        }
    };
    let r = run(&s, &access, id, &body).await;
    crate::gate::with_cookie(r, &access)
}

async fn run(s: &ApiState, access: &crate::gate::Access, id: String, body: &[u8]) -> Response {
    let Some(source) = s.items.clone() else {
        return reply(
            StatusCode::NOT_IMPLEMENTED,
            json!({"error": "not_implemented"}),
        );
    };
    if !id_shape_ok(&id) {
        return bad("an item id looks like FT-21", "id");
    }
    let b = match serde_json::from_slice::<ReadMeBody>(body) {
        Ok(b) => b,
        Err(e) => return bad(format!("not a read-me request: {e}"), "json"),
    };
    if b.blob.as_deref().is_some_and(|x| !blob_shape_ok(x)) {
        return bad("blob looks like blob:sha256:<64 hex digits>", "blob");
    }
    let env = match envelope(&id, b.idempotency_key, b.blob.as_deref()) {
        Ok(e) => e,
        Err(EnvelopeError::Key) => {
            return bad(
                "idempotency_key must be 8 to 128 visible characters",
                "idempotency_key",
            );
        }
        Err(e) => return bad(e.to_string(), "envelope"),
    };
    // the item must be there and hold something Claude can read
    let (look_id, look_blob) = (id.clone(), b.blob.clone());
    let found = tokio::task::spawn_blocking(move || match source.item(&look_id) {
        ItemAnswer::NotFound => None,
        ItemAnswer::Found(v) => Some(has_readable(&v, look_blob.as_deref())),
    })
    .await;
    match found {
        Err(_) => {
            return reply(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({"error": "internal"}),
            );
        }
        Ok(None) => return reply(StatusCode::NOT_FOUND, json!({"error": "not_found"})),
        Ok(Some(false)) => {
            return reply(
                StatusCode::UNPROCESSABLE_ENTITY,
                json!({"error": "nothing_to_read",
                       "message": "only a photo or a PDF attached to this item can be read"}),
            );
        }
        Ok(Some(true)) => {}
    }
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
