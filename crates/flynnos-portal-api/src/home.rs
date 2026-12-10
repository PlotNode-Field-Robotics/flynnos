//! Home (Portal stage 3, server side): three session-gated routes.
//!
//! * `GET /api/v1/home/digest`: what changed since the person last looked
//!   (F-057.1), grouped by workstream, as outcomes and not tool calls.
//!   Query (all optional): `since` (a ledger position from an earlier answer,
//!   to look back from there; digits) or `hours` (look back this many hours,
//!   1 to [`MAX_HOURS`]). Without either, the answer counts from the one
//!   "caught up" mark the owner keeps across devices. With no mark and no
//!   look-back it lists no changes (it never invents activity, F-054).
//! * `POST /api/v1/home/caught-up`: body `{"head": N}`, the `head` of the
//!   digest the person was looking at. Moves the one mark there (a TRON
//!   setting, so it is recorded with who and when and kept by backups). A position
//!   ahead of the ledger (a stale tab after a restore) is refused with 409.
//! * `GET /api/v1/home/health`: the health strip: the ARCADE machine's own
//!   readings, this daemon's build, and the reachability of every device the
//!   daemon watches. Only real readings; a value nobody collected is `null`.
//!
//! The data comes from a [`HomeSource`] the daemon supplies; this crate has no
//! ledger. Without one the routes answer 501 after the gate.

use crate::routes::{ApiState, admit, reply};
use axum::extract::{Request, State};
use axum::response::Response;
use flynnos_auth::portal_session::{Principal, Stamp};
use http::{HeaderMap, Method, StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

/// The longest look-back, in hours (30 days).
pub const MAX_HOURS: u32 = 24 * 30;
/// The largest caught-up body.
const MAX_BODY: usize = 1024;

/// What the digest route asks for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DigestQuery {
    /// Look back from this ledger position (as in an earlier `head`).
    pub since: Option<u64>,
    /// Look back this many hours.
    pub hours: Option<u32>,
}

/// Why a caught-up mark was not taken.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CaughtUpError {
    /// The position is ahead of the ledger (a stale tab after a restore).
    Ahead,
    /// The mark could not be saved.
    Failed(String),
}

/// Where Home's data comes from. Blocking.
pub trait HomeSource: Send + Sync + 'static {
    /// The digest as JSON (see the daemon's `portal_home` for the shape).
    fn digest(&self, q: &DigestQuery) -> Value;
    /// Move the owner's one "caught up" mark to `head`, as the signed-in
    /// person `who` (the writer comes from the session alone); the new state.
    fn caught_up(&self, who: &Stamp, head: u64) -> Result<Value, CaughtUpError>;
    /// The health strip as JSON.
    fn health(&self) -> Value;
}

fn digits(v: &str) -> Option<u64> {
    if v.is_empty() || v.len() > 20 || !v.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    v.parse().ok()
}

fn parse_query(q: Option<&str>) -> Result<DigestQuery, String> {
    let mut out = DigestQuery::default();
    for pair in q.unwrap_or("").split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        let n = digits(v).ok_or_else(|| format!("{k} must be digits"))?;
        match k {
            "since" => out.since = Some(n),
            "hours" => {
                if n == 0 || n > u64::from(MAX_HOURS) {
                    return Err(format!("hours is 1 to {MAX_HOURS}"));
                }
                out.hours = Some(n as u32);
            }
            _ => return Err(format!("unknown parameter {k}")),
        }
    }
    if out.since.is_some() && out.hours.is_some() {
        return Err("give since or hours, not both".into());
    }
    Ok(out)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CaughtUpBody {
    head: u64,
}

fn bad(message: impl Into<String>) -> Response {
    reply(
        StatusCode::BAD_REQUEST,
        json!({"error": "bad_request", "message": message.into()}),
    )
}

/// The gate, then the source. `Err` is the response to send as it is.
async fn gated(
    s: &ApiState,
    headers: &HeaderMap,
) -> Result<(crate::gate::Access, Arc<dyn HomeSource>), Response> {
    let access = admit(s, headers).await?;
    match s.home.clone() {
        Some(h) => Ok((access, h)),
        None => Err(crate::gate::with_cookie(
            reply(
                StatusCode::NOT_IMPLEMENTED,
                json!({"error": "not_implemented"}),
            ),
            &access,
        )),
    }
}

async fn blocking(f: impl FnOnce() -> Response + Send + 'static) -> Response {
    tokio::task::spawn_blocking(f).await.unwrap_or_else(|_| {
        reply(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({"error": "internal"}),
        )
    })
}

/// `GET /api/v1/home/digest`.
pub(crate) async fn digest(State(s): State<ApiState>, req: Request) -> Response {
    if req.method() != Method::GET {
        return crate::routes::gated_unknown(State(s), req).await;
    }
    let (access, home) = match gated(&s, req.headers()).await {
        Ok(x) => x,
        Err(r) => return r,
    };
    let r = match parse_query(req.uri().query()) {
        Err(m) => bad(m),
        Ok(q) => blocking(move || reply(StatusCode::OK, home.digest(&q))).await,
    };
    crate::gate::with_cookie(r, &access)
}

/// `GET /api/v1/home/health`.
pub(crate) async fn health(State(s): State<ApiState>, req: Request) -> Response {
    if req.method() != Method::GET {
        return crate::routes::gated_unknown(State(s), req).await;
    }
    let (access, home) = match gated(&s, req.headers()).await {
        Ok(x) => x,
        Err(r) => return r,
    };
    let r = blocking(move || reply(StatusCode::OK, home.health())).await;
    crate::gate::with_cookie(r, &access)
}

/// `POST /api/v1/home/caught-up`.
pub(crate) async fn caught_up(State(s): State<ApiState>, req: Request) -> Response {
    if req.method() != Method::POST {
        return crate::routes::gated_unknown(State(s), req).await;
    }
    // the page rules (origin check) ran in the guard layer; the gate is next,
    // before any of the body is read
    let (access, home) = match gated(&s, req.headers()).await {
        Ok(x) => x,
        Err(r) => return r,
    };
    let body = match axum::body::to_bytes(req.into_body(), MAX_BODY).await {
        Ok(b) => b,
        Err(_) => {
            return crate::gate::with_cookie(
                reply(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    json!({"error": "too_large", "max_bytes": MAX_BODY}),
                ),
                &access,
            );
        }
    };
    let r = match serde_json::from_slice::<CaughtUpBody>(&body) {
        Err(e) => bad(format!("not a caught-up body: {e}")),
        Ok(b) => {
            let stamp = Stamp::new(Principal::Portal(access.principal.clone()), None);
            blocking(move || match home.caught_up(&stamp, b.head) {
                Ok(v) => reply(StatusCode::OK, v),
                Err(CaughtUpError::Ahead) => reply(
                    StatusCode::CONFLICT,
                    json!({"error": "ahead_of_ledger",
                           "message": "that position is ahead of the ledger; reload and look again"}),
                ),
                Err(CaughtUpError::Failed(_)) => reply(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    json!({"error": "not_saved"}),
                ),
            })
            .await
        }
    };
    crate::gate::with_cookie(r, &access)
}

#[cfg(test)]
pub(crate) mod fixed {
    use super::*;
    use std::sync::Mutex;

    /// A source with fixed answers that remembers what it was asked.
    #[derive(Default)]
    pub struct FixedHome {
        pub asked: Mutex<Vec<DigestQuery>>,
        pub marks: Mutex<Vec<u64>>,
        pub head: u64,
    }

    impl HomeSource for FixedHome {
        fn digest(&self, q: &DigestQuery) -> Value {
            self.asked.lock().unwrap().push(*q);
            json!({"head": self.head, "since": null, "groups": []})
        }
        fn caught_up(&self, _who: &Stamp, head: u64) -> Result<Value, CaughtUpError> {
            if head > self.head {
                return Err(CaughtUpError::Ahead);
            }
            self.marks.lock().unwrap().push(head);
            Ok(json!({"ok": true, "since": head}))
        }
        fn health(&self) -> Value {
            json!({"arcade": null, "devices": {"targets": []}})
        }
    }
}
