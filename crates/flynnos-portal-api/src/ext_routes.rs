//! The browser extension's door (Portal stage 9, F-064.5): the authorize
//! tap, the token endpoint, and the scope gate in front of every extension
//! route. The library half is `flynnos_auth::portal_session::ext`.
//!
//! | route | needs | what |
//! |---|---|---|
//! | `POST /api/v1/auth/ext/authorize/begin` | nothing (a registered extension id in the body) | the passkey options for this request |
//! | `POST /api/v1/auth/ext/authorize/finish` | a passkey answer for exactly that request | the redirect, with a one-time code |
//! | `POST /api/ext/v1/token` | the code and its PKCE verifier | the token, shown once |
//! | `/api/ext/v1/*` | `Authorization: Bearer fos_xt_...` with the route's scope | see [`scope_for`] |
//!
//! The authorize routes are called by the Portal's own page (`/ext/authorize`,
//! opened by `launchWebAuthFlow`), so they sit under `/api/v1` with the
//! page rules. The `/api/ext/v1` routes are called by the extension: a
//! bearer token is not sent by a browser on its own, so they skip the
//! same-origin write rule, and instead refuse any `Origin` but a registered
//! extension's and any Portal cookie. A Portal session never opens them and a
//! token never opens anything else.
//!
//! The data behind the extension routes (pins, captures, uploads, the digest)
//! is not built here: past the gate they answer 501 `not_built`, so the
//! extension says "refused" and shows nothing made up (RL-16).

use crate::auth::{AuthError, ExtDenied, ExtFail, PortalAuth, creds_of};
use crate::auth_routes::{bad, bytes, fail, off_thread_signed_out, read_json, request_options};
use crate::routes::{ApiState, reply};
use axum::body::Body;
use axum::extract::{Request, State};
use axum::response::Response;
use flynnos_auth::portal_session::ext::{
    self, AuthorizeParams, ExtRefusal, ExtScope, TokenRequest,
};
use flynnos_auth::portal_session::{AssertionAnswer, RequestCreds, RouteRefusal, ext_bearer};
use http::{HeaderMap, Method, StatusCode, header};
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;

/// The scope each extension route needs (the extension's `API.md`).
/// `None`: no such route.
pub(crate) fn scope_for(m: &Method, path: &str) -> Option<ExtScope> {
    let post = *m == Method::POST;
    let get = *m == Method::GET;
    Some(match path {
        "pins" | "captures" if post => ExtScope::Capture,
        "uploads" if post => ExtScope::CodexUpload,
        "digest" | "orient-card" | "brief-text" | "pr-status" if get => ExtScope::DigestRead,
        _ => return None,
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AuthorizeBody {
    client_id: String,
    redirect_uri: String,
    scope: String,
    state: String,
    code_challenge: String,
    code_challenge_method: String,
}

impl AuthorizeBody {
    fn params(&self) -> AuthorizeParams<'_> {
        AuthorizeParams {
            client_id: &self.client_id,
            redirect_uri: &self.redirect_uri,
            scope: &self.scope,
            state: &self.state,
            code_challenge: &self.code_challenge,
            code_challenge_method: &self.code_challenge_method,
        }
    }
}

/// The authorize fields plus the passkey answer, flat (the page sends both).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AuthorizeFinish {
    client_id: String,
    redirect_uri: String,
    scope: String,
    state: String,
    code_challenge: String,
    code_challenge_method: String,
    challenge_id: String,
    credential_id: String,
    authenticator_data: String,
    client_data_json: String,
    signature: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TokenBody {
    grant_type: String,
    code: String,
    code_verifier: String,
    redirect_uri: String,
    client_id: String,
}

fn ext_error(e: ext::ExtError) -> Response {
    reply(StatusCode::BAD_REQUEST, json!({"error": e.code()}))
}

fn unavailable() -> Response {
    reply(
        StatusCode::SERVICE_UNAVAILABLE,
        json!({"error": "auth_unavailable"}),
    )
}

/// `POST /api/v1/auth/ext/authorize/begin`: check the request, start the tap.
/// The reply names what is being granted so the page can say it.
pub(crate) async fn authorize_begin(
    auth: &Arc<PortalAuth>,
    h: &HeaderMap,
    body: Body,
    addr: &str,
) -> Response {
    let b: AuthorizeBody = match read_json(h, body).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let addr = addr.to_string();
    // the request check, then the start of the tap: both may wait
    let done = off_thread_signed_out(auth, move |a| {
        let req = match a.ext_request(&b.params()) {
            Ok(r) => r,
            Err(e) => return ext_error(e),
        };
        match a.ext_authorize_begin(&req, &addr) {
            Ok(st) => {
                let mut v = request_options(a, &st, false);
                v["client_id"] = json!(req.client_id());
                v["scopes"] = json!(req.scopes().iter().map(|s| s.name()).collect::<Vec<_>>());
                reply(StatusCode::OK, v)
            }
            Err(e) => fail(e, false),
        }
    });
    done.await.unwrap_or_else(|r| r)
}

/// `POST /api/v1/auth/ext/authorize/finish`: check the tap for exactly this
/// request and answer with where to send the browser.
pub(crate) async fn authorize_finish(
    auth: &Arc<PortalAuth>,
    h: &HeaderMap,
    body: Body,
    addr: &str,
) -> Response {
    let b: AuthorizeFinish = match read_json(h, body).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    // decoded here (no I/O); a refused request is still answered first
    let decoded = match (
        bytes(&b.credential_id),
        bytes(&b.authenticator_data),
        bytes(&b.client_data_json),
        bytes(&b.signature),
    ) {
        (Ok(a), Ok(b), Ok(c), Ok(d)) => Some((a, b, c, d)),
        _ => None,
    };
    let addr = addr.to_string();
    let done = off_thread_signed_out(auth, move |a| {
        let params = AuthorizeParams {
            client_id: &b.client_id,
            redirect_uri: &b.redirect_uri,
            scope: &b.scope,
            state: &b.state,
            code_challenge: &b.code_challenge,
            code_challenge_method: &b.code_challenge_method,
        };
        let req = match a.ext_request(&params) {
            Ok(r) => r,
            Err(e) => return ext_error(e),
        };
        let Some((cid, ad, cd, sig)) = decoded else {
            return bad("bad_request");
        };
        let answer = AssertionAnswer {
            challenge_id: &b.challenge_id,
            credential_id: &cid,
            authenticator_data: &ad,
            client_data_json: &cd,
            signature: &sig,
        };
        match a.ext_authorize_finish(&req, &answer, &addr) {
            Ok(url) => reply(StatusCode::OK, json!({"redirect": url})),
            Err(e) => fail(e, false),
        }
    });
    done.await.unwrap_or_else(|r| r)
}

/// The extension door's own page rule: no Portal cookie, and an `Origin`, when
/// sent, must be a registered extension's. A bearer token is never sent by
/// a browser on its own, so no same-origin check is needed beyond this.
fn door_ok(auth: &PortalAuth, h: &HeaderMap) -> Result<(), Response> {
    if let Some(o) = h.get(header::ORIGIN) {
        let ok = o.to_str().is_ok_and(|o| auth.extension_origin_ok(o));
        if !ok {
            return Err(reply(StatusCode::FORBIDDEN, json!({"error": "bad_origin"})));
        }
    }
    Ok(())
}

fn not_connected(reason: &str) -> Response {
    reply(
        StatusCode::UNAUTHORIZED,
        json!({"error": "not_connected", "reason": reason}),
    )
}

/// `POST /api/ext/v1/token`.
pub(crate) async fn token(State(s): State<ApiState>, req: Request) -> Response {
    let Some(auth) = s.auth.clone() else {
        return unavailable();
    };
    let (parts, body) = req.into_parts();
    if parts.method != Method::POST {
        return reply(StatusCode::NOT_FOUND, json!({"error": "not_found"}));
    }
    if let Err(r) = door_ok(&auth, &parts.headers) {
        return r;
    }
    let (cookie, _) = creds_of(&parts.headers);
    if cookie.is_some_and(|c| c.contains(flynnos_auth::portal_session::COOKIE_NAME)) {
        return reply(
            StatusCode::BAD_REQUEST,
            json!({"error": "invalid_request", "reason": RouteRefusal::PortalCredentialOnAgentRoute.code()}),
        );
    }
    let b: TokenBody = match read_json(&parts.headers, body).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let done = off_thread_signed_out(&auth, move |a| {
        a.ext_token(&TokenRequest {
            grant_type: &b.grant_type,
            code: &b.code,
            code_verifier: &b.code_verifier,
            redirect_uri: &b.redirect_uri,
            client_id: &b.client_id,
        })
    });
    let r = match done.await {
        Ok(r) => r,
        Err(r) => return r,
    };
    match r {
        Ok(m) => reply(
            StatusCode::OK,
            json!({
                "access_token": m.value(),
                "token_type": "Bearer",
                "expires_in": m.expires_in_s,
                "scope": ext::scope_string(&m.scopes),
            }),
        ),
        Err(ExtFail::Ext(e)) => ext_error(e),
        Err(ExtFail::Unavailable) => unavailable(),
    }
}

/// Everything else under `/api/ext/v1/`: the token first (401 teaches
/// nothing), then the route (404), then its scope (403).
pub(crate) async fn api(State(s): State<ApiState>, req: Request) -> Response {
    let Some(auth) = s.auth.clone() else {
        return unavailable();
    };
    let (parts, _body) = req.into_parts();
    if let Err(r) = door_ok(&auth, &parts.headers) {
        return r;
    }
    let (cookie, authz) = creds_of(&parts.headers);
    let creds = RequestCreds {
        cookie: cookie.as_deref(),
        authorization: authz.as_deref(),
    };
    let token = match ext_bearer(&creds) {
        Ok(t) => t.to_string(),
        Err(e) => return not_connected(e.code()),
    };
    let path = parts
        .uri
        .path()
        .strip_prefix("/api/ext/v1/")
        .unwrap_or("")
        .to_string();
    let Some(scope) = scope_for(&parts.method, &path) else {
        // a real token on no route: 404 (only after the token passed)
        return match blocking_check(&auth, token, ExtScope::DigestRead).await {
            Ok(_) | Err(ExtDenied::Refused(ExtRefusal::MissingScope)) => {
                reply(StatusCode::NOT_FOUND, json!({"error": "not_found"}))
            }
            Err(d) => denied(d),
        };
    };
    let who = match blocking_check(&auth, token, scope).await {
        Ok(w) => w,
        Err(d) => {
            if let ExtDenied::Refused(r) = d {
                auth.note("ext_refused", &format!("{} route={path}", r.code()));
            }
            return match d {
                ExtDenied::Refused(ExtRefusal::MissingScope) => reply(
                    StatusCode::FORBIDDEN,
                    json!({"error": "missing_scope", "scope": scope.name()}),
                ),
                d => denied(d),
            };
        }
    };
    auth.note(
        "ext_call",
        &format!(
            "token={} route={path} writer={}",
            who.token_id(),
            ext::ExtPrincipal::WRITER
        ),
    );
    // the data behind these routes is a later step: nothing made up here
    reply(
        StatusCode::NOT_IMPLEMENTED,
        json!({"error": "not_built", "scope": scope.name()}),
    )
}

fn denied(d: ExtDenied) -> Response {
    match d {
        ExtDenied::Unavailable => unavailable(),
        ExtDenied::Refused(r) => not_connected(r.code()),
    }
}

/// The check reads two small files: off the async threads.
async fn blocking_check(
    auth: &std::sync::Arc<PortalAuth>,
    token: String,
    scope: ExtScope,
) -> Result<ext::ExtPrincipal, ExtDenied> {
    let a = std::sync::Arc::clone(auth);
    tokio::task::spawn_blocking(move || a.ext_check(&token, scope))
        .await
        .unwrap_or(Err(ExtDenied::Unavailable))
}

/// Map a revoke result for the security page routes.
pub(crate) fn revoked(r: Result<(), AuthError>) -> Response {
    match r {
        Ok(()) => reply(StatusCode::OK, json!({"ok": true})),
        Err(e) => fail(e, false),
    }
}
