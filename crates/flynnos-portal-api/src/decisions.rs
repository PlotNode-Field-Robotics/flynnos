//! The decision register (Portal stage 6, server side): two read-only,
//! session-gated routes.
//!
//! * `GET /api/v1/decisions`: the list. Query (all optional): `q` (words to
//!   look for, percent-encoded, at most [`MAX_Q_CHARS`] characters) and
//!   `status` (one of [`STATUSES`]). Anything else, a repeated name or a bad
//!   value is a 400.
//! * `GET /api/v1/decisions/{id}`: one decision, `F-<n>` (a decision) or
//!   `D-<n>` (a legacy, append-only one). No query. A bad id is a 400; an id
//!   the store has no decision for (or that is not a decision at all) is 404.
//!
//! Nothing here writes. Decisions are made in chat (F-057.1); the Portal only
//! shows them. The data comes from a [`DecisionSource`] the daemon supplies;
//! this crate has no ledger. The source keeps the rules of the register
//! (RL-18, RL-19, RL-20): the owner's exact words are sent as they are, apart
//! from the reading and with their label; a suggestion is never sent as a
//! decision; a superseded decision is listed, marked and linked to what
//! replaced it. Sensitive fields and person records never leave the daemon.
//!
//! Without a source both routes answer 501 after the gate, like the index.

use crate::routes::{ApiState, admit, reply};
use axum::extract::{Path, Request, State};
use axum::response::Response;
use http::{Method, StatusCode};
use serde_json::{Value, json};
use std::sync::Arc;

/// The longest search text, in characters.
pub const MAX_Q_CHARS: usize = 100;
/// The status filters the list takes: the decision statuses, `recorded` (a
/// legacy decision has no status of its own) and `superseded` (worked out
/// from the links, not stored).
pub const STATUSES: [&str; 7] = [
    "proposed",
    "discussing",
    "decided",
    "rejected",
    "withdrawn",
    "recorded",
    "superseded",
];

/// What the list route asks for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DecisionQuery {
    /// Every word must appear (any case) somewhere in the decision.
    pub q: Option<String>,
    /// One of [`STATUSES`].
    pub status: Option<String>,
}

/// Where the register's data comes from. Blocking.
pub trait DecisionSource: Send + Sync + 'static {
    /// The list as JSON (see the daemon's `portal_decisions` for the shape).
    fn list(&self, q: &DecisionQuery) -> Value;
    /// One decision as JSON, or `None` when there is none by that id.
    fn detail(&self, id: &str) -> Option<Value>;
}

fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Percent-decode a query value (`+` is a space). `None` when the escapes are
/// broken or the bytes are not UTF-8.
pub(crate) fn decode(v: &str) -> Option<String> {
    let b = v.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' => {
                let h = hex(*b.get(i + 1)?)?;
                let l = hex(*b.get(i + 2)?)?;
                out.push(h * 16 + l);
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

fn parse_query(q: Option<&str>) -> Result<DecisionQuery, String> {
    let mut out = DecisionQuery::default();
    let mut seen_q = false;
    for pair in q.unwrap_or("").split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        let v = decode(v).ok_or_else(|| format!("{k} is not valid text"))?;
        match k {
            "q" => {
                if seen_q {
                    return Err("q is given twice".into());
                }
                seen_q = true;
                let t = v.trim();
                if t.chars().count() > MAX_Q_CHARS {
                    return Err(format!("q is at most {MAX_Q_CHARS} characters"));
                }
                if t.chars().any(char::is_control) {
                    return Err("q has no control characters".into());
                }
                if !t.is_empty() {
                    out.q = Some(t.to_string());
                }
            }
            "status" => {
                if out.status.is_some() {
                    return Err("status is given twice".into());
                }
                if !STATUSES.contains(&v.as_str()) {
                    return Err(format!("status is one of {}", STATUSES.join(", ")));
                }
                out.status = Some(v);
            }
            _ => return Err(format!("unknown parameter {k}")),
        }
    }
    Ok(out)
}

/// `F-12` or `D-090`: a letter, a dash, one to six digits.
fn id_ok(id: &str) -> bool {
    let Some((p, n)) = id.split_once('-') else {
        return false;
    };
    (p == "F" || p == "D") && (1..=6).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit())
}

fn bad(code: &str, message: impl Into<String>) -> Response {
    reply(
        StatusCode::BAD_REQUEST,
        json!({"error": code, "message": message.into()}),
    )
}

async fn blocking(f: impl FnOnce() -> Response + Send + 'static) -> Response {
    tokio::task::spawn_blocking(f).await.unwrap_or_else(|_| {
        reply(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({"error": "internal"}),
        )
    })
}

/// The gate, then the source. `Err` is the response to send as it is.
async fn gated(
    s: &ApiState,
    headers: &http::HeaderMap,
) -> Result<(crate::gate::Access, Arc<dyn DecisionSource>), Response> {
    let access = admit(s, headers).await?;
    match s.decisions.clone() {
        Some(d) => Ok((access, d)),
        None => Err(crate::gate::with_cookie(
            reply(
                StatusCode::NOT_IMPLEMENTED,
                json!({"error": "not_implemented"}),
            ),
            &access,
        )),
    }
}

/// `GET /api/v1/decisions`.
pub(crate) async fn list(State(s): State<ApiState>, req: Request) -> Response {
    if req.method() != Method::GET {
        return crate::routes::gated_unknown(State(s), req).await;
    }
    // the gate first: a signed-out caller learns nothing, not even a 400
    let (access, src) = match gated(&s, req.headers()).await {
        Ok(x) => x,
        Err(r) => return r,
    };
    let r = match parse_query(req.uri().query()) {
        Err(m) => bad("bad_query", m),
        Ok(q) => blocking(move || reply(StatusCode::OK, src.list(&q))).await,
    };
    crate::gate::with_cookie(r, &access)
}

/// `GET /api/v1/decisions/{id}`.
pub(crate) async fn detail(
    State(s): State<ApiState>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    if req.method() != Method::GET {
        return crate::routes::gated_unknown(State(s), req).await;
    }
    let (access, src) = match gated(&s, req.headers()).await {
        Ok(x) => x,
        Err(r) => return r,
    };
    let r = if req.uri().query().is_some_and(|q| !q.is_empty()) {
        bad("bad_query", "this route takes no parameters")
    } else if !id_ok(&id) {
        bad("bad_id", "a decision id looks like F-58 or D-90")
    } else {
        blocking(move || match src.detail(&id) {
            Some(v) => reply(StatusCode::OK, v),
            None => reply(StatusCode::NOT_FOUND, json!({"error": "not_found"})),
        })
        .await
    };
    crate::gate::with_cookie(r, &access)
}

#[cfg(test)]
pub(crate) mod fixed {
    use super::*;
    use std::sync::Mutex;

    /// A source with fixed answers that remembers what it was asked.
    #[derive(Default)]
    pub struct FixedDecisions {
        pub asked: Mutex<Vec<DecisionQuery>>,
        pub details: Vec<(String, Value)>,
        pub list: Value,
    }

    impl DecisionSource for FixedDecisions {
        fn list(&self, q: &DecisionQuery) -> Value {
            self.asked.lock().unwrap().push(q.clone());
            self.list.clone()
        }
        fn detail(&self, id: &str) -> Option<Value> {
            self.details
                .iter()
                .find(|(i, _)| i == id)
                .map(|(_, v)| v.clone())
        }
    }
}
