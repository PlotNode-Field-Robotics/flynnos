//! `GET /api/v1/tiles`: the Home tiles (Portal stage 3).
//!
//! A signed-in session gets the latest allowlisted Home Assistant values the
//! daemon holds, with their freshness and the label that they are outside
//! data. The route reads a snapshot from a [`TileSource`] and does no network
//! work of its own; the browser asks every few seconds while Home is on
//! screen. Nothing here writes, and no query parameter is accepted.
//!
//! The body is whatever the source builds (see `flynnos-ha-read`, `Tiles::view`):
//! `{configured, source, provenance, link, now_ms, heard_ms, tiles: [...]}`.
//! Without a source the route answers 501 after the gate, like the index.

use crate::routes::{ApiState, admit, reply};
use axum::extract::{Request, State};
use axum::response::Response;
use http::{Method, StatusCode};
use serde_json::{Value, json};

/// Where the tiles come from. The daemon's is the Home Assistant reader.
pub trait TileSource: Send + Sync + 'static {
    /// The current answer. Cheap and non-blocking: a snapshot.
    fn view(&self) -> Value;
}

/// `GET /api/v1/tiles`.
pub(crate) async fn tiles(State(s): State<ApiState>, req: Request) -> Response {
    if req.method() != Method::GET {
        return crate::routes::gated_unknown(State(s), req).await;
    }
    // the gate first: a signed-out caller learns nothing, not even a 400
    let access = match admit(&s, req.headers()).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    let r = match (&s.tiles, req.uri().query()) {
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
