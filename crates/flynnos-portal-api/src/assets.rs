//! `GET /api/v1/assets`: the Assets screen's list (FT-2012).
//!
//! A signed-in session gets every asset with its picture, type, place and
//! state, the places there are, and the words the kind takes (types,
//! lifecycles, place types), so the page keeps no list of its own. Read only
//! and without query parameters: the page filters and sorts what it has.
//! Without a source it answers 501 after the gate.
//!
//! The body is whatever the source builds (see the daemon's `portal_assets`).

use crate::routes::{ApiState, admit, reply};
use axum::extract::{Request, State};
use axum::response::Response;
use http::{Method, StatusCode};
use serde_json::{Value, json};

/// Where the list comes from. The daemon's reads the store.
pub trait AssetsSource: Send + Sync + 'static {
    /// The current answer. Blocking: it reads the store's read model.
    fn view(&self) -> Value;
}

/// `GET /api/v1/assets`.
pub(crate) async fn assets(State(s): State<ApiState>, req: Request) -> Response {
    if req.method() != Method::GET {
        return crate::routes::gated_unknown(State(s), req).await;
    }
    // the gate first: a signed-out caller learns nothing, not even a 400
    let access = match admit(&s, req.headers()).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    let r = match (&s.assets, req.uri().query()) {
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
