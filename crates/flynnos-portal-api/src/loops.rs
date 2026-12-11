//! `GET /api/v1/loops`: checkpoints and open loops per project (Portal stage 6,
//! F-057.2).
//!
//! A signed-in session gets, per project, the latest checkpoint (what was
//! done, decided, what comes next, what is blocked, who wrote it and when) and
//! the project's open loops, oldest first, each with its age and who owes it.
//! A last bucket holds what belongs to no project. Read only: a loop is
//! closed or handed back in chat, never from this page. The route reads a
//! snapshot from a [`LoopsSource`] and accepts no query parameter; without a
//! source it answers 501 after the gate, like the tiles.
//!
//! The body is whatever the source builds (see the daemon's `portal_loops`).

use crate::routes::{ApiState, admit, reply};
use axum::extract::{Request, State};
use axum::response::Response;
use http::{Method, StatusCode};
use serde_json::{Value, json};

/// Where the checkpoints and loops come from. The daemon's reads the store.
pub trait LoopsSource: Send + Sync + 'static {
    /// The current answer. Blocking: it reads the store's read model.
    fn view(&self) -> Value;
}

/// `GET /api/v1/loops`.
pub(crate) async fn loops(State(s): State<ApiState>, req: Request) -> Response {
    if req.method() != Method::GET {
        return crate::routes::gated_unknown(State(s), req).await;
    }
    // the gate first: a signed-out caller learns nothing, not even a 400
    let access = match admit(&s, req.headers()).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    let r = match (&s.loops, req.uri().query()) {
        (_, Some(q)) if !q.is_empty() => reply(
            StatusCode::BAD_REQUEST,
            json!({"error": "bad_query", "message": "this route takes no parameters"}),
        ),
        (None, _) => reply(
            StatusCode::NOT_IMPLEMENTED,
            json!({"error": "not_implemented"}),
        ),
        (Some(src), _) => {
            let src = src.clone();
            tokio::task::spawn_blocking(move || reply(StatusCode::OK, src.view()))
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
