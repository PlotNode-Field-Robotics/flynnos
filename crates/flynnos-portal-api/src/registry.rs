//! `GET /api/v1/registry`: the registry the Portal draws screens from (stage 5).
//!
//! A signed-in session gets one JSON document that says what kinds of item
//! exist, which fields each holds (never one a kind marks sensitive), which
//! columns a row of the browser's item index has, and the views (layout,
//! columns, sort, filters) the Views screen offers for each kind. The Portal
//! draws from it, so a new kind or view is a data change on the server and
//! no change to the page (RL-30).
//!
//! The route reads a snapshot from a [`RegistrySource`] and does no work of
//! its own. Nothing here writes, and no query parameter is accepted. Without
//! a source it answers 501 after the gate, like the index. The document
//! carries a `version` that changes when anything in it does; the page keeps
//! it with the copy it draws from.

use crate::routes::{ApiState, admit, reply};
use axum::extract::{Request, State};
use axum::response::Response;
use http::{Method, StatusCode};
use serde_json::{Value, json};

/// Where the registry comes from. The daemon's is built from the item schema
/// and its presentation data, and is the allowlist: it never holds a sensitive
/// field or a hidden kind.
pub trait RegistrySource: Send + Sync + 'static {
    /// The current document. Cheap and non-blocking: a snapshot.
    fn view(&self) -> Value;
}

/// `GET /api/v1/registry`.
pub(crate) async fn registry(State(s): State<ApiState>, req: Request) -> Response {
    if req.method() != Method::GET {
        return crate::routes::gated_unknown(State(s), req).await;
    }
    // the gate first: a signed-out caller learns nothing, not even a 400
    let access = match admit(&s, req.headers()).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    let r = match (&s.registry, req.uri().query()) {
        (_, Some(q)) if !q.is_empty() => reply(
            StatusCode::BAD_REQUEST,
            json!({"error": "bad_query", "message": "this route takes no parameters"}),
        ),
        (None, _) => reply(
            StatusCode::NOT_IMPLEMENTED,
            json!({"error": "not_implemented"}),
        ),
        (Some(src), _) => reply(StatusCode::OK, src.view()),
    };
    crate::gate::with_cookie(r, &access)
}
