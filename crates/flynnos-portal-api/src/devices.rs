//! `GET /api/v1/devices`: Flynn's devices (FT-745).
//!
//! A signed-in session gets every listed device (not retired): what it is
//! for, what it runs, whether it answered the last look (`up`: true, false or
//! null when it was not looked at yet), how to reach it, its notes and the
//! newest commands run on it. Read only: nothing here runs or changes
//! anything. The route reads from a [`DeviceSource`] and takes no parameter;
//! without one it answers 501 after the gate. The body is whatever the source
//! builds (see the daemon's `portal_devices`); it never holds a host key, a key
//! path or a command's output.

use crate::routes::{ApiState, admit, reply};
use axum::extract::{Request, State};
use axum::response::Response;
use http::{Method, StatusCode};
use serde_json::{Value, json};

/// Where the devices come from. The daemon's reads the store.
pub trait DeviceSource: Send + Sync + 'static {
    /// The current answer. Blocking: it reads the store, and never asks a device.
    fn view(&self) -> Value;
}

/// `GET /api/v1/devices`.
pub(crate) async fn devices(State(s): State<ApiState>, req: Request) -> Response {
    if req.method() != Method::GET {
        return crate::routes::gated_unknown(State(s), req).await;
    }
    // the gate first: a signed-out caller learns nothing, not even a 400
    let access = match admit(&s, req.headers()).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    let r = match (&s.devices, req.uri().query()) {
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
