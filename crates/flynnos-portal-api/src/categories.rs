//! `GET /api/v1/categories`: every ticket category, hidden ones too (FT-685).
//!
//! The Portal's Categories page, the New ticket form and the Area filter
//! offer categories from this list, so one that holds no ticket is there too.
//! Read only: a change goes through `/api/v1/command`, or, for a top-level
//! category, through the owner step-up ([`crate::owner`]).
//!
//! The route takes no parameters (any is a 400). The data comes from a
//! [`CategorySource`] the daemon supplies (its `portal_categories`); without
//! one the route answers 501 after the gate.

use crate::routes::{ApiState, admit, reply};
use axum::extract::{Request, State};
use axum::response::Response;
use http::{Method, StatusCode};
use serde_json::{Value, json};

/// Where the categories come from. The daemon's reads the store.
pub trait CategorySource: Send + Sync + 'static {
    /// `{unsorted_open, categories: [{id, v, code, label, hidden, open}]}`.
    /// Blocking: it reads the store's read model.
    fn list(&self) -> Value;
}

/// `GET /api/v1/categories`.
pub(crate) async fn list(State(s): State<ApiState>, req: Request) -> Response {
    if req.method() != Method::GET {
        return crate::routes::gated_unknown(State(s), req).await;
    }
    // the gate first: a signed-out caller learns nothing, not even a 400
    let access = match admit(&s, req.headers()).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    let r = match (s.categories.clone(), req.uri().query()) {
        (_, Some(q)) if !q.is_empty() => reply(
            StatusCode::BAD_REQUEST,
            json!({"error": "bad_query", "message": "this route takes no parameters"}),
        ),
        (None, _) => reply(
            StatusCode::NOT_IMPLEMENTED,
            json!({"error": "not_implemented"}),
        ),
        (Some(src), _) => tokio::task::spawn_blocking(move || reply(StatusCode::OK, src.list()))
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
