//! `GET /api/v1/smart` and `GET /api/v1/smart/{id}`: the smart filters of the
//! Views screen (Portal stage 5).
//!
//! A smart filter is a named question over the whole store ("Blocked on me",
//! "Due this week"), built only from the filters `find` already has. The
//! list route names them; the id route runs one and answers with index rows
//! (the same allowlisted shape as `/api/v1/index`), so a row can show no more
//! than the index holds.
//!
//! Same gate as every other `/api/v1` route (a signed-in person; an agent
//! token is refused), read only, `no-store`. A bad id is 400 after the gate,
//! an id that names no filter is 404, and a query string is refused. The data
//! comes from a [`SmartSource`] the daemon supplies; this crate has no ledger.
//! Without a source both routes answer 501 after the gate.

use crate::routes::{ApiState, admit, reply};
use axum::extract::{Request, State};
use axum::response::Response;
use http::{Method, StatusCode};
use serde_json::{Value, json};

/// Where the smart filters come from. Blocking: a run reads the store.
pub trait SmartSource: Send + Sync + 'static {
    /// The filters on offer: `{"filters": [{"id", "label"}]}`.
    fn list(&self) -> Value;
    /// Run one filter: its label and index rows. `None` when there is no
    /// such filter.
    fn run(&self, id: &str) -> Option<Value>;
}

/// Lower-case letters, digits and dashes, one to forty.
pub(crate) fn id_shape_ok(id: &str) -> bool {
    (1..=40).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Both routes.
pub(crate) async fn smart(State(s): State<ApiState>, req: Request) -> Response {
    if req.method() != Method::GET {
        return crate::routes::gated_unknown(State(s), req).await;
    }
    // the gate first: a signed-out caller learns nothing, not even a 400
    let access = match admit(&s, req.headers()).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    let Some(source) = s.smart.clone() else {
        return crate::gate::with_cookie(
            reply(
                StatusCode::NOT_IMPLEMENTED,
                json!({"error": "not_implemented"}),
            ),
            &access,
        );
    };
    let id = req
        .uri()
        .path()
        .strip_prefix("/api/v1/smart")
        .unwrap_or("")
        .trim_start_matches('/')
        .to_string();
    let r = if req.uri().query().is_some_and(|q| !q.is_empty()) {
        reply(
            StatusCode::BAD_REQUEST,
            json!({"error": "bad_query", "message": "these routes take no parameters"}),
        )
    } else if id.is_empty() {
        tokio::task::spawn_blocking(move || reply(StatusCode::OK, source.list()))
            .await
            .unwrap_or_else(|_| internal())
    } else if !id_shape_ok(&id) {
        reply(
            StatusCode::BAD_REQUEST,
            json!({"error": "bad_id", "message": "a smart filter id looks like due-this-week"}),
        )
    } else {
        tokio::task::spawn_blocking(move || match source.run(&id) {
            Some(v) => reply(StatusCode::OK, v),
            None => reply(StatusCode::NOT_FOUND, json!({"error": "not_found"})),
        })
        .await
        .unwrap_or_else(|_| internal())
    };
    crate::gate::with_cookie(r, &access)
}

fn internal() -> Response {
    reply(
        StatusCode::INTERNAL_SERVER_ERROR,
        json!({"error": "internal"}),
    )
}
