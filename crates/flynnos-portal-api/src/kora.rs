//! Kora's Portal routes (FT-793): device health, incidents, "What Kora
//! would have done", and the warn-mode scorecard.
//!
//! * `GET /api/v1/kora/page`: what is wrong now (only what may go to the
//!   phone) and the phone alerts that went.
//! * `POST /api/v1/kora/alert` with `{"id","worth"}`: the signed-in person's
//!   mark on one alert (`true`, `false`, or `null` to take it back).
//! * `GET /api/v1/kora/health`: each Tentacle's state and the keys waiting.
//! * `GET /api/v1/kora/incidents?open=1&ns=real&limit=50`
//! * `GET /api/v1/kora/would-haves?ns=real&device=DV-13&day=2026-12-15&playbook=oom_kill&unscored=1&limit=100`
//! * `GET /api/v1/kora/for-you`: the rows chosen for the owner to mark.
//! * `GET /api/v1/kora/scorecard?ns=real&days=14` (`ns=lab`: the Proving
//!   Ground results)
//! * `GET /api/v1/kora/grants`: watcher grants (FT-821), waiting ones first,
//!   each with its watcher, named subjects, scopes and whole fingerprint.
//!   Read only: a grant is accepted at the box (`owner kora grant accept`).
//! * `GET /api/v1/kora/unexplained` (FT-1360): per device, the error lines no
//!   playbook explains (count, first and last seen, a sample, what a full
//!   table dropped); Critical first. They are not incidents.
//! * `POST /api/v1/kora/snooze` with `{"incident","hours"}`: stop phone
//!   notices about an incident's problem for `hours` (0: tell me again;
//!   absent: until it clears). Nothing on any device changes.
//! * `POST /api/v1/kora/score` with `{"ns","target","verdict","note","occurrence"}`:
//!   `occurrence` is the one the page showed (a row's `occurrence`, 0 when it
//!   has none, or one of its `earlier_scores`; FT-1402); without it, a row
//!   that came back and is not scored since is refused ("this came back,
//!   reload"). It marks a would-have `agreed`, `wrong` or `noise`, or an incident or
//!   would-have `missed`. A mark made here is Flynn's (the signed-in person);
//!   an agent scores through the MCP (`kora_score`, `kora_miss`, FT-1363),
//!   its marks show apart (`score.who`) and Flynn's mark on a row wins.
//!   With `"undo": true` (and no verdict) it takes back Flynn's newest mark
//!   of that occurrence.
//!
//! Same gate as every other `/api/v1` route (a signed-in person; an agent
//! token is refused), `no-store`, parameters checked by shape before the
//! source sees them. Everything Kora shows came from device logs: outside
//! data, labelled so by the source. Without a source every route is 501
//! after the gate. This crate has no Kora: the daemon supplies a
//! [`KoraSource`].

use crate::routes::{ApiState, admit, reply};
use axum::extract::{Request, State};
use axum::response::Response;
use http::{Method, StatusCode};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// The largest score body.
const MAX_BODY: usize = 4096;

/// Where Kora's views come from. Blocking: the source takes a lock.
pub trait KoraSource: Send + Sync + 'static {
    /// One read view (`health`, `incidents`, `would-haves`, `scorecard`,
    /// `grants`)
    /// with its checked parameters. `None` when there is no such view.
    fn view(&self, what: &str, params: &BTreeMap<String, String>) -> Option<Value>;
    /// Record one mark as Flynn (this route is for a signed-in person);
    /// `by` names the session. An error is a short reason for a 400.
    fn score(
        &self,
        ns: &str,
        target: &str,
        verdict: &str,
        note: &str,
        by: &str,
        occurrence: Option<i64>,
    ) -> Result<Value, String>;
    /// Take back Flynn's newest mark of a row (the same door as `score`).
    fn unscore(
        &self,
        _ns: &str,
        _target: &str,
        _by: &str,
        _occurrence: Option<i64>,
    ) -> Result<Value, String> {
        Err("there is nothing to undo here".into())
    }
    /// Stop (or with 0 hours, resume) phone notices about an incident's
    /// problem.
    fn snooze(&self, _incident: &str, _hours: Option<u32>) -> Result<Value, String> {
        Err("there are no phone notices here".into())
    }
    /// Flynn's mark on one phone alert (`None` takes it back).
    fn mark_alert(&self, _id: &str, _worth: Option<bool>) -> Result<Value, String> {
        Err("there are no phone notices here".into())
    }
}

const VIEWS: [&str; 8] = [
    "page",
    "for-you",
    "health",
    "incidents",
    "would-haves",
    "scorecard",
    "grants",
    "unexplained",
];
const PARAMS: [&str; 8] = [
    "ns", "open", "limit", "device", "day", "playbook", "unscored", "days",
];

/// A parameter value: short, and letters, digits, `-`, `_`, `.`, `/` only.
fn value_ok(v: &str) -> bool {
    (1..=64).contains(&v.len())
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'/'))
}

/// The query string as checked parameters, or why not.
pub(crate) fn params(q: Option<&str>) -> Result<BTreeMap<String, String>, String> {
    let mut out = BTreeMap::new();
    for pair in q.unwrap_or("").split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, "1"));
        if !PARAMS.contains(&k) {
            return Err(format!("unknown parameter {k:.20}"));
        }
        if !value_ok(v) {
            return Err(format!("bad value for {k}"));
        }
        if out.insert(k.to_string(), v.to_string()).is_some() {
            return Err(format!("{k} given twice"));
        }
    }
    if let Some(ns) = out.get("ns")
        && ns != "real"
        && ns != "lab"
    {
        return Err("ns is real or lab".into());
    }
    for k in ["limit", "days"] {
        if let Some(v) = out.get(k)
            && v.parse::<u32>().is_err()
        {
            return Err(format!("{k} is a number"));
        }
    }
    Ok(out)
}

fn not_impl() -> Response {
    reply(
        StatusCode::NOT_IMPLEMENTED,
        json!({"error": "not_implemented"}),
    )
}

fn internal() -> Response {
    reply(
        StatusCode::INTERNAL_SERVER_ERROR,
        json!({"error": "internal"}),
    )
}

/// `GET /api/v1/kora/{view}`.
pub(crate) async fn view(State(s): State<ApiState>, req: Request) -> Response {
    if req.method() != Method::GET {
        return crate::routes::gated_unknown(State(s), req).await;
    }
    let access = match admit(&s, req.headers()).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    let what = req
        .uri()
        .path()
        .strip_prefix("/api/v1/kora/")
        .unwrap_or("")
        .to_string();
    let r = match (s.kora.clone(), params(req.uri().query())) {
        (None, _) => not_impl(),
        (_, Err(e)) => reply(
            StatusCode::BAD_REQUEST,
            json!({"error": "bad_query", "message": e}),
        ),
        (Some(_), Ok(_)) if !VIEWS.contains(&what.as_str()) => {
            reply(StatusCode::NOT_FOUND, json!({"error": "not_found"}))
        }
        (Some(src), Ok(p)) => tokio::task::spawn_blocking(move || match src.view(&what, &p) {
            Some(v) => reply(StatusCode::OK, v),
            None => reply(StatusCode::NOT_FOUND, json!({"error": "not_found"})),
        })
        .await
        .unwrap_or_else(|_| internal()),
    };
    crate::gate::with_cookie(r, &access)
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ScoreBody {
    #[serde(default)]
    ns: Option<String>,
    target: String,
    #[serde(default)]
    verdict: String,
    #[serde(default)]
    undo: bool,
    #[serde(default)]
    note: String,
    #[serde(default)]
    occurrence: Option<i64>,
}

/// `POST /api/v1/kora/score`.
pub(crate) async fn score(State(s): State<ApiState>, req: Request) -> Response {
    if req.method() != Method::POST {
        return crate::routes::gated_unknown(State(s), req).await;
    }
    // the page rules (origin check) ran in the guard layer; the gate is
    // next, before any of the body is read
    let access = match admit(&s, req.headers()).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    let Some(src) = s.kora.clone() else {
        return crate::gate::with_cookie(not_impl(), &access);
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
    let bad = |m: String| {
        reply(
            StatusCode::BAD_REQUEST,
            json!({"error": "bad_request", "message": m}),
        )
    };
    let r = match serde_json::from_slice::<ScoreBody>(&body) {
        Err(e) => bad(format!("not a score: {e}")),
        Ok(b) => {
            let ns = b.ns.unwrap_or_else(|| "real".into());
            if ns != "real" && ns != "lab" {
                bad("ns is real or lab".into())
            } else if !value_ok(&b.target) {
                bad("target is a would-have or incident id".into())
            } else if b.undo != b.verdict.is_empty() {
                bad("send a verdict, or undo alone".into())
            } else {
                // the writer comes from the session alone: a signed-in
                // Portal person (the body cannot name one)
                tokio::task::spawn_blocking(move || {
                    let by = "flynn (portal)";
                    let done = if b.undo {
                        src.unscore(&ns, &b.target, by, b.occurrence)
                    } else {
                        src.score(&ns, &b.target, &b.verdict, &b.note, by, b.occurrence)
                    };
                    match done {
                        Ok(v) => reply(StatusCode::OK, v),
                        Err(e) => reply(
                            StatusCode::BAD_REQUEST,
                            json!({"error": "refused", "message": e}),
                        ),
                    }
                })
                .await
                .unwrap_or_else(|_| internal())
            }
        }
    };
    crate::gate::with_cookie(r, &access)
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SnoozeBody {
    incident: String,
    #[serde(default)]
    hours: Option<u32>,
}

/// `POST /api/v1/kora/snooze`.
pub(crate) async fn snooze(State(s): State<ApiState>, req: Request) -> Response {
    if req.method() != Method::POST {
        return crate::routes::gated_unknown(State(s), req).await;
    }
    let access = match admit(&s, req.headers()).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    let Some(src) = s.kora.clone() else {
        return crate::gate::with_cookie(not_impl(), &access);
    };
    let bad = |m: String| {
        reply(
            StatusCode::BAD_REQUEST,
            json!({"error": "bad_request", "message": m}),
        )
    };
    let body = axum::body::to_bytes(req.into_body(), MAX_BODY).await;
    let r = match body.map(|b| serde_json::from_slice::<SnoozeBody>(&b)) {
        Err(_) => bad("the body is too large".into()),
        Ok(Err(e)) => bad(format!("not a snooze: {e}")),
        Ok(Ok(b)) if !value_ok(&b.incident) => bad("incident is an incident id".into()),
        Ok(Ok(b)) => tokio::task::spawn_blocking(move || match src.snooze(&b.incident, b.hours) {
            Ok(v) => reply(StatusCode::OK, v),
            Err(e) => bad(e),
        })
        .await
        .unwrap_or_else(|_| internal()),
    };
    crate::gate::with_cookie(r, &access)
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct AlertBody {
    id: String,
    /// Must be said: `null` takes the mark back.
    worth: serde_json::Value,
}

/// `POST /api/v1/kora/alert`.
pub(crate) async fn alert(State(s): State<ApiState>, req: Request) -> Response {
    if req.method() != Method::POST {
        return crate::routes::gated_unknown(State(s), req).await;
    }
    let access = match admit(&s, req.headers()).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    let Some(src) = s.kora.clone() else {
        return crate::gate::with_cookie(not_impl(), &access);
    };
    let bad = |m: String| {
        reply(
            StatusCode::BAD_REQUEST,
            json!({"error": "bad_request", "message": m}),
        )
    };
    let body = axum::body::to_bytes(req.into_body(), MAX_BODY).await;
    let r = match body.map(|b| serde_json::from_slice::<AlertBody>(&b)) {
        Err(_) => bad("the body is too large".into()),
        Ok(Err(e)) => bad(format!("not a mark: {e}")),
        Ok(Ok(b)) if !value_ok(&b.id) => bad("id is an alert id".into()),
        Ok(Ok(b)) if !(b.worth.is_boolean() || b.worth.is_null()) => {
            bad("worth is true, false or null".into())
        }
        Ok(Ok(b)) => {
            tokio::task::spawn_blocking(move || match src.mark_alert(&b.id, b.worth.as_bool()) {
                Ok(v) => reply(StatusCode::OK, v),
                Err(e) => bad(e),
            })
            .await
            .unwrap_or_else(|_| internal())
        }
    };
    crate::gate::with_cookie(r, &access)
}
