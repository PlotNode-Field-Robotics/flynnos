//! Showing an asset's hidden values to Flynn (FT-2012): a fresh passkey check,
//! then the serial, plate and VIN of exactly the assets and versions named.
//!
//! | route | body | what |
//! |---|---|---|
//! | `POST /api/v1/owner/reveal/begin` | `{assets:[{id, version}]}` | bind a passkey challenge to this session and this set; return the WebAuthn request options |
//! | `POST /api/v1/owner/reveal/finish` | `{assets, assertion}` | check the answer against that same set, then read the values |
//!
//! Nothing is written. The values travel only in the finish reply (`no-store`),
//! never in a URL. An asset that changed since the version named comes back
//! with `changed` and no values. The action bound to the challenge is a digest
//! of the session and the sorted set, so an answer for one set reads no other,
//! and it is single use and short-lived like every step-up.

use crate::auth_routes::{AssertionBody, addr_key, bad, bytes, fail, read_json, request_options};
use crate::gate::with_cookie;
use crate::routes::{ApiState, PeerAddr, admit, gated_unknown, reply};
use axum::extract::{Request, State};
use axum::response::Response;
use flynnos_auth::portal_session::{AssertionAnswer, Principal, Stamp};
use http::{Method, StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

/// The most assets one touch shows: as many as one touch confirms
/// (TRON's `step_up::CONFIRM_BATCH_MAX`).
pub const MAX_REVEAL: usize = 25;

/// One asset, at the version the page showed.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(deny_unknown_fields)]
pub struct RevealAsset {
    pub id: String,
    pub version: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BeginBody {
    assets: Vec<RevealAsset>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FinishBody {
    assets: Vec<RevealAsset>,
    assertion: AssertionBody,
}

/// The action one passkey check approves: this session reading this set.
pub fn reveal_action(session: &str, assets: &[RevealAsset]) -> String {
    let mut set: Vec<&RevealAsset> = assets.iter().collect();
    set.sort();
    let named: Vec<Value> = set.iter().map(|a| json!([a.id, a.version])).collect();
    flynnos_items::canon::hash_value(&json!({
        "v": 1,
        "what": "flynnos/asset-reveal",
        "session": session,
        "assets": named,
    }))
}

fn shaped(assets: &[RevealAsset]) -> bool {
    let number = |s: &str, prefix: &str| {
        s.strip_prefix(prefix)
            .is_some_and(|n| (1..=12).contains(&n.len()) && n.bytes().all(|c| c.is_ascii_digit()))
    };
    (1..=MAX_REVEAL).contains(&assets.len())
        && assets
            .iter()
            .all(|a| number(&a.id, "AS-") && number(&a.version, "v:"))
}

fn not_found() -> Response {
    reply(StatusCode::NOT_FOUND, json!({"error": "not_found"}))
}

fn internal() -> Response {
    reply(
        StatusCode::INTERNAL_SERVER_ERROR,
        json!({"error": "internal"}),
    )
}

/// `POST /api/v1/owner/reveal/begin`.
pub(crate) async fn begin(State(s): State<ApiState>, req: Request) -> Response {
    if req.method() != Method::POST {
        return gated_unknown(State(s), req).await;
    }
    let access = match admit(&s, req.headers()).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    let Some(auth) = s.auth.clone() else {
        return with_cookie(not_found(), &access);
    };
    let (parts, body) = req.into_parts();
    let addr = addr_key(&parts.headers, parts.extensions.get::<PeerAddr>().copied());
    let b: BeginBody = match read_json(&parts.headers, body).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    if !shaped(&b.assets) {
        return bad("bad_request");
    }
    let who = access.principal.clone();
    let action = reveal_action(who.session_id(), &b.assets);
    let a = Arc::clone(&auth);
    let started = tokio::task::spawn_blocking(move || a.step_up_begin(&who, &action, &addr)).await;
    let r = match started {
        Ok(Ok(st)) => reply(
            StatusCode::OK,
            json!({"step_up": request_options(&auth, &st, true)}),
        ),
        Ok(Err(e)) => fail(e, false),
        Err(_) => internal(),
    };
    with_cookie(r, &access)
}

/// `POST /api/v1/owner/reveal/finish`.
pub(crate) async fn finish(State(s): State<ApiState>, req: Request) -> Response {
    if req.method() != Method::POST {
        return gated_unknown(State(s), req).await;
    }
    let access = match admit(&s, req.headers()).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    let Some(auth) = s.auth.clone() else {
        return with_cookie(not_found(), &access);
    };
    let (parts, body) = req.into_parts();
    let addr = addr_key(&parts.headers, parts.extensions.get::<PeerAddr>().copied());
    let b: FinishBody = match read_json(&parts.headers, body).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    if !shaped(&b.assets) {
        return bad("bad_request");
    }
    let (cid, ad, cd, sig) = match (
        bytes(&b.assertion.credential_id),
        bytes(&b.assertion.authenticator_data),
        bytes(&b.assertion.client_data_json),
        bytes(&b.assertion.signature),
    ) {
        (Ok(a), Ok(b), Ok(c), Ok(d)) => (a, b, c, d),
        _ => return bad("bad_request"),
    };
    let who = access.principal.clone();
    let stamp = Stamp::new(Principal::Portal(who.clone()), None);
    let commands = Arc::clone(&s.commands);
    let done = tokio::task::spawn_blocking(move || {
        let answer = AssertionAnswer {
            challenge_id: &b.assertion.challenge_id,
            credential_id: &cid,
            authenticator_data: &ad,
            client_data_json: &cd,
            signature: &sig,
        };
        let action = reveal_action(who.session_id(), &b.assets);
        let proof = auth.step_up_finish(&who, &action, &answer, &addr)?;
        Ok(commands.reveal(&stamp, proof, &b.assets, auth.now_ms()))
    })
    .await;
    let r = match done {
        Ok(Ok(c)) => reply(c.status, c.body),
        Ok(Err(e)) => fail(e, false),
        Err(_) => internal(),
    };
    with_cookie(r, &access)
}
