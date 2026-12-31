//! `GET /api/v1/said`: "Said today" (FT-1913, design 5.4).
//!
//! The answers agents recorded today as what the person said, newest first,
//! for them to say yes or wrong. Read only: the yes and the wrong are the
//! `confirm_said` and `dispute_said` ops on the ordinary command route, so a
//! signed-in session is enough (one tap, no passkey prompt), the ledger
//! records the person, and a resent key writes nothing twice.
//!
//! The body is whatever the source builds (see the daemon's `portal_said`).

use crate::routes::{ApiState, admit, reply};
use axum::extract::{Request, State};
use axum::response::Response;
use http::{Method, StatusCode};
use serde_json::{Value, json};

/// Where the day's answers come from. The daemon's reads the store.
pub trait SaidSource: Send + Sync + 'static {
    /// Today's answer. Blocking: it reads the store's read model.
    fn today(&self) -> Value;
}

/// `GET /api/v1/said`.
pub(crate) async fn said(State(s): State<ApiState>, req: Request) -> Response {
    if req.method() != Method::GET {
        return crate::routes::gated_unknown(State(s), req).await;
    }
    // the gate first: a signed-out caller learns nothing, not even a 400
    let access = match admit(&s, req.headers()).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    let r = match (&s.said, req.uri().query()) {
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
            tokio::task::spawn_blocking(move || reply(StatusCode::OK, src.today()))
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
