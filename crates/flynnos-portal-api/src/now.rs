//! `GET /api/v1/now`: the board of who is doing what and what waits (read
//! only).
//!
//! The answer is the board `get @now` gives, built by the daemon from
//! `flynnos_mcp::now` and cut to what a signed-in person may be shown:
//! `{waiting_on_you: {count, frees, rows}, rows, at_ms}`. The route reads it
//! from a [`NowSource`] and writes nothing. No query parameter is accepted.
//! Without a source the route answers 501 after the gate, like the work
//! overview.

use crate::routes::{ApiState, admit, reply};
use axum::extract::{Request, State};
use axum::response::Response;
use http::{Method, StatusCode};
use serde_json::{Value, json};

/// Where the board comes from. The daemon's reads the item store and the
/// session store.
pub trait NowSource: Send + Sync + 'static {
    /// The current answer. Blocking (a read of the model).
    fn board(&self) -> Value;
}

/// `GET /api/v1/now`.
pub(crate) async fn now(State(s): State<ApiState>, req: Request) -> Response {
    if req.method() != Method::GET {
        return crate::routes::gated_unknown(State(s), req).await;
    }
    // the gate first: a signed-out caller learns nothing, not even a 400
    let access = match admit(&s, req.headers()).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    let r = match (s.now.clone(), req.uri().query()) {
        (_, Some(q)) if !q.is_empty() => reply(
            StatusCode::BAD_REQUEST,
            json!({"error": "bad_query", "message": "this route takes no parameters"}),
        ),
        (None, _) => reply(
            StatusCode::NOT_IMPLEMENTED,
            json!({"error": "not_implemented"}),
        ),
        (Some(src), _) => tokio::task::spawn_blocking(move || reply(StatusCode::OK, src.board()))
            .await
            .unwrap_or_else(|_| {
                reply(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    json!({"error": "internal"}),
                )
            }),
    };
    crate::gate::with_cookie(r, &access)
}
