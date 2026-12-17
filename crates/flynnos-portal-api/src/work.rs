//! `GET /api/v1/work`: the work overview (Portal stage 6, read only).
//!
//! One answer to "where are we": who is working on what, what waits on the
//! owner, what is blocked and by what, what is ready next, and what is due or
//! overdue, with the project each item belongs to. It is one index over the
//! ledger, not a mirror: the daemon builds it from the same definitions the
//! MCP `brief` uses (`flynnos_mcp::overview`), so there is no second meaning
//! of "ready" or "blocked". The route reads a snapshot from a [`WorkSource`]
//! and writes nothing. No query parameter is accepted. Without a source the
//! route answers 501 after the gate, like the tiles.

use crate::routes::{ApiState, admit, reply};
use axum::extract::{Request, State};
use axum::response::Response;
use http::{Method, StatusCode};
use serde_json::{Value, json};

/// Where the overview comes from. The daemon's reads the item store.
pub trait WorkSource: Send + Sync + 'static {
    /// The current answer. Blocking (a read of the model).
    fn overview(&self) -> Value;
}

/// `GET /api/v1/work`.
pub(crate) async fn work(State(s): State<ApiState>, req: Request) -> Response {
    if req.method() != Method::GET {
        return crate::routes::gated_unknown(State(s), req).await;
    }
    // the gate first: a signed-out caller learns nothing, not even a 400
    let access = match admit(&s, req.headers()).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    let r = match (s.work.clone(), req.uri().query()) {
        (_, Some(q)) if !q.is_empty() => reply(
            StatusCode::BAD_REQUEST,
            json!({"error": "bad_query", "message": "this route takes no parameters"}),
        ),
        (None, _) => reply(
            StatusCode::NOT_IMPLEMENTED,
            json!({"error": "not_implemented"}),
        ),
        (Some(src), _) => {
            tokio::task::spawn_blocking(move || reply(StatusCode::OK, src.overview()))
                .await
                .unwrap_or_else(|_| {
                    reply(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        json!({"error": "internal"}),
                    )
                })
        }
    };
    crate::gate::with_cookie(r, &access)
}
