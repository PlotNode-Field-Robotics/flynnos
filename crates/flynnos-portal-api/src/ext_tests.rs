//! The extension's door over HTTP (F-064.5): the tap, the code, the token,
//! and refusals at every boundary. Synthetic keys, a made-up extension id.

use crate::test_support::*;
use axum::Router;
use axum::body::Body;
use flynnos_auth::leak_scan;
use flynnos_auth::secret;
use flynnos_webauthn::synth::Authenticator;
use http::{Request, StatusCode};
use serde_json::{Value, json};

const VERIFIER: &str = "a-synthetic-pkce-verifier-of-enough-length-0123456789";
const ALL: &str = "capture codex-upload digest-read";

fn ext_origin() -> String {
    format!("chrome-extension://{EXT_ID}")
}

fn redirect() -> String {
    format!("https://{EXT_ID}.chromiumapp.org/")
}

fn authorize_fields(scope: &str) -> Value {
    json!({
        "client_id": EXT_ID,
        "redirect_uri": redirect(),
        "scope": scope,
        "state": "st-0001",
        "code_challenge": secret::s256(VERIFIER),
        "code_challenge_method": "S256",
    })
}

fn merge(mut a: Value, b: Value) -> Value {
    for (k, v) in b.as_object().unwrap() {
        a[k] = v.clone();
    }
    a
}

/// A request as the extension sends it: the Portal's Host, its own origin,
/// no cookies.
fn ext_rq(method: &str, path: &str, origin: Option<&str>) -> http::request::Builder {
    let mut b = Request::builder()
        .method(method)
        .uri(path)
        .header("host", HOST)
        .header("sec-fetch-site", "none");
    if let Some(o) = origin {
        b = b.header("origin", o);
    }
    b
}

fn ext_get(path: &str, token: Option<&str>) -> Request<Body> {
    let mut b = ext_rq("GET", path, Some(&ext_origin()));
    if let Some(t) = token {
        b = b.header("authorization", format!("Bearer {t}"));
    }
    b.body(Body::empty()).unwrap()
}

fn ext_post(path: &str, token: Option<&str>) -> Request<Body> {
    let mut b =
        ext_rq("POST", path, Some(&ext_origin())).header("content-type", "application/json");
    if let Some(t) = token {
        b = b.header("authorization", format!("Bearer {t}"));
    }
    b.body(Body::from("{}")).unwrap()
}

/// The Portal page's two calls: begin, tap, finish. The finish response.
async fn tap(
    rig: &Rig,
    app: &Router,
    a: &mut Authenticator,
    begin_scope: &str,
    finish_scope: &str,
) -> Resp {
    let b = send(
        app,
        post(
            "/api/v1/auth/ext/authorize/begin",
            &authorize_fields(begin_scope),
            None,
        ),
    )
    .await;
    assert_eq!(b.status, StatusCode::OK, "{}", b.body);
    let opts = b.json();
    let x = a.assert(&rig.rp, &challenge_of(&opts));
    let body = merge(
        authorize_fields(finish_scope),
        assertion_json(opts["challenge_id"].as_str().unwrap(), &x),
    );
    send(app, post("/api/v1/auth/ext/authorize/finish", &body, None)).await
}

/// The code out of a finish response's redirect.
fn code_of(r: &Resp) -> String {
    let url = r.json()["redirect"].as_str().unwrap().to_string();
    let q = url.strip_prefix(&format!("{}?", redirect())).unwrap();
    let code = q
        .split('&')
        .find_map(|kv| kv.strip_prefix("code="))
        .unwrap()
        .to_string();
    assert!(q.contains("state=st-0001"));
    code
}

async fn trade(app: &Router, code: &str, verifier: &str) -> Resp {
    let body = json!({
        "grant_type": "authorization_code",
        "code": code,
        "code_verifier": verifier,
        "redirect_uri": redirect(),
        "client_id": EXT_ID,
    });
    let req = ext_rq("POST", "/api/ext/v1/token", Some(&ext_origin()))
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    send(app, req).await
}

/// Enrol, tap for `scope`, trade: the token value and its session cookie.
async fn connected(rig: &Rig, app: &Router, scope: &str) -> (String, String, Authenticator) {
    let mut a = phone();
    let cookie = rig.first_session(app, &a).await;
    a.counter = 0;
    let r = tap(rig, app, &mut a, scope, scope).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let t = trade(app, &code_of(&r), VERIFIER).await;
    assert_eq!(t.status, StatusCode::OK, "{}", t.body);
    let v = t.json();
    let token = v["access_token"].as_str().unwrap().to_string();
    (token, cookie, a)
}

#[tokio::test]
async fn one_tap_gives_a_short_lived_scoped_token() {
    let rig = Rig::new();
    let app = rig.app();
    let mut a = phone();
    let _ = rig.first_session(&app, &a).await;
    a.counter = 0;
    let r = tap(&rig, &app, &mut a, ALL, ALL).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let code = code_of(&r);
    assert!(secret::shaped(&code, secret::EXT_CODE));
    let t = trade(&app, &code, VERIFIER).await;
    assert_eq!(t.status, StatusCode::OK, "{}", t.body);
    assert_eq!(t.headers["cache-control"], "no-store");
    let v = t.json();
    let token = v["access_token"].as_str().unwrap();
    assert!(secret::shaped(token, secret::EXT_TOKEN));
    assert_eq!(v["expires_in"], 1800);
    assert_eq!(v["scope"], ALL);
    assert_eq!(v["token_type"], "Bearer");
    assert!(
        v.get("refresh_token").is_none(),
        "refreshing is the tap again"
    );

    let r = send(&app, ext_get("/api/ext/v1/digest", Some(token))).await;
    assert_eq!(
        r.status,
        StatusCode::NOT_IMPLEMENTED,
        "past the gate: {}",
        r.body
    );
    assert_eq!(r.json()["error"], "not_built");
    assert!(rig.audit_has("ext_call token="));
    assert!(rig.audit_has("ext_authorized client="));
    let log = rig.audit.lock().unwrap().join("\n");
    assert!(!log.contains(token), "the token value is never logged");
    assert!(!log.contains(&code), "nor the code");

    // the code works once
    let again = trade(&app, &code, VERIFIER).await;
    assert_eq!(again.status, StatusCode::BAD_REQUEST);
    assert_eq!(again.json()["error"], "invalid_grant");
}

#[tokio::test]
async fn each_route_needs_its_own_scope() {
    let rig = Rig::new();
    let app = rig.app();
    let (token, _c, _a) = connected(&rig, &app, "digest-read").await;
    for path in ["/api/ext/v1/pins", "/api/ext/v1/captures"] {
        let r = send(&app, ext_post(path, Some(&token))).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{path}");
        assert_eq!(r.json()["error"], "missing_scope");
        assert_eq!(r.json()["scope"], "capture");
    }
    let r = send(&app, ext_post("/api/ext/v1/uploads", Some(&token))).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    assert_eq!(r.json()["scope"], "codex-upload");
    for path in [
        "/api/ext/v1/digest",
        "/api/ext/v1/orient-card",
        "/api/ext/v1/brief-text",
        "/api/ext/v1/pr-status?repo=o/r&pr=1",
    ] {
        let r = send(&app, ext_get(path, Some(&token))).await;
        assert_eq!(r.status, StatusCode::NOT_IMPLEMENTED, "{path}: {}", r.body);
    }
    // a real token on no route is 404; the wrong method is no route
    let r = send(&app, ext_get("/api/ext/v1/admin", Some(&token))).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    let r = send(&app, ext_get("/api/ext/v1/pins", Some(&token))).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    // without a token every path is the same 401
    let r = send(&app, ext_get("/api/ext/v1/admin", None)).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    assert!(rig.audit_has("ext_refused missing_scope"));
}

#[tokio::test]
async fn the_token_opens_no_other_door() {
    let rig = Rig::new();
    let app = rig.app();
    let (token, cookie, _a) = connected(&rig, &app, ALL).await;
    // not a Portal session: as a bearer, or smuggled into the cookie
    for path in ["/api/v1/tiles", "/api/v1/auth/security", "/api/v1/index"] {
        let mut b = rq("GET", path);
        b = b.header("authorization", format!("Bearer {token}"));
        let r = send(&app, b.body(Body::empty()).unwrap()).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{path}");
        let smuggled = format!("{COOKIE}={token}");
        let r = send(&app, get(path, Some(&smuggled))).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{path} via cookie");
    }
    let mut b = rq("POST", "/api/v1/command").header("content-type", "application/json");
    b = b.header("authorization", format!("Bearer {token}"));
    let r = send(&app, b.body(Body::from("{}")).unwrap()).await;
    assert_eq!(
        r.status,
        StatusCode::UNAUTHORIZED,
        "never a writer as Flynn"
    );

    // and nothing else opens the extension door
    let session_cookie = cookie.clone();
    let mut b = ext_rq("GET", "/api/ext/v1/digest", Some(&ext_origin()));
    b = b.header("cookie", &session_cookie);
    let r = send(&app, b.body(Body::empty()).unwrap()).await;
    assert_eq!(
        r.status,
        StatusCode::UNAUTHORIZED,
        "a Portal session is not a token"
    );
    let mut b = ext_rq("GET", "/api/ext/v1/digest", Some(&ext_origin()));
    b = b
        .header("cookie", &session_cookie)
        .header("authorization", format!("Bearer {token}"));
    let r = send(&app, b.body(Body::empty()).unwrap()).await;
    assert_eq!(
        r.status,
        StatusCode::UNAUTHORIZED,
        "a cookie beside a good token is refused"
    );
    let agent = format!("{}{}", secret::ACCESS, "A".repeat(43));
    let r = send(&app, ext_get("/api/ext/v1/digest", Some(&agent))).await;
    assert_eq!(
        r.status,
        StatusCode::UNAUTHORIZED,
        "an agent token is not one"
    );
    let session = cookie.split_once('=').unwrap().1.to_string();
    let r = send(&app, ext_get("/api/ext/v1/digest", Some(&session))).await;
    assert_eq!(
        r.status,
        StatusCode::UNAUTHORIZED,
        "nor is a session secret"
    );
    let forged = format!("{}{}", secret::EXT_TOKEN, "A".repeat(43));
    let r = send(&app, ext_get("/api/ext/v1/digest", Some(&forged))).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED, "nor a made-up one");
}

#[tokio::test]
async fn only_a_registered_extension_origin_may_call() {
    let rig = Rig::new();
    let app = rig.app();
    let (token, _c, _a) = connected(&rig, &app, ALL).await;
    for bad in [
        "https://evil.example",
        "chrome-extension://ponmlkjihgfedcbaponmlkjihgfedcba",
        ORIGIN,
        "null",
    ] {
        let b = ext_rq("GET", "/api/ext/v1/digest", Some(bad))
            .header("authorization", format!("Bearer {token}"));
        let r = send(&app, b.body(Body::empty()).unwrap()).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{bad}");
        assert_eq!(r.json()["error"], "bad_origin");
    }
    // the service worker may send no Origin on a GET
    let b = ext_rq("GET", "/api/ext/v1/digest", None)
        .header("authorization", format!("Bearer {token}"));
    let r = send(&app, b.body(Body::empty()).unwrap()).await;
    assert_eq!(r.status, StatusCode::NOT_IMPLEMENTED);
    // and the Host guard still applies
    let b = ext_rq("GET", "/api/ext/v1/digest", Some(&ext_origin()))
        .header("authorization", format!("Bearer {token}"));
    let mut req = b.body(Body::empty()).unwrap();
    req.headers_mut()
        .insert("host", "evil.example".parse().unwrap());
    assert_eq!(
        send(&app, req).await.status,
        StatusCode::MISDIRECTED_REQUEST
    );
}

#[tokio::test]
async fn a_token_expires_and_one_tap_brings_a_new_one() {
    let rig = Rig::new();
    let app = rig.app();
    let (token, _c, mut a) = connected(&rig, &app, ALL).await;
    rig.advance(30 * 60 * 1000);
    let r = send(&app, ext_get("/api/ext/v1/digest", Some(&token))).await;
    assert_eq!(
        r.status,
        StatusCode::NOT_IMPLEMENTED,
        "alive to the last ms"
    );
    rig.advance(1);
    let r = send(&app, ext_get("/api/ext/v1/digest", Some(&token))).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    assert_eq!(r.json()["reason"], "expired");
    // refresh: the same tap again
    let r = tap(&rig, &app, &mut a, ALL, ALL).await;
    let t = trade(&app, &code_of(&r), VERIFIER).await;
    let fresh = t.json()["access_token"].as_str().unwrap().to_string();
    assert_ne!(fresh, token);
    let r = send(&app, ext_get("/api/ext/v1/digest", Some(&fresh))).await;
    assert_eq!(r.status, StatusCode::NOT_IMPLEMENTED);
}

#[tokio::test]
async fn the_security_page_lists_and_revokes_tokens() {
    let rig = Rig::new();
    let app = rig.app();
    let (token, cookie, mut a) = connected(&rig, &app, ALL).await;
    let r = send(&app, get("/api/v1/auth/security", Some(&cookie))).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let page = r.json();
    let rows = page["extensions"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["client_id"], EXT_ID);
    assert!(leak_scan::scan_json(&page).is_empty(), "{page}");
    assert!(!r.body.contains(&token));
    let id = rows[0]["id"].as_str().unwrap().to_string();

    // a revoke needs a session
    let r = send(
        &app,
        post("/api/v1/auth/ext-tokens/revoke", &json!({"id": id}), None),
    )
    .await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    let r = send(
        &app,
        post(
            "/api/v1/auth/ext-tokens/revoke",
            &json!({"id": id}),
            Some(&cookie),
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let r = send(&app, ext_get("/api/ext/v1/digest", Some(&token))).await;
    assert_eq!(
        r.status,
        StatusCode::UNAUTHORIZED,
        "revoked takes effect at once"
    );
    let r = send(
        &app,
        post(
            "/api/v1/auth/ext-tokens/revoke",
            &json!({"id": id}),
            Some(&cookie),
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);

    // revoke all
    let r = tap(&rig, &app, &mut a, ALL, ALL).await;
    let t = trade(&app, &code_of(&r), VERIFIER).await;
    let second = t.json()["access_token"].as_str().unwrap().to_string();
    let r = send(
        &app,
        post(
            "/api/v1/auth/ext-tokens/revoke-all",
            &json!({}),
            Some(&cookie),
        ),
    )
    .await;
    assert_eq!(r.json()["revoked"], 1);
    let r = send(&app, ext_get("/api/ext/v1/digest", Some(&second))).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    let r = send(&app, get("/api/v1/auth/ext-tokens", Some(&cookie))).await;
    assert_eq!(r.json()["extensions"], json!([]));
}

#[tokio::test]
async fn a_damaged_extension_file_does_not_hide_the_security_page() {
    let rig = Rig::new();
    let app = rig.app();
    let (token, cookie, _a) = connected(&rig, &app, ALL).await;
    std::fs::write(rig.dir.join("auth").join("ext.json"), b"{ not json").unwrap();
    let r = send(&app, get("/api/v1/auth/security", Some(&cookie))).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.json()["extensions"].as_array().unwrap().len(), 0);
    // the token door still fails closed: nothing is served
    let r = send(&app, ext_get("/api/ext/v1/digest", Some(&token))).await;
    assert_eq!(r.status, StatusCode::SERVICE_UNAVAILABLE, "{}", r.body);
}

#[tokio::test]
async fn the_store_keeps_hashes_only() {
    let rig = Rig::new();
    let app = rig.app();
    let (token, _c, _a) = connected(&rig, &app, ALL).await;
    let raw = std::fs::read_to_string(rig.dir.join("auth").join("ext.json")).unwrap();
    assert!(!raw.contains(&token));
    assert!(!raw.contains("fos_xt_") && !raw.contains("fos_xc_"));
    assert!(raw.contains(&secret::hash(&token)));
}

#[tokio::test]
async fn authorize_refuses_what_flynn_did_not_register_or_tap() {
    let rig = Rig::new();
    let app = rig.app();
    let mut a = phone();
    let _ = rig.first_session(&app, &a).await;
    a.counter = 0;
    let cases = [
        (
            "client_id",
            json!("ponmlkjihgfedcbaponmlkjihgfedcba"),
            "unauthorized_client",
        ),
        (
            "redirect_uri",
            json!("https://evil.example/"),
            "invalid_request",
        ),
        ("scope", json!("capture owner"), "invalid_scope"),
        ("scope", json!(""), "invalid_scope"),
        ("code_challenge_method", json!("plain"), "invalid_request"),
    ];
    for (k, v, want) in cases {
        let mut body = authorize_fields(ALL);
        body[k] = v;
        let r = send(&app, post("/api/v1/auth/ext/authorize/begin", &body, None)).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{k}");
        assert_eq!(r.json()["error"], want, "{k}");
    }
    // a tap for digest-read cannot be finished as all three scopes
    let r = tap(&rig, &app, &mut a, "digest-read", ALL).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{}", r.body);
    // a wrong verifier burns the code
    let r = tap(&rig, &app, &mut a, ALL, ALL).await;
    let code = code_of(&r);
    let t = trade(
        &app,
        &code,
        "a-different-synthetic-verifier-of-enough-length-99",
    )
    .await;
    assert_eq!(t.json()["error"], "invalid_grant");
    let t = trade(&app, &code, VERIFIER).await;
    assert_eq!(t.json()["error"], "invalid_grant");
    // a code is not good for long
    let r = tap(&rig, &app, &mut a, ALL, ALL).await;
    rig.advance(60 * 1000 + 1);
    let t = trade(&app, &code_of(&r), VERIFIER).await;
    assert_eq!(t.json()["error"], "invalid_grant");
    // the authorize page's calls are the Portal page's own: a cross-site
    // page cannot drive them
    let req = Request::builder()
        .method("POST")
        .uri("/api/v1/auth/ext/authorize/begin")
        .header("host", HOST)
        .header("sec-fetch-site", "cross-site")
        .header("origin", "https://evil.example")
        .header("content-type", "application/json")
        .body(Body::from(authorize_fields(ALL).to_string()))
        .unwrap();
    assert_eq!(send(&app, req).await.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn with_no_extension_registered_nothing_can_connect() {
    let rig = Rig::new();
    let auth = std::sync::Arc::new(crate::PortalAuth::new(
        rig.auth_dir.clone(),
        flynnos_auth::portal_session::PortalConfig::new(rig.rp.clone()),
        std::sync::Arc::new(flynnos_auth::CounterRng::default()),
        crate::system_clock(),
        std::sync::Arc::new(|_: &str, _: &str| {}),
    ));
    let app = crate::router(rig.state().with_auth(auth));
    let r = send(
        &app,
        post(
            "/api/v1/auth/ext/authorize/begin",
            &authorize_fields(ALL),
            None,
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert_eq!(r.json()["error"], "unauthorized_client");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_authorize_answer_sent_many_times_at_once_gives_one_code() {
    let rig = Rig::new();
    let app = rig.app();
    let mut a = phone();
    let _ = rig.first_session(&app, &a).await;
    a.counter = 0;
    let begin = post(
        "/api/v1/auth/ext/authorize/begin",
        &authorize_fields(ALL),
        None,
    );
    let opts = send(&app, begin).await.json();
    let x = a.assert(&rig.rp, &challenge_of(&opts));
    let body = merge(
        authorize_fields(ALL),
        assertion_json(opts["challenge_id"].as_str().unwrap(), &x),
    );
    let all = race(&app, || {
        post("/api/v1/auth/ext/authorize/finish", &body, None)
    })
    .await;
    let won = one_winner(all, StatusCode::UNAUTHORIZED, "failed");
    assert!(secret::shaped(&code_of(&won), secret::EXT_CODE));
}
