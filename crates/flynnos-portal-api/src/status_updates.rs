//! `GET /api/v1/status-updates`: the status updates, newest first (FT-677).
//!
//! A status update is a short dated note of what was done since the last one
//! (record kind `status_update`, `SU-n`). Unlike the raw change sets next door
//! ([`crate::changes`]) the list is not limited to the last day: the whole log
//! is there, a page at a time. Query (both optional): `limit` (1 to
//! [`MAX_LIMIT`], default [`DEFAULT_LIMIT`]) and `before` (`SU-12`: only the
//! ones written before it; the answer's `next` is what to send). Anything
//! else, a repeated name or a bad value is a 400.
//!
//! Read only: one is written over the MCP. The data comes from a
//! [`StatusSource`] the daemon supplies (its `portal_status`); without one the
//! route answers 501 after the gate.

use crate::routes::{ApiState, admit, reply};
use axum::extract::{Request, State};
use axum::response::Response;
use http::{Method, StatusCode};
use serde_json::{Value, json};

/// Rows in a page when the caller names no limit.
pub const DEFAULT_LIMIT: usize = 10;
/// The most rows in a page.
pub const MAX_LIMIT: usize = 50;

/// What the route asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusQuery {
    pub limit: usize,
    /// Only updates with a lower number than this one's.
    pub before: Option<u64>,
}

/// Where the status updates come from. Blocking.
pub trait StatusSource: Send + Sync + 'static {
    /// One page: `{now_ms, total, updates: [...], next}`.
    fn list(&self, q: &StatusQuery) -> Value;
}

fn parse_query(q: Option<&str>) -> Result<StatusQuery, String> {
    let (mut limit, mut before) = (None, None);
    let number = |s: &str| {
        (!s.is_empty() && s.len() <= 12 && s.bytes().all(|b| b.is_ascii_digit()))
            .then(|| s.parse::<u64>().ok())
            .flatten()
            .filter(|n| *n > 0)
    };
    for pair in q.unwrap_or("").split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        let (slot, n) = match k {
            "limit" => (
                &mut limit,
                number(v)
                    .filter(|n| *n <= MAX_LIMIT as u64)
                    .ok_or_else(|| format!("limit is 1 to {MAX_LIMIT}"))?,
            ),
            "before" => (
                &mut before,
                v.strip_prefix("SU-")
                    .and_then(number)
                    .ok_or("before is a status update id like SU-12")?,
            ),
            _ => return Err("the parameters are limit and before".into()),
        };
        if slot.replace(n).is_some() {
            return Err(format!("{k} is given twice"));
        }
    }
    Ok(StatusQuery {
        limit: limit.map_or(DEFAULT_LIMIT, |n| n as usize),
        before,
    })
}

/// `GET /api/v1/status-updates`.
pub(crate) async fn list(State(s): State<ApiState>, req: Request) -> Response {
    if req.method() != Method::GET {
        return crate::routes::gated_unknown(State(s), req).await;
    }
    // the gate first: a signed-out caller learns nothing, not even a 400
    let access = match admit(&s, req.headers()).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    let r = match (s.status_updates.clone(), parse_query(req.uri().query())) {
        (None, _) => reply(
            StatusCode::NOT_IMPLEMENTED,
            json!({"error": "not_implemented"}),
        ),
        (_, Err(m)) => reply(
            StatusCode::BAD_REQUEST,
            json!({"error": "bad_query", "message": m}),
        ),
        (Some(src), Ok(q)) => {
            tokio::task::spawn_blocking(move || reply(StatusCode::OK, src.list(&q)))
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
