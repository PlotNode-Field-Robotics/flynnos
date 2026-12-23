//! The `/api/v1/auth` routes: sign in, enrol with a link, re-check, add and
//! revoke passkeys, sign out, and the security page's lists. All JSON.
//!
//! Open to the world (a stranger must be able to try, and every try is rate
//! limited and checked): `signin/begin`, `signin/finish`, `enrol/begin`,
//! `enrol/finish`, `ext/authorize/begin`, `ext/authorize/finish`. Everything else needs a signed-in session.
//!
//! | route | needs | what |
//! |---|---|---|
//! | `POST signin/begin`, `signin/finish` | nothing | a passkey sign-in; `finish` sets the cookie |
//! | `POST enrol/begin`, `enrol/finish` | an enrol link in the body | the first passkey, or a recovery |
//! | `POST reauth/begin`, `reauth/finish` | session | a fresh passkey check, kept for one revoke or add |
//! | `POST passkeys/add/begin`, `passkeys/add/finish` | session + fresh check | another passkey |
//! | `POST passkeys/revoke`, `tokens/revoke` | session + fresh check | remove a passkey, revoke an agent token |
//! | `POST sessions/revoke` | session | end one session by its listed id |
//! | `POST signout`, `signout-everywhere` | session | |
//! | `GET passkeys`, `sessions`, `tokens`, `security` | session | the lists, no secrets |
//! | `POST ext/authorize/begin`, `ext/authorize/finish` | nothing (a registered extension id) | the extension's passkey tap (F-064.5, `ext_routes`) |
//! | `GET ext-tokens`; `POST ext-tokens/revoke`, `ext-tokens/revoke-all` | session | the extension's tokens; revoking needs no fresh check (it only takes access away) |
//!
//! The browser gets WebAuthn options in the JSON form `parseCreationOptionsFromJSON`
//! and `parseRequestOptionsFromJSON` read: base64url for every byte string,
//! attestation `"none"`, user verification `"required"`, ES256 and EdDSA only.
//! Byte strings it sends back are base64url too.
//!
//! The rate-limit key is the real client address: the typed TCP peer plus
//! Caddy's whole `X-Forwarded-For` value, through
//! `flynnos_auth::portal_session::client_key` (FT-454).

use crate::auth::{AuthError, PortalAuth, Started, old_cookie};
use crate::gate::{Access, with_cookie};
use crate::routes::{ApiState, PeerAddr, gated_unknown, reply};
use axum::body::Body;
use axum::extract::Request;
use axum::response::Response;
use flynnos_auth::leak_scan;
use flynnos_auth::portal_session::{
    AssertionAnswer, PortalError, RegistrationAnswer, clear_cookie, client_key,
};
use flynnos_webauthn::{b64, challenge::DEFAULT_TTL_MS};
use http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

/// The largest body an auth route reads.
pub const MAX_AUTH_BYTES: usize = 16 * 1024;
/// The relying party's display name.
const RP_NAME: &str = "FlynnOS Portal";
/// The WebAuthn user handle: opaque, constant (there is one owner).
const USER_HANDLE: &[u8] = b"flynn-owner";

// ------------------------------------------------------------ the request

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AssertionBody {
    pub(crate) challenge_id: String,
    pub(crate) credential_id: String,
    pub(crate) authenticator_data: String,
    pub(crate) client_data_json: String,
    pub(crate) signature: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RegistrationBody {
    challenge_id: String,
    client_data_json: String,
    attestation_object: String,
    #[serde(default)]
    label: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EnrolBegin {
    link: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EnrolFinish {
    link: String,
    challenge_id: String,
    client_data_json: String,
    attestation_object: String,
    #[serde(default)]
    label: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct IdBody {
    id: String,
}

pub(crate) fn bad(code: &str) -> Response {
    reply(StatusCode::BAD_REQUEST, json!({"error": code}))
}

fn unavailable() -> Response {
    reply(
        StatusCode::SERVICE_UNAVAILABLE,
        json!({"error": "auth_unavailable"}),
    )
}

/// The real client address as the rate-limit key: the typed peer (a missing
/// one is treated as a non-proxy address, so a header can never choose the
/// key) and Caddy's whole `X-Forwarded-For`, several header lines joined.
pub(crate) fn addr_key(headers: &HeaderMap, peer: Option<PeerAddr>) -> String {
    let peer = peer.map_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED), |p| p.0);
    let lines: Vec<&str> = headers
        .get_all("x-forwarded-for")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .collect();
    let xff = (!lines.is_empty()).then(|| lines.join(","));
    client_key(peer, xff.as_deref())
}

pub(crate) async fn read_json<T: DeserializeOwned>(
    headers: &HeaderMap,
    body: Body,
) -> Result<T, Response> {
    let json = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            let t = v.split(';').next().unwrap_or("").trim();
            t.eq_ignore_ascii_case("application/json")
        });
    if !json {
        return Err(reply(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            json!({"error": "json_only"}),
        ));
    }
    let bytes = axum::body::to_bytes(body, MAX_AUTH_BYTES)
        .await
        .map_err(|_| {
            reply(
                StatusCode::PAYLOAD_TOO_LARGE,
                json!({"error": "too_large", "max_bytes": MAX_AUTH_BYTES}),
            )
        })?;
    serde_json::from_slice(&bytes).map_err(|_| bad("bad_request"))
}

pub(crate) fn bytes(s: &str) -> Result<Vec<u8>, Response> {
    b64::decode(s).ok_or_else(|| bad("bad_request"))
}

// ----------------------------------------------------------- the options

fn cred_list(ids: &[String]) -> Vec<Value> {
    ids.iter()
        .map(|id| json!({"type": "public-key", "id": id}))
        .collect()
}

/// `PublicKeyCredentialRequestOptionsJSON` for a sign-in or a re-check.
///
/// `list` is false for the sign-in, which anyone can ask for: it carries an
/// empty `allowCredentials`, so it names no credential id and says nothing
/// about whether a passkey exists. The browser offers the discoverable
/// passkeys for this site and the server finds the credential by the id the
/// answer carries. A re-check is for a signed-in session, so it lists.
pub(crate) fn request_options(a: &PortalAuth, st: &Started, list: bool) -> Value {
    let allow = if list {
        cred_list(&st.credential_ids)
    } else {
        Vec::new()
    };
    json!({
        "challenge_id": st.issued.id,
        "publicKey": {
            "challenge": st.issued.challenge_b64,
            "rpId": a.rp().rp_id(),
            "timeout": DEFAULT_TTL_MS,
            "userVerification": "required",
            "allowCredentials": allow,
        },
    })
}

/// `PublicKeyCredentialCreationOptionsJSON` for an enrol or an add.
fn creation_options(a: &PortalAuth, st: &Started) -> Value {
    json!({
        "challenge_id": st.issued.id,
        "publicKey": {
            "rp": {"id": a.rp().rp_id(), "name": RP_NAME},
            "user": {
                "id": b64::encode(USER_HANDLE),
                "name": "flynn",
                "displayName": "Flynn",
            },
            "challenge": st.issued.challenge_b64,
            // ES256 (-7) and EdDSA (-8): what the verifier accepts
            "pubKeyCredParams": [
                {"type": "public-key", "alg": -7},
                {"type": "public-key", "alg": -8},
            ],
            "timeout": DEFAULT_TTL_MS,
            "attestation": "none",
            "authenticatorSelection": {
                // discoverable passkeys only: sign-in lists no credential ids
                "residentKey": "required",
                "requireResidentKey": true,
                "userVerification": "required",
            },
            "excludeCredentials": cred_list(&st.credential_ids),
        },
    })
}

// ------------------------------------------------------------ the errors

pub(crate) fn fail(e: AuthError, registering: bool) -> Response {
    let (status, code) = match e {
        AuthError::Unavailable => return unavailable(),
        AuthError::Portal(PortalError::RateLimited(wait)) => {
            let mut r = reply(
                StatusCode::TOO_MANY_REQUESTS,
                json!({"error": "rate_limited", "retry_after_s": wait}),
            );
            if let Ok(v) = HeaderValue::from_str(&wait.to_string()) {
                r.headers_mut().insert(header::RETRY_AFTER, v);
            }
            return r;
        }
        AuthError::Portal(PortalError::BadLink) => (StatusCode::BAD_REQUEST, "bad_link"),
        AuthError::Portal(PortalError::AlreadyEnrolled) => {
            (StatusCode::CONFLICT, "already_enrolled")
        }
        AuthError::Portal(PortalError::TooManyPasskeys) => {
            (StatusCode::CONFLICT, "too_many_passkeys")
        }
        AuthError::Portal(PortalError::DuplicateCredential) => {
            (StatusCode::CONFLICT, "duplicate_credential")
        }
        AuthError::Portal(PortalError::NeedsExistingPasskey) => {
            (StatusCode::FORBIDDEN, "reauth_required")
        }
        AuthError::Portal(PortalError::LastPasskey) => (StatusCode::CONFLICT, "last_passkey"),
        AuthError::Portal(PortalError::NotFound) => (StatusCode::NOT_FOUND, "not_found"),
        AuthError::Portal(PortalError::BadLabel) => (StatusCode::BAD_REQUEST, "bad_label"),
        // a passkey check that did not pass: one plain answer, whatever the
        // reason (the reason is in the log, not in the reply)
        AuthError::Portal(PortalError::Webauthn(_) | PortalError::UnknownCredential) => {
            if registering {
                (StatusCode::BAD_REQUEST, "failed")
            } else {
                (StatusCode::UNAUTHORIZED, "failed")
            }
        }
    };
    reply(status, json!({"error": code}))
}

fn signed_in(s: &flynnos_auth::portal_session::SignedIn) -> Response {
    let mut r = reply(
        StatusCode::OK,
        json!({"ok": true, "session_id": s.session_id, "passkey_id": s.passkey_id}),
    );
    if let Ok(v) = HeaderValue::from_str(&s.set_cookie()) {
        r.headers_mut().append(header::SET_COOKIE, v);
    }
    r
}

fn cleared(body: Value) -> Response {
    let mut r = reply(StatusCode::OK, body);
    if let Ok(v) = HeaderValue::from_str(&clear_cookie()) {
        r.headers_mut().append(header::SET_COOKIE, v);
    }
    r
}

fn ok() -> Response {
    reply(StatusCode::OK, json!({"ok": true}))
}

// ---------------------------------------------------- off the async threads

/// Run a [`PortalAuth`] call on the blocking pool: it waits for the auth dir's
/// lock and writes with fsync, and the runtime has few workers (FT-1476). The
/// whole call moves, so every lock it takes is still taken and let go inside
/// it. `Err` is the answer when the call did not finish (it panicked).
pub(crate) async fn off_thread<T: Send + 'static>(
    auth: &Arc<PortalAuth>,
    f: impl FnOnce(&PortalAuth) -> T + Send + 'static,
) -> Result<T, Response> {
    let auth = Arc::clone(auth);
    tokio::task::spawn_blocking(move || f(&auth))
        .await
        .map_err(|_| {
            reply(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({"error": "internal"}),
            )
        })
}

/// [`off_thread`] for a caller who is not signed in: at most
/// [`crate::auth::MAX_SIGNED_OUT_CALLS`] run at once, so a flood of them
/// waiting on a held lock cannot fill the blocking pool (FT-1790). The rest
/// wait in arrival order (the semaphore is fair), so a flood that keeps the
/// slots busy does not lock the owner out; 503 only when the wait runs out.
/// The slot goes with the work: a client that hangs up does not free it early.
pub(crate) async fn off_thread_signed_out<T: Send + 'static>(
    auth: &Arc<PortalAuth>,
    f: impl FnOnce(&PortalAuth) -> T + Send + 'static,
) -> Result<T, Response> {
    let wait = Duration::from_millis(auth.signed_out_wait_ms.load(Ordering::Relaxed));
    let turn = Arc::clone(&auth.signed_out).acquire_owned();
    // the semaphore is never closed, so only the wait running out ends here
    let Ok(Ok(slot)) = tokio::time::timeout(wait, turn).await else {
        return Err(reply(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({"error": "busy"}),
        ));
    };
    off_thread(auth, move |a| {
        let _slot = slot;
        f(a)
    })
    .await
}

// ---------------------------------------------------------- the dispatch

/// Which signed-in route a request is (so an unknown path or method is the
/// same 401 or 404 as anywhere else under `/api/v1`).
enum Authed {
    ReauthBegin,
    ReauthFinish,
    AddBegin,
    AddFinish,
    RevokePasskey,
    RevokeToken,
    RevokeSession,
    SignOut,
    SignOutEverywhere,
    Passkeys,
    Sessions,
    Tokens,
    Security,
    ExtTokens,
    ExtRevoke,
    ExtRevokeAll,
}

fn authed_route(m: &Method, rest: &str) -> Option<Authed> {
    let post = *m == Method::POST;
    let get = *m == Method::GET;
    Some(match rest {
        "reauth/begin" if post => Authed::ReauthBegin,
        "reauth/finish" if post => Authed::ReauthFinish,
        "passkeys/add/begin" if post => Authed::AddBegin,
        "passkeys/add/finish" if post => Authed::AddFinish,
        "passkeys/revoke" if post => Authed::RevokePasskey,
        "tokens/revoke" if post => Authed::RevokeToken,
        "sessions/revoke" if post => Authed::RevokeSession,
        "signout" if post => Authed::SignOut,
        "signout-everywhere" if post => Authed::SignOutEverywhere,
        "passkeys" if get => Authed::Passkeys,
        "sessions" if get => Authed::Sessions,
        "tokens" if get => Authed::Tokens,
        "security" if get => Authed::Security,
        "ext-tokens" if get => Authed::ExtTokens,
        "ext-tokens/revoke" if post => Authed::ExtRevoke,
        "ext-tokens/revoke-all" if post => Authed::ExtRevokeAll,
        _ => return None,
    })
}

/// Everything under `/api/v1/auth/`.
pub(crate) async fn dispatch(s: ApiState, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    let rest = parts
        .uri
        .path()
        .strip_prefix("/api/v1/auth/")
        .unwrap_or("")
        .to_string();
    let public = matches!(
        (&parts.method, rest.as_str()),
        (
            &Method::POST,
            "signin/begin"
                | "signin/finish"
                | "enrol/begin"
                | "enrol/finish"
                | "ext/authorize/begin"
                | "ext/authorize/finish"
        )
    );
    if public {
        let Some(auth) = s.auth.clone() else {
            return reply(
                StatusCode::SERVICE_UNAVAILABLE,
                json!({"error": "sign_in_not_configured"}),
            );
        };
        let addr = addr_key(&parts.headers, parts.extensions.get::<PeerAddr>().copied());
        return match rest.as_str() {
            "signin/begin" => signin_begin(&auth, &addr).await,
            "signin/finish" => signin_finish(&auth, &parts.headers, body, &addr).await,
            "enrol/begin" => enrol_begin(&auth, &parts.headers, body, &addr).await,
            "ext/authorize/begin" => {
                crate::ext_routes::authorize_begin(&auth, &parts.headers, body, &addr).await
            }
            "ext/authorize/finish" => {
                crate::ext_routes::authorize_finish(&auth, &parts.headers, body, &addr).await
            }
            _ => enrol_finish(&auth, &parts.headers, body, &addr).await,
        };
    }
    let Some(route) = authed_route(&parts.method, &rest) else {
        // not a route here: 401 signed out, 404 signed in, like any path
        let req = Request::from_parts(parts, body);
        return gated_unknown(axum::extract::State(s), req).await;
    };
    let access = match crate::routes::admit(&s, &parts.headers).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    let Some(auth) = s.auth.clone() else {
        // a gate with no sign-in service behind it (tests): nothing to do
        return reply(StatusCode::NOT_FOUND, json!({"error": "not_found"}));
    };
    let addr = addr_key(&parts.headers, parts.extensions.get::<PeerAddr>().copied());
    let zone = s.time_zone.as_deref();
    authed(&auth, route, &access, &parts.headers, body, &addr, zone).await
}

async fn signin_begin(auth: &Arc<PortalAuth>, addr: &str) -> Response {
    let addr = addr.to_string();
    match off_thread_signed_out(auth, move |a| a.signin_begin(&addr)).await {
        Ok(Ok(st)) => reply(StatusCode::OK, request_options(auth, &st, false)),
        Ok(Err(e)) => fail(e, false),
        Err(r) => r,
    }
}

async fn signin_finish(auth: &Arc<PortalAuth>, h: &HeaderMap, body: Body, addr: &str) -> Response {
    let b: AssertionBody = match read_json(h, body).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let (cid, ad, cd, sig) = match (
        bytes(&b.credential_id),
        bytes(&b.authenticator_data),
        bytes(&b.client_data_json),
        bytes(&b.signature),
    ) {
        (Ok(a), Ok(b), Ok(c), Ok(d)) => (a, b, c, d),
        _ => return bad("bad_request"),
    };
    let old = old_cookie(h);
    let addr = addr.to_string();
    let done = off_thread_signed_out(auth, move |a| {
        let answer = AssertionAnswer {
            challenge_id: &b.challenge_id,
            credential_id: &cid,
            authenticator_data: &ad,
            client_data_json: &cd,
            signature: &sig,
        };
        a.signin_finish(&answer, old.as_deref(), &addr)
    });
    match done.await {
        Ok(Ok(s)) => signed_in(&s),
        Ok(Err(e)) => fail(e, false),
        Err(r) => r,
    }
}

async fn enrol_begin(auth: &Arc<PortalAuth>, h: &HeaderMap, body: Body, addr: &str) -> Response {
    let b: EnrolBegin = match read_json(h, body).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let addr = addr.to_string();
    match off_thread_signed_out(auth, move |a| a.enrol_begin(&b.link, &addr)).await {
        Ok(Ok(st)) => reply(StatusCode::OK, creation_options(auth, &st)),
        Ok(Err(e)) => fail(e, true),
        Err(r) => r,
    }
}

async fn enrol_finish(auth: &Arc<PortalAuth>, h: &HeaderMap, body: Body, addr: &str) -> Response {
    let b: EnrolFinish = match read_json(h, body).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let (cd, ao) = match (bytes(&b.client_data_json), bytes(&b.attestation_object)) {
        (Ok(a), Ok(b)) => (a, b),
        _ => return bad("bad_request"),
    };
    let addr = addr.to_string();
    let done = off_thread_signed_out(auth, move |a| {
        let answer = RegistrationAnswer {
            challenge_id: &b.challenge_id,
            client_data_json: &cd,
            attestation_object: &ao,
        };
        a.enrol_finish(&b.link, &answer, &b.label, &addr)
    });
    match done.await {
        Ok(Ok(s)) => signed_in(&s),
        Ok(Err(e)) => fail(e, true),
        Err(r) => r,
    }
}

async fn authed(
    auth: &Arc<PortalAuth>,
    route: Authed,
    access: &Access,
    h: &HeaderMap,
    body: Body,
    addr: &str,
    zone: Option<&str>,
) -> Response {
    let who = access.principal.clone();
    let addr = addr.to_string();
    let r = match route {
        Authed::ReauthBegin => match off_thread(auth, move |a| a.reauth_begin(&who, &addr)).await {
            Ok(Ok(st)) => reply(StatusCode::OK, request_options(auth, &st, true)),
            Ok(Err(e)) => fail(e, false),
            Err(r) => r,
        },
        Authed::ReauthFinish => {
            let b: AssertionBody = match read_json(h, body).await {
                Ok(b) => b,
                Err(r) => return r,
            };
            let (cid, ad, cd, sig) = match (
                bytes(&b.credential_id),
                bytes(&b.authenticator_data),
                bytes(&b.client_data_json),
                bytes(&b.signature),
            ) {
                (Ok(a), Ok(b), Ok(c), Ok(d)) => (a, b, c, d),
                _ => return bad("bad_request"),
            };
            let done = off_thread(auth, move |a| {
                let answer = AssertionAnswer {
                    challenge_id: &b.challenge_id,
                    credential_id: &cid,
                    authenticator_data: &ad,
                    client_data_json: &cd,
                    signature: &sig,
                };
                a.reauth_finish(&who, &answer, &addr)
            });
            match done.await {
                Ok(Ok(())) => reply(
                    StatusCode::OK,
                    json!({"ok": true, "fresh_for_s": flynnos_auth::portal_session::REAUTH_FRESH_MS / 1000}),
                ),
                Ok(Err(e)) => fail(e, false),
                Err(r) => r,
            }
        }
        Authed::AddBegin => match off_thread(auth, move |a| a.add_begin(&who, &addr)).await {
            Ok(Ok(st)) => reply(StatusCode::OK, creation_options(auth, &st)),
            Ok(Err(e)) => fail(e, true),
            Err(r) => r,
        },
        Authed::AddFinish => {
            let b: RegistrationBody = match read_json(h, body).await {
                Ok(b) => b,
                Err(r) => return r,
            };
            let (cd, ao) = match (bytes(&b.client_data_json), bytes(&b.attestation_object)) {
                (Ok(a), Ok(b)) => (a, b),
                _ => return bad("bad_request"),
            };
            let done = off_thread(auth, move |a| {
                let answer = RegistrationAnswer {
                    challenge_id: &b.challenge_id,
                    client_data_json: &cd,
                    attestation_object: &ao,
                };
                a.add_finish(&who, &answer, &b.label, &addr)
            });
            match done.await {
                Ok(Ok(id)) => reply(StatusCode::OK, json!({"ok": true, "passkey_id": id})),
                Ok(Err(e)) => fail(e, true),
                Err(r) => r,
            }
        }
        Authed::RevokePasskey | Authed::RevokeToken | Authed::RevokeSession => {
            let b: IdBody = match read_json(h, body).await {
                Ok(b) => b,
                Err(r) => return r,
            };
            if b.id.is_empty() || b.id.len() > 64 {
                return bad("bad_request");
            }
            // ending the session this request came on also ends its cookie
            let own = matches!(route, Authed::RevokeSession) && b.id == who.session_id();
            let done = off_thread(auth, move |a| match route {
                Authed::RevokePasskey => a.revoke_passkey(&who, &b.id),
                Authed::RevokeToken => a.revoke_token(&who, &b.id),
                _ => a.revoke_session(&b.id),
            });
            match done.await {
                Ok(Ok(())) if own => return cleared(json!({"ok": true})),
                Ok(Ok(())) => ok(),
                Ok(Err(e)) => fail(e, false),
                Err(r) => r,
            }
        }
        Authed::ExtRevoke => {
            let b: IdBody = match read_json(h, body).await {
                Ok(b) => b,
                Err(r) => return r,
            };
            if b.id.is_empty() || b.id.len() > 64 {
                return bad("bad_request");
            }
            match off_thread(auth, move |a| a.ext_revoke(&b.id)).await {
                Ok(done) => crate::ext_routes::revoked(done),
                Err(r) => r,
            }
        }
        Authed::ExtRevokeAll => match off_thread(auth, PortalAuth::ext_revoke_all).await {
            Ok(Ok(n)) => reply(StatusCode::OK, json!({"ok": true, "revoked": n})),
            Ok(Err(e)) => fail(e, false),
            Err(r) => r,
        },
        Authed::SignOut => {
            let cookie = access.cookie.clone();
            return match off_thread(auth, move |a| a.sign_out(&cookie, &who)).await {
                Ok(Ok(())) => cleared(json!({"ok": true})),
                Ok(Err(e)) => fail(e, false),
                Err(r) => r,
            };
        }
        Authed::SignOutEverywhere => {
            return match off_thread(auth, PortalAuth::sign_out_everywhere).await {
                Ok(Ok(n)) => cleared(json!({"ok": true, "ended": n})),
                Ok(Err(e)) => fail(e, false),
                Err(r) => r,
            };
        }
        Authed::Passkeys
        | Authed::Sessions
        | Authed::Tokens
        | Authed::Security
        | Authed::ExtTokens => {
            match off_thread(auth, move |a| a.page(&who)).await {
                Ok(Ok(p)) => {
                    let mut v = match route {
                        Authed::Passkeys => json!({"passkeys": p.passkeys}),
                        Authed::Sessions => json!({"sessions": p.sessions}),
                        Authed::Tokens => json!({"tokens": p.tokens}),
                        Authed::ExtTokens => json!({"extensions": p.extensions}),
                        _ => json!(p),
                    };
                    // signed in only: where the home is says something about it
                    if let (Authed::Security, Some(z)) = (&route, zone) {
                        v["time_zone"] = json!(z);
                    }
                    // a tripwire: nothing token-shaped leaves in a list. The
                    // field is hidden, not the page: this is where passkeys,
                    // sessions and tokens are revoked (FT-1513)
                    let hidden = leak_scan::mask_json(&mut v);
                    if !hidden.is_empty() {
                        auth.note("list_field_hidden", &hidden.join(" "));
                    }
                    reply(StatusCode::OK, v)
                }
                Ok(Err(e)) => fail(e, false),
                Err(r) => r,
            }
        }
    };
    with_cookie(r, access)
}
