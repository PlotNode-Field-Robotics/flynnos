//! The sign-in routes end to end through the router, with the software
//! authenticator (synthetic keys). The flows, the refusals, CSRF, the stream
//! cap, the X-Forwarded-For handling and the stamp of a Portal write.

use crate::auth::MAX_SIGNED_OUT_CALLS;
use crate::test_support::{
    COOKIE, HOST, ORIGIN, Rig, T0, assertion_json, challenge_of, get, laptop, one_winner, phone,
    post, race, read_until, rq, send,
};
use crate::{ApiState, CommandEnvelope, CommandReply, Commands, PeerAddr, router};
use axum::body::Body;
use flynnos_auth::portal_session::{DAY_MS, LinkKind, Principal, Role, Stamp};
use flynnos_webauthn::b64;
use flynnos_webauthn::synth::{Authenticator, Fmt};
use http::StatusCode;
use serde_json::{Value, json};
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tower::ServiceExt;

/// Every route that needs a session, with the method it answers to.
const GATED: &[(&str, &str)] = &[
    ("GET", "/events"),
    ("POST", "/api/v1/command"),
    ("POST", "/api/v1/upload"),
    ("POST", "/api/v1/owner/begin"),
    ("POST", "/api/v1/owner/finish"),
    ("POST", "/api/v1/owner/reveal/begin"),
    ("POST", "/api/v1/owner/reveal/finish"),
    ("POST", "/api/v1/owner/file"),
    ("GET", "/api/v1/owner/files"),
    (
        "GET",
        "/api/v1/owner/files/0000000000000000000000000000000000000000000000000000000000000000",
    ),
    ("GET", "/api/v1/items"),
    ("POST", "/api/v1/auth/reauth/begin"),
    ("POST", "/api/v1/auth/reauth/finish"),
    ("POST", "/api/v1/auth/passkeys/add/begin"),
    ("POST", "/api/v1/auth/passkeys/add/finish"),
    ("POST", "/api/v1/auth/passkeys/revoke"),
    ("POST", "/api/v1/auth/tokens/revoke"),
    ("POST", "/api/v1/auth/sessions/revoke"),
    ("POST", "/api/v1/auth/signout"),
    ("POST", "/api/v1/auth/signout-everywhere"),
    ("GET", "/api/v1/auth/passkeys"),
    ("GET", "/api/v1/auth/sessions"),
    ("GET", "/api/v1/auth/tokens"),
    ("GET", "/api/v1/auth/security"),
    ("GET", "/api/v1/auth/no-such-route"),
];

fn req_with(method: &str, path: &str, headers: &[(&str, &str)]) -> http::Request<Body> {
    let mut b = rq(method, path).header("content-type", "application/json");
    for (k, v) in headers {
        b = b.header(*k, *v);
    }
    b.body(Body::from("{}")).unwrap()
}

fn token() -> String {
    format!("fos_at_{}", "A".repeat(43))
}

// ------------------------------------------------------------- signed out

#[tokio::test]
async fn nothing_is_reachable_without_a_session() {
    let rig = Rig::new();
    let app = rig.app();
    // before anyone has enrolled, and after: the same
    for round in 0..2 {
        for (m, p) in GATED {
            let r = send(&app, req_with(m, p, &[])).await;
            assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{m} {p} round {round}");
            assert_eq!(r.headers["cache-control"], "no-store");
            assert!(r.body.contains("sign_in_required"), "{}", r.body);
        }
        if round == 0 {
            rig.first_session(&app, &phone()).await;
        }
    }
    // the open routes and nothing else
    for p in ["/api/v1/health", "/api/v1/build"] {
        assert_eq!(send(&app, get(p, None)).await.status, StatusCode::OK);
    }
}

#[tokio::test]
async fn a_forged_or_malformed_cookie_is_401() {
    let rig = Rig::new();
    let app = rig.app();
    let real = rig.first_session(&app, &phone()).await;
    let shaped_but_unknown = format!("{COOKIE}=fos_ps_{}", "Z".repeat(43));
    let tail = real.rsplit('=').next().unwrap();
    for bad in [
        shaped_but_unknown,
        format!("{COOKIE}="),
        format!("{COOKIE}=nonsense"),
        // the right value under the wrong name (no __Host- prefix)
        format!("session={tail}"),
        // the name twice: a tossed cookie
        format!("{real}; {COOKIE}=fos_ps_{}", "Y".repeat(43)),
    ] {
        let r = send(&app, get("/api/v1/auth/security", Some(&bad))).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{bad}");
    }
    // the real one still works, and a Cookie header split over two lines
    // is read as one
    assert_eq!(
        send(&app, get("/api/v1/auth/security", Some(&real)))
            .await
            .status,
        StatusCode::OK
    );
    let split = rq("GET", "/api/v1/auth/security")
        .header("cookie", "theme=dark")
        .header("cookie", &real)
        .body(Body::empty())
        .unwrap();
    assert_eq!(send(&app, split).await.status, StatusCode::OK);
}

#[tokio::test]
async fn an_agent_token_is_not_a_way_in() {
    let rig = Rig::new();
    let app = rig.app();
    let real = rig.first_session(&app, &phone()).await;
    let t = token();
    let bearer = format!("Bearer {t}");
    for (m, p) in GATED {
        // a token alone
        let r = send(&app, req_with(m, p, &[("authorization", &bearer)])).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{m} {p}");
        // a token next to a good cookie: still refused, and the reply says why
        let r = send(
            &app,
            req_with(m, p, &[("authorization", &bearer), ("cookie", &real)]),
        )
        .await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{m} {p}");
        assert!(
            r.body.contains("agent_credential_on_portal_route"),
            "{}",
            r.body
        );
        // a token in the cookie's place
        let r = send(
            &app,
            req_with(m, p, &[("cookie", &format!("{COOKIE}={t}"))]),
        )
        .await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{m} {p}");
    }
    // a Portal session secret sent as a bearer token is no better
    let secret = real.split('=').nth(1).unwrap();
    let r = send(
        &app,
        req_with(
            "GET",
            "/api/v1/auth/security",
            &[("authorization", &format!("Bearer {secret}"))],
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn an_unreadable_store_fails_closed() {
    let rig = Rig::new();
    let app = rig.app();
    let c = rig.first_session(&app, &phone()).await;
    std::fs::write(rig.auth_dir.path().join("portal.json"), "{ not json").unwrap();
    let r = send(&app, get("/api/v1/auth/security", Some(&c))).await;
    assert_eq!(r.status, StatusCode::SERVICE_UNAVAILABLE);
    let r = send(&app, get("/events", Some(&c))).await;
    assert_eq!(r.status, StatusCode::SERVICE_UNAVAILABLE);
    let r = send(&app, post("/api/v1/auth/signin/begin", &json!({}), None)).await;
    assert_eq!(r.status, StatusCode::SERVICE_UNAVAILABLE);
}

// ----------------------------------------------------------- home zone

#[tokio::test]
async fn the_security_list_names_the_home_zone_to_a_signed_in_browser_only() {
    let rig = Rig::new();
    let app = router(rig.state().with_time_zone("Europe/Berlin"));
    let out = send(&app, get("/api/v1/auth/security", None)).await;
    assert_eq!(out.status, StatusCode::UNAUTHORIZED);
    assert!(!out.body.contains("Europe/Berlin"));
    let c = rig.first_session(&app, &phone()).await;
    let sec = send(&app, get("/api/v1/auth/security", Some(&c))).await;
    assert_eq!(sec.json()["time_zone"], "Europe/Berlin");
}

// ---------------------------------------------------- enrol and sign in

#[tokio::test]
async fn enrol_then_sign_in_then_the_old_cookie_is_dropped() {
    let rig = Rig::new();
    let app = rig.app();
    let mut a = phone();

    // the options the browser gets: attestation none, UV required, the two
    // algorithms, no secret
    let link = rig.link(LinkKind::First, true);
    let b = send(
        &app,
        post("/api/v1/auth/enrol/begin", &json!({"link": link}), None),
    )
    .await;
    assert_eq!(b.status, StatusCode::OK, "{}", b.body);
    let o = b.json();
    let pk = &o["publicKey"];
    assert_eq!(pk["attestation"], "none");
    assert_eq!(pk["authenticatorSelection"]["userVerification"], "required");
    assert_eq!(pk["rp"]["id"], HOST);
    let algs: Vec<i64> = pk["pubKeyCredParams"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["alg"].as_i64().unwrap())
        .collect();
    assert_eq!(algs, vec![-7, -8]);
    assert!(!b.body.contains(&link), "the link is not echoed");
    assert_eq!(b.headers["cache-control"], "no-store");

    // finish (a second enrol from the top, with a fresh link)
    let link2 = rig.link(LinkKind::First, true);
    let r = rig.enrol(&app, &link2, &a).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    // cookie attributes
    let line = r
        .set_cookie_lines()
        .into_iter()
        .find(|l| l.starts_with("__Host-session=fos_ps_"))
        .unwrap();
    for want in [
        "Secure",
        "HttpOnly",
        "SameSite=Strict",
        "Path=/",
        "Max-Age=",
    ] {
        assert!(line.contains(want), "{line}");
    }
    assert!(!line.contains("Domain"));
    assert!(
        !r.body.contains("fos_ps_"),
        "the secret is only in the cookie"
    );
    let first = r.cookie().unwrap();
    assert_eq!(
        send(&app, get("/api/v1/auth/passkeys", Some(&first)))
            .await
            .status,
        StatusCode::OK
    );

    // sign-in options: UV required, and no credential listed (the open
    // endpoint says nothing about what is enrolled)
    let o = rig.signin_begin(&app).await;
    assert_eq!(o["publicKey"]["userVerification"], "required");
    assert_eq!(o["publicKey"]["rpId"], HOST);
    assert_eq!(o["publicKey"]["allowCredentials"], json!([]));

    // sign in again, presenting the old cookie: a new cookie, the old one dies
    rig.advance(1000);
    let s = rig.signin(&app, &mut a, Some(&first)).await;
    assert_eq!(s.status, StatusCode::OK, "{}", s.body);
    let second = s.cookie().unwrap();
    assert_ne!(first, second);
    assert_eq!(
        send(&app, get("/api/v1/auth/passkeys", Some(&first)))
            .await
            .status,
        StatusCode::UNAUTHORIZED,
        "rotation"
    );
    assert_eq!(
        send(&app, get("/api/v1/auth/passkeys", Some(&second)))
            .await
            .status,
        StatusCode::OK
    );
    assert!(rig.audit_has("signin ok"));
}

#[tokio::test]
async fn a_signin_cannot_be_replayed_and_a_wrong_key_is_one_plain_answer() {
    let rig = Rig::new();
    let app = rig.app();
    let mut a = phone();
    rig.first_session(&app, &a).await;
    let body = rig.signin_body(&app, &mut a).await;
    let ok = send(&app, post("/api/v1/auth/signin/finish", &body, None)).await;
    assert_eq!(ok.status, StatusCode::OK);
    // the same answer again, now and after the clock moved back
    for _ in 0..2 {
        let again = send(&app, post("/api/v1/auth/signin/finish", &body, None)).await;
        assert_eq!(again.status, StatusCode::UNAUTHORIZED);
        assert_eq!(again.json(), json!({"error": "failed"}));
        rig.clock
            .fetch_sub(60_000, std::sync::atomic::Ordering::SeqCst);
    }
    // an authenticator nobody enrolled
    let mut stranger = laptop();
    let r = rig.signin(&app, &mut stranger, None).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    assert_eq!(r.json(), json!({"error": "failed"}));
    assert!(rig.audit_has("signin_failed"));
    // junk
    for b in [
        json!({}),
        json!({"challenge_id": "x", "credential_id": "!", "authenticator_data": "a",
               "client_data_json": "a", "signature": "a"}),
        json!({"challenge_id": "x", "credential_id": "AA", "authenticator_data": "AA",
               "client_data_json": "AA", "signature": "AA", "extra": 1}),
    ] {
        let r = send(&app, post("/api/v1/auth/signin/finish", &b, None)).await;
        assert!(
            r.status == StatusCode::BAD_REQUEST || r.status == StatusCode::UNAUTHORIZED,
            "{} {}",
            r.status,
            r.body
        );
        assert!(r.cookie().is_none());
    }
}

#[tokio::test]
async fn the_enrol_link_is_single_use_and_a_first_link_dies_once_enrolled() {
    let rig = Rig::new();
    let app = rig.app();
    let link = rig.link(LinkKind::First, true);
    let r = rig.enrol(&app, &link, &phone()).await;
    assert_eq!(r.status, StatusCode::OK);
    // the same link again
    let b = send(
        &app,
        post("/api/v1/auth/enrol/begin", &json!({"link": link}), None),
    )
    .await;
    assert_eq!(b.status, StatusCode::BAD_REQUEST);
    assert_eq!(b.json()["error"], "bad_link");
    // junk, and a made-up link of the right shape
    for l in ["", "nope", &format!("fos_el_{}", "Q".repeat(43))] {
        let b = send(
            &app,
            post("/api/v1/auth/enrol/begin", &json!({"link": l}), None),
        )
        .await;
        assert_eq!(b.status, StatusCode::BAD_REQUEST, "{l}");
    }
    // no first link can be minted any more
    assert!(
        rig.auth
            .mint_link(
                &flynnos_auth::portal_session::OwnerPath::from_local_owner_cli(),
                LinkKind::First,
                true
            )
            .is_err()
    );
}

#[tokio::test]
async fn a_recovery_link_signs_out_other_sessions_and_revokes_old_passkeys() {
    let rig = Rig::new();
    let app = rig.app();
    let mut old = phone();
    let lost = rig.first_session(&app, &old).await;

    // recovery that keeps the other passkeys: the old one still signs in
    let keep = rig.link(LinkKind::Recovery, false);
    let new1 = laptop();
    let r = rig.enrol(&app, &keep, &new1).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(
        send(&app, get("/api/v1/auth/security", Some(&lost)))
            .await
            .status,
        StatusCode::UNAUTHORIZED,
        "every other session is out"
    );
    let page = send(
        &app,
        get("/api/v1/auth/passkeys", Some(&r.cookie().unwrap())),
    )
    .await;
    assert_eq!(page.json()["passkeys"].as_array().unwrap().len(), 2);
    assert_eq!(
        rig.signin(&app, &mut old, None).await.status,
        StatusCode::OK
    );

    // the default recovery revokes every other passkey
    let revoke = rig.link(LinkKind::Recovery, true);
    let new2 = Authenticator::ed25519(3, b"tablet-credential-id-0003");
    let r = rig.enrol(&app, &revoke, &new2).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let page = send(
        &app,
        get("/api/v1/auth/passkeys", Some(&r.cookie().unwrap())),
    )
    .await;
    assert_eq!(page.json()["passkeys"].as_array().unwrap().len(), 1);
    assert_eq!(
        rig.signin(&app, &mut old, None).await.status,
        StatusCode::UNAUTHORIZED,
        "the lost device's passkey no longer works"
    );
}

// ------------------------------------------------- re-check, add, revoke

#[tokio::test]
async fn adding_and_revoking_passkeys_needs_a_fresh_check_each_time() {
    let rig = Rig::new();
    let app = rig.app();
    let mut a = phone();
    let c = rig.first_session(&app, &a).await;
    let b = laptop();

    // no check yet: refused, nothing changed
    let r = rig.add_passkey(&app, &c, &b).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    assert_eq!(r.json()["error"], "reauth_required");

    // check, add
    let r = rig.reauth(&app, &c, &mut a).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.json()["fresh_for_s"], 120);
    let r = rig.add_passkey(&app, &c, &b).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let second_id = r.json()["passkey_id"].as_str().unwrap().to_string();
    let list = send(&app, get("/api/v1/auth/passkeys", Some(&c)))
        .await
        .json();
    assert_eq!(list["passkeys"].as_array().unwrap().len(), 2);

    // the proof was used up by the add: a revoke now needs a new check
    let revoke = |id: &str| post("/api/v1/auth/passkeys/revoke", &json!({"id": id}), Some(&c));
    let r = send(&app, revoke(&second_id)).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    assert_eq!(r.json()["error"], "reauth_required");

    // a check that is too old is no check
    assert_eq!(rig.reauth(&app, &c, &mut a).await.status, StatusCode::OK);
    rig.advance(3 * 60 * 1000);
    let r = send(&app, revoke(&second_id)).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);

    // a fresh one revokes
    assert_eq!(rig.reauth(&app, &c, &mut a).await.status, StatusCode::OK);
    let r = send(&app, revoke(&second_id)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    // single use: the same proof does not revoke twice
    let r = send(&app, revoke(&second_id)).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);

    // the last passkey is never removed by one tap
    let only = send(&app, get("/api/v1/auth/passkeys", Some(&c)))
        .await
        .json();
    let only_id = only["passkeys"][0]["id"].as_str().unwrap().to_string();
    assert_eq!(rig.reauth(&app, &c, &mut a).await.status, StatusCode::OK);
    let r = send(&app, revoke(&only_id)).await;
    assert_eq!(r.status, StatusCode::CONFLICT);
    assert_eq!(r.json()["error"], "last_passkey");

    // another session's check is not mine
    let other = rig.signin(&app, &mut a, None).await.cookie().unwrap();
    assert_eq!(
        rig.reauth(&app, &other, &mut a).await.status,
        StatusCode::OK
    );
    let r = send(
        &app,
        post(
            "/api/v1/auth/passkeys/revoke",
            &json!({"id": only_id}),
            Some(&c),
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.body);
}

#[tokio::test]
async fn revoking_an_agent_token_needs_a_fresh_check_and_lists_no_secret() {
    let rig = Rig::new();
    let app = rig.app();
    let mut a = phone();
    let c = rig.first_session(&app, &a).await;
    rig.auth_dir
        .update(|g| {
            g.grants.push(flynnos_auth::state::Grant {
                id: "0123456789ab".into(),
                client_id: "claude-web".into(),
                label: "main".into(),
                agent: "remote-claude.work".into(),
                scopes: flynnos_auth::ScopeSet::full_agent(),
                resource: "https://mcp.example.test/mcp".into(),
                created: T0,
                ends: i64::MAX,
                last_used: T0,
                approved_by: "pin".into(),
                refresh: flynnos_auth::state::Refresh {
                    hash: "aa".repeat(32),
                    expires: T0 + 1000,
                    generation: 1,
                    prev_hash: None,
                    rotated_at: 0,
                    grace_used: 0,
                    retired: vec![],
                },
                access: vec![],
                revoked: None,
            })
        })
        .unwrap();
    let toks = send(&app, get("/api/v1/auth/tokens", Some(&c))).await;
    assert_eq!(toks.status, StatusCode::OK);
    assert_eq!(toks.json()["tokens"][0]["agent"], "remote-claude.work");
    assert!(!toks.body.contains("aaaa"), "no hash in the page");
    let sec = send(&app, get("/api/v1/auth/security", Some(&c)))
        .await
        .json();
    assert_eq!(sec["tokens"].as_array().unwrap().len(), 1);
    assert_eq!(sec["sessions"][0]["current"], true);

    let revoke = |id: &str| post("/api/v1/auth/tokens/revoke", &json!({"id": id}), Some(&c));
    assert_eq!(
        send(&app, revoke("0123456789ab")).await.status,
        StatusCode::FORBIDDEN,
        "no fresh check"
    );
    assert_eq!(rig.reauth(&app, &c, &mut a).await.status, StatusCode::OK);
    assert_eq!(
        send(&app, revoke("ffffffffffff")).await.status,
        StatusCode::NOT_FOUND,
        "no such live grant (and the check is used up)"
    );
    assert_eq!(rig.reauth(&app, &c, &mut a).await.status, StatusCode::OK);
    assert_eq!(
        send(&app, revoke("0123456789ab")).await.status,
        StatusCode::OK
    );
    let toks = send(&app, get("/api/v1/auth/tokens", Some(&c)))
        .await
        .json();
    assert!(toks["tokens"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn sign_out_and_sign_out_everywhere() {
    let rig = Rig::new();
    let app = rig.app();
    let mut a = phone();
    let one = rig.first_session(&app, &a).await;
    let two = rig.signin(&app, &mut a, None).await.cookie().unwrap();
    let three = rig.signin(&app, &mut a, None).await.cookie().unwrap();

    let sessions = send(&app, get("/api/v1/auth/sessions", Some(&one)))
        .await
        .json();
    assert_eq!(sessions["sessions"].as_array().unwrap().len(), 3);

    // end one session by its listed id (a cookie is enough)
    let id_of_two = {
        let rows = sessions["sessions"].as_array().unwrap();
        rows.iter().find(|r| r["current"] == false).unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let r = send(
        &app,
        post(
            "/api/v1/auth/sessions/revoke",
            &json!({"id": id_of_two}),
            Some(&one),
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    let alive = |c: &str| {
        let r = get("/api/v1/auth/sessions", Some(c));
        let app = app.clone();
        async move { send(&app, r).await.status == StatusCode::OK }
    };
    assert_eq!(
        [alive(&two).await, alive(&three).await]
            .iter()
            .filter(|x| **x)
            .count(),
        1,
        "exactly one of the others ended"
    );

    // sign out: this cookie ends and the browser is told to drop it
    let r = send(&app, post("/api/v1/auth/signout", &json!({}), Some(&one))).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(
        r.set_cookie_lines()
            .iter()
            .any(|l| l.starts_with("__Host-session=;") && l.contains("Max-Age=0"))
    );
    assert!(!alive(&one).await);

    // everywhere: whatever is left
    let left = if alive(&two).await { two } else { three };
    let r = send(
        &app,
        post("/api/v1/auth/signout-everywhere", &json!({}), Some(&left)),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(!alive(&left).await);
}

#[tokio::test]
async fn an_idle_session_ends_and_a_busy_one_is_renewed() {
    let rig = Rig::new();
    let app = rig.app();
    let c = rig.first_session(&app, &phone()).await;
    // an hour later the cookie is re-sent (the session slides)
    rig.advance(61 * 60 * 1000);
    let r = send(&app, get("/api/v1/auth/security", Some(&c))).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(
        r.set_cookie_lines()
            .iter()
            .any(|l| l.starts_with("__Host-session=fos_ps_") && l.contains("SameSite=Strict")),
        "{:?}",
        r.set_cookie_lines()
    );
    // 29 days on: still fine; 31 days idle: gone
    rig.advance(29 * DAY_MS);
    assert_eq!(
        send(&app, get("/api/v1/auth/security", Some(&c)))
            .await
            .status,
        StatusCode::OK
    );
    rig.advance(31 * DAY_MS);
    assert_eq!(
        send(&app, get("/api/v1/auth/security", Some(&c)))
            .await
            .status,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn the_clock_stepping_back_does_not_age_or_revive_anything() {
    let rig = Rig::new();
    let app = rig.app();
    let c = rig.first_session(&app, &phone()).await;
    rig.advance(5 * DAY_MS);
    assert_eq!(
        send(&app, get("/api/v1/auth/security", Some(&c)))
            .await
            .status,
        StatusCode::OK
    );
    // a wall clock that jumps back a year: the session is neither younger
    // than it is nor broken
    rig.clock
        .fetch_sub(365 * DAY_MS, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(
        send(&app, get("/api/v1/auth/security", Some(&c)))
            .await
            .status,
        StatusCode::OK
    );
    assert_eq!(
        send(&app, post("/api/v1/auth/signin/begin", &json!({}), None))
            .await
            .status,
        StatusCode::OK
    );
}

/// The wall clock jumps a day ahead and is put right.
fn jump_a_day_ahead_and_back(rig: &Rig) {
    rig.advance(DAY_MS);
    rig.auth.now_ms();
    rig.advance(-DAY_MS);
}

fn let_time_pass(rig: &Rig, ms: i64) {
    rig.advance(ms);
    rig.mono.fetch_add(ms, std::sync::atomic::Ordering::SeqCst);
}

#[tokio::test]
async fn a_sign_in_challenge_still_expires_after_the_clock_jumped_ahead_and_back() {
    let rig = Rig::new();
    let app = rig.app();
    let mut a = phone();
    rig.first_session(&app, &a).await;
    jump_a_day_ahead_and_back(&rig);
    let late = rig.signin_body(&app, &mut a).await;
    let_time_pass(&rig, 10 * 60 * 1000);
    let r = send(&app, post("/api/v1/auth/signin/finish", &late, None)).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{}", r.body);
    // a prompt answer is still accepted
    let r = rig.signin(&app, &mut a, None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
}

#[tokio::test]
async fn an_idle_session_still_ends_after_the_clock_jumped_ahead_and_back() {
    let rig = Rig::new();
    let app = rig.app();
    jump_a_day_ahead_and_back(&rig);
    let c = rig.first_session(&app, &phone()).await;
    // the wall clock is stuck in the past from here on: only real time passes
    rig.mono
        .fetch_add(30 * DAY_MS + 1000, std::sync::atomic::Ordering::SeqCst);
    let r = send(&app, get("/api/v1/auth/security", Some(&c))).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
}

#[test]
fn portal_time_never_goes_back_and_never_stands_still() {
    let rig = Rig::new();
    assert_eq!(rig.auth.now_ms(), T0);
    jump_a_day_ahead_and_back(&rig);
    let high = rig.auth.now_ms();
    assert_eq!(high, T0 + DAY_MS);
    let_time_pass(&rig, 1);
    assert_eq!(rig.auth.now_ms(), high + 1);
    // back a year: time still moves on by what really passed
    rig.advance(-365 * DAY_MS);
    let_time_pass(&rig, 5000);
    assert_eq!(rig.auth.now_ms(), high + 5001);
    // the wall clock ahead again: it leads
    rig.advance(400 * DAY_MS);
    assert_eq!(rig.auth.now_ms(), T0 + 35 * DAY_MS + 5001);
}

// ------------------------------------------------------ odd labels (FT-1513)

#[tokio::test]
async fn a_token_shaped_passkey_name_is_refused_and_the_security_page_still_works() {
    let rig = Rig::new();
    let app = rig.app();
    let mut a = phone();
    let c = rig.first_session(&app, &a).await;
    assert_eq!(rig.reauth(&app, &c, &mut a).await.status, StatusCode::OK);
    let begin = "/api/v1/auth/passkeys/add/begin";
    let opts = send(&app, post(begin, &json!({}), Some(&c))).await.json();
    let new = laptop().register(&rig.rp, &challenge_of(&opts), Fmt::None);
    let r = send(
        &app,
        post(
            "/api/v1/auth/passkeys/add/finish",
            &json!({
                "challenge_id": opts["challenge_id"],
                "client_data_json": b64::encode(&new.client_data_json),
                "attestation_object": b64::encode(&new.attestation_object),
                "label": "Work-iPhone-17-Pro-Max-spare-passkey",
            }),
            Some(&c),
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.body);
    assert_eq!(r.json()["error"], "bad_label");
    let sec = send(&app, get("/api/v1/auth/security", Some(&c))).await;
    assert_eq!(sec.status, StatusCode::OK, "{}", sec.body);
    assert_eq!(sec.json()["passkeys"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn a_token_shaped_name_already_stored_is_hidden_and_the_lists_still_open() {
    let rig = Rig::new();
    let app = rig.app();
    let c = rig.first_session(&app, &phone()).await;
    let name = "Work-iPhone-17-Pro-Max-spare-passkey";
    // stored before such names were refused
    flynnos_auth::portal_session::PortalStore::new(rig.auth_dir.clone())
        .update(|st| st.passkeys[0].label = name.into())
        .unwrap();
    for list in ["security", "passkeys", "sessions"] {
        let r = send(&app, get(&format!("/api/v1/auth/{list}"), Some(&c))).await;
        assert_eq!(r.status, StatusCode::OK, "{list}: {}", r.body);
        assert!(!r.body.contains(name), "{list}: {}", r.body);
        assert!(r.body.contains("[hidden]"), "{list}: {}", r.body);
    }
    // the row keeps the id a revoke needs, and the log says where, not what
    let v = send(&app, get("/api/v1/auth/passkeys", Some(&c)))
        .await
        .json();
    assert!(!v["passkeys"][0]["id"].as_str().unwrap().is_empty());
    assert!(rig.audit_has("list_field_hidden $.passkeys[0].label"));
    assert!(!rig.audit_has(name));
}

// ---------------------------------------------------------------- CSRF

#[tokio::test]
async fn a_cross_site_post_is_refused_and_does_nothing() {
    let rig = Rig::new();
    let app = rig.app();
    let mut a = phone();
    let c = rig.first_session(&app, &a).await;
    let evil = |path: &str, extra: &[(&str, &str)]| {
        let mut b = http::Request::builder()
            .method("POST")
            .uri(path)
            .header("host", HOST)
            .header("cookie", &c)
            .header("content-type", "application/json")
            .extension(PeerAddr(IpAddr::from([127, 0, 0, 1])));
        for (k, v) in extra {
            b = b.header(*k, *v);
        }
        b.body(Body::from("{}")).unwrap()
    };
    for path in [
        "/api/v1/auth/signout",
        "/api/v1/auth/signout-everywhere",
        "/api/v1/auth/signin/begin",
        "/api/v1/auth/enrol/begin",
        "/api/v1/auth/passkeys/revoke",
        "/api/v1/command",
    ] {
        for extra in [
            vec![
                ("sec-fetch-site", "cross-site"),
                ("origin", "https://evil.example"),
            ],
            vec![("sec-fetch-site", "same-site"), ("origin", ORIGIN)],
            vec![("origin", "https://evil.example")],
            vec![],
        ] {
            let r = send(&app, evil(path, &extra)).await;
            assert_eq!(r.status, StatusCode::FORBIDDEN, "{path} {extra:?}");
        }
    }
    // nothing happened: the session lives and a fresh check still works
    assert_eq!(rig.reauth(&app, &c, &mut a).await.status, StatusCode::OK);
    // and a form post is not JSON, so it is not read at all
    let form = rq("POST", "/api/v1/auth/signin/begin")
        .header("content-type", "application/x-www-form-urlencoded")
        .body(Body::from("a=b"))
        .unwrap();
    // begin takes no body, so it answers; the routes that read one refuse it
    assert_eq!(send(&app, form).await.status, StatusCode::OK);
    let form = rq("POST", "/api/v1/auth/enrol/begin")
        .header("content-type", "text/plain")
        .body(Body::from("{}"))
        .unwrap();
    assert_eq!(
        send(&app, form).await.status,
        StatusCode::UNSUPPORTED_MEDIA_TYPE
    );
    let big = rq("POST", "/api/v1/auth/enrol/begin")
        .header("content-type", "application/json")
        .body(Body::from(" ".repeat(20 * 1024)))
        .unwrap();
    assert_eq!(send(&app, big).await.status, StatusCode::PAYLOAD_TOO_LARGE);
}

// ----------------------------------------------------- the stream caps

fn events(cookie: &str) -> http::Request<Body> {
    rq("GET", "/events")
        .header("cookie", cookie)
        .body(Body::empty())
        .unwrap()
}

#[tokio::test]
async fn one_session_cannot_use_up_the_streams() {
    let rig = Rig::new();
    let app = router(rig.state().with_session_stream_cap(2));
    let mut a = phone();
    let one = rig.first_session(&app, &a).await;
    let two = rig.signin(&app, &mut a, None).await.cookie().unwrap();

    let s1 = app.clone().oneshot(events(&one)).await.unwrap();
    let s2 = app.clone().oneshot(events(&one)).await.unwrap();
    assert_eq!(s1.status(), StatusCode::OK);
    assert_eq!(s2.status(), StatusCode::OK);
    let r = send(&app, events(&one)).await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS, "{}", r.body);
    assert!(r.body.contains("too_many_streams_for_session"));
    // another session is not shut out
    let other = app.clone().oneshot(events(&two)).await.unwrap();
    assert_eq!(other.status(), StatusCode::OK);
    // closing one gives the place back
    drop(s1);
    let mut again = None;
    for _ in 0..50 {
        let r = app.clone().oneshot(events(&one)).await.unwrap();
        if r.status() == StatusCode::OK {
            again = Some(r);
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(again.is_some(), "the slot was never given back");
    drop((s2, other));
}

#[tokio::test]
async fn a_stream_ends_when_its_session_is_signed_out() {
    let rig = Rig::new();
    let app = router(rig.state().with_stream_recheck(Duration::from_millis(50)));
    let c = rig.first_session(&app, &phone()).await;
    let r = app.clone().oneshot(events(&c)).await.unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let mut body = r.into_body();
    let out = send(&app, post("/api/v1/auth/signout", &json!({}), Some(&c))).await;
    assert_eq!(out.status, StatusCode::OK);
    let ended = tokio::time::timeout(Duration::from_secs(10), async {
        use http_body_util::BodyExt;
        while body.frame().await.is_some() {}
    })
    .await;
    assert!(ended.is_ok(), "the stream outlived its session");
}

#[tokio::test]
async fn the_stream_needs_a_session() {
    let rig = Rig::new();
    let app = rig.app();
    assert_eq!(
        send(&app, get("/events", None)).await.status,
        StatusCode::UNAUTHORIZED
    );
    let c = rig.first_session(&app, &phone()).await;
    let r = app.clone().oneshot(events(&c)).await.unwrap();
    let mut body = r.into_body();
    rig.hub.publish("FT", "FT-9", 9);
    let got = read_until(&mut body, "FT-9").await;
    assert!(got.contains("event: changed"));
}

// ------------------------------------------- the client address (FT-454)

#[tokio::test]
async fn the_rate_limit_key_is_the_real_client_address() {
    let rig = Rig::with_cfg(|c| {
        c.per_addr_burst = 3;
        c.per_addr_per_min = 1;
    });
    let app = rig.app();
    let begin = |peer: [u8; 4], xff: &[&str]| {
        let mut b = rq("POST", "/api/v1/auth/signin/begin")
            .header("content-type", "application/json")
            .extension(PeerAddr(IpAddr::from(peer)));
        for x in xff {
            b = b.header("x-forwarded-for", *x);
        }
        b.body(Body::from("{}")).unwrap()
    };
    // behind Caddy (loopback peer): each real client has its own bucket
    for _ in 0..3 {
        assert_eq!(
            send(&app, begin([127, 0, 0, 1], &["203.0.113.1"]))
                .await
                .status,
            StatusCode::OK
        );
    }
    let r = send(&app, begin([127, 0, 0, 1], &["203.0.113.1"])).await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(r.headers.contains_key("retry-after"));
    assert_eq!(
        send(&app, begin([127, 0, 0, 1], &["203.0.113.2"]))
            .await
            .status,
        StatusCode::OK,
        "another client has its own bucket"
    );
    // an earlier entry the client made up changes nothing: the last wins
    let r = send(&app, begin([127, 0, 0, 1], &["198.51.100.77, 203.0.113.1"])).await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS);
    // several header lines are one list, in order
    let r = send(
        &app,
        begin([127, 0, 0, 1], &["198.51.100.78", "203.0.113.1"]),
    )
    .await;
    assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS);
    // junk in the header: the proxy's own address, one bucket
    for _ in 0..3 {
        send(&app, begin([127, 0, 0, 1], &["not an address"])).await;
    }
    assert_eq!(
        send(&app, begin([127, 0, 0, 1], &["also junk"]))
            .await
            .status,
        StatusCode::TOO_MANY_REQUESTS
    );
    // a peer that is not the proxy cannot pick its own key
    for n in 0..3 {
        let who = format!("198.51.100.{}", 100 + n);
        assert_eq!(
            send(&app, begin([192, 0, 2, 7], &[&who])).await.status,
            StatusCode::OK
        );
    }
    let r = send(&app, begin([192, 0, 2, 7], &["198.51.100.200"])).await;
    assert_eq!(
        r.status,
        StatusCode::TOO_MANY_REQUESTS,
        "its header was ignored"
    );
    // a request with no peer at all is treated the same way
    let nopeer = http::Request::builder()
        .method("POST")
        .uri("/api/v1/auth/signin/begin")
        .header("host", HOST)
        .header("origin", ORIGIN)
        .header("sec-fetch-site", "same-origin")
        .header("content-type", "application/json")
        .header("x-forwarded-for", "203.0.113.50")
        .body(Body::from("{}"))
        .unwrap();
    assert_eq!(send(&app, nopeer).await.status, StatusCode::OK);
}

// ------------------------------------------------------ who wrote it

/// What a runner saw: writer, role, self-reported name, session.
type Seen = (String, Role, Option<String>, String);

struct Capture(Mutex<Vec<Seen>>);

impl Commands for Capture {
    fn run(&self, who: &Stamp, env: CommandEnvelope) -> CommandReply {
        let session = match who.principal() {
            Principal::Portal(p) => p.session_id().to_string(),
            Principal::Agent(_) => "agent".into(),
        };
        self.0.lock().unwrap().push((
            who.writer_name().to_string(),
            who.role(),
            who.self_reported().map(str::to_string),
            session,
        ));
        CommandReply {
            status: StatusCode::OK,
            body: json!({"ok": true, "ops": env.ops.len()}),
        }
    }
}

#[tokio::test]
async fn portal_writes_are_stamped_flynn_and_no_request_can_say_otherwise() {
    let rig = Rig::new();
    let cap = Arc::new(Capture(Mutex::new(Vec::new())));
    let app = router(rig.state().with_commands(cap.clone()));
    let c = rig.first_session(&app, &phone()).await;
    let page = send(&app, get("/api/v1/auth/sessions", Some(&c)))
        .await
        .json();
    let my_session = page["sessions"][0]["id"].as_str().unwrap().to_string();

    let env = r#"{"v":1,"mode":"plan","ops":[{"op":"capture","subject":"x"}],"idempotency_key":"k-12345678"}"#;
    let cmd = |extra: &[(&str, &str)], body: &str| {
        let mut b = rq("POST", "/api/v1/command")
            .header("cookie", &c)
            .header("content-type", "application/json");
        for (k, v) in extra {
            b = b.header(*k, *v);
        }
        b.body(Body::from(body.to_string())).unwrap()
    };
    // headers that try to name a writer, an agent or an owner
    let r = send(
        &app,
        cmd(
            &[
                ("x-flynn-agent", "claude"),
                ("x-agent", "claude"),
                ("x-actor", "owner"),
                ("x-forwarded-user", "owner"),
                ("remote-user", "owner"),
            ],
            env,
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    // body fields that try the same are refused as unknown
    for field in [
        "agent",
        "actor",
        "role",
        "who",
        "session",
        "principal",
        "writer",
    ] {
        let body = env.replace("\"v\":1", &format!("\"v\":1,\"{field}\":\"owner\""));
        let r = send(&app, cmd(&[], &body)).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{field}");
        assert!(r.body.contains("bad_envelope"));
    }
    // an agent token cannot run a command, and a signed-out caller reaches nothing
    let t = format!("Bearer {}", token());
    let r = send(&app, cmd(&[("authorization", &t)], env)).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    let r = send(
        &app,
        rq("POST", "/api/v1/command")
            .header("content-type", "application/json")
            .body(Body::from(env))
            .unwrap(),
    )
    .await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);

    let seen = cap.0.lock().unwrap().clone();
    assert_eq!(seen.len(), 1, "only the one real call ran");
    assert_eq!(seen[0].0, "flynn");
    assert_eq!(seen[0].1, Role::Human);
    assert_eq!(seen[0].2, None, "nothing the caller said is kept");
    assert_eq!(seen[0].3, my_session, "bound to the session that asked");
}

// --------------------------------------------------- not configured

#[tokio::test]
async fn without_a_sign_in_service_nobody_gets_in_and_the_open_routes_say_so() {
    let rig = Rig::new();
    // the gate is DenyAll and no auth service is wired
    let app = router(
        ApiState::new(
            Arc::new(crate::DenyAll),
            Arc::clone(&rig.hub),
            crate::BuildInfo {
                server: "t".into(),
                web_dir: None,
            },
            tokio_util::sync::CancellationToken::new(),
        )
        .with_hosts(&[HOST.to_string()], 8791),
    );
    for (m, p) in GATED {
        assert_eq!(
            send(&app, req_with(m, p, &[])).await.status,
            StatusCode::UNAUTHORIZED,
            "{m} {p}"
        );
    }
    let r = send(&app, post("/api/v1/auth/signin/begin", &json!({}), None)).await;
    assert_eq!(r.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(r.json()["error"], "sign_in_not_configured");
    let _: Value = r.json();
}

// ------------------------------------------------- hardening (follow-up)

fn cookie_headers(c: &str) -> http::HeaderMap {
    let mut h = http::HeaderMap::new();
    h.insert("cookie", c.parse().unwrap());
    h
}

#[tokio::test]
async fn sign_in_options_name_no_credential_and_enrol_wants_discoverable_keys() {
    let rig = Rig::new();
    let app = rig.app();
    // nobody enrolled yet: an empty list, UV required
    let before = rig.signin_begin(&app).await;
    assert_eq!(before["publicKey"]["allowCredentials"], json!([]));
    assert_eq!(before["publicKey"]["userVerification"], "required");
    // the enrol options ask for a discoverable key
    let link = rig.link(LinkKind::First, true);
    let b = send(
        &app,
        post("/api/v1/auth/enrol/begin", &json!({"link": link}), None),
    )
    .await;
    assert_eq!(b.status, StatusCode::OK, "{}", b.body);
    let opts = b.json();
    let sel = &opts["publicKey"]["authenticatorSelection"];
    assert_eq!(sel["residentKey"], "required");
    assert_eq!(sel["requireResidentKey"], true);
    assert_eq!(sel["userVerification"], "required");

    // one enrolled: the open sign-in answer is the same shape, no id in it
    let mut a = phone();
    let c = rig.first_session(&app, &a).await;
    let after = rig.signin_begin(&app).await;
    assert_eq!(after["publicKey"]["allowCredentials"], json!([]));
    let id = flynnos_webauthn::b64::encode(b"phone-credential-id-0001");
    let (b_text, a_text) = (before.to_string(), after.to_string());
    assert!(!b_text.contains(&id) && !a_text.contains(&id));
    // a signed-in re-check may list the credentials: it is not an open door
    let r = send(
        &app,
        post("/api/v1/auth/reauth/begin", &json!({}), Some(&c)),
    )
    .await;
    assert_eq!(
        r.json()["publicKey"]["allowCredentials"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    // and the empty-list sign-in still signs in (the answer names its key)
    let s = rig.signin(&app, &mut a, None).await;
    assert_eq!(s.status, StatusCode::OK, "{}", s.body);
}

#[tokio::test]
async fn a_peek_does_not_slide_the_session_but_a_check_does() {
    use crate::Gate;
    let rig = Rig::new();
    let app = rig.app();
    let c = rig.first_session(&app, &phone()).await;
    let h = cookie_headers(&c);

    // an hour on, a stream's peek: valid, no renewing cookie, nothing written
    rig.advance(61 * 60 * 1000);
    let seen = rig.auth.peek(&h).unwrap();
    assert!(seen.set_cookie.is_none());
    // 30 days after the sign-in (the idle limit) the peek never kept it alive
    rig.advance(30 * DAY_MS - 61 * 60 * 1000 + 1000);
    assert!(rig.auth.peek(&h).is_err(), "a peek must not touch");

    // the same walk with a real request in between keeps it
    let rig = Rig::new();
    let app = rig.app();
    let c = rig.first_session(&app, &phone()).await;
    let h = cookie_headers(&c);
    rig.advance(61 * 60 * 1000);
    let used = rig.auth.check(&h).unwrap();
    assert!(used.set_cookie.is_some(), "a check slides and renews");
    rig.advance(30 * DAY_MS - 61 * 60 * 1000 + 1000);
    assert!(rig.auth.peek(&h).is_ok());
}

#[tokio::test]
async fn a_stream_does_not_keep_its_session_alive() {
    use crate::Gate;
    let rig = Rig::new();
    let app = router(rig.state().with_stream_recheck(Duration::from_millis(20)));
    let c = rig.first_session(&app, &phone()).await;
    let h = cookie_headers(&c);
    rig.advance(2 * 60 * 60 * 1000);
    let r = app
        .clone()
        .oneshot(
            rq("GET", "/events")
                .header("cookie", &c)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    // opening the stream touched the session (last seen: now). An hour on,
    // several rechecks run; none of them may slide the idle limit
    rig.advance(61 * 60 * 1000);
    tokio::time::sleep(Duration::from_millis(250)).await;
    // just past last-seen + 30 days (the expiry test is strict)
    rig.advance(30 * DAY_MS - 61 * 60 * 1000 + 1000);
    assert!(
        rig.auth.peek(&h).is_err(),
        "the stream's checks must not slide the idle limit"
    );
    drop(r);
}

#[tokio::test]
async fn the_absolute_limit_ends_a_busy_session_and_the_daemon_default_is_90_days() {
    let rig = Rig::with_cfg(|c| c.absolute_ms = Some(10 * DAY_MS));
    let app = rig.app();
    let c = rig.first_session(&app, &phone()).await;
    let status = |c: String| {
        let app = app.clone();
        async move {
            send(&app, get("/api/v1/auth/security", Some(&c)))
                .await
                .status
        }
    };
    rig.advance(5 * DAY_MS);
    assert_eq!(status(c.clone()).await, StatusCode::OK);
    rig.advance(4 * DAY_MS);
    assert_eq!(status(c.clone()).await, StatusCode::OK);
    // used two days ago, nowhere near idle, but past its absolute age
    rig.advance(2 * DAY_MS);
    assert_eq!(status(c).await, StatusCode::UNAUTHORIZED);

    // what the daemon builds: 90 days (a suggestion)
    let r2 = Rig::new();
    let daemon =
        crate::PortalAuth::for_host(r2.auth_dir.clone(), HOST, Arc::new(|_: &str, _: &str| {}))
            .unwrap();
    assert_eq!(daemon.absolute_ms(), Some(90 * DAY_MS));
}

#[tokio::test]
async fn revoking_your_own_session_clears_the_cookie() {
    let rig = Rig::new();
    let app = rig.app();
    let mut a = phone();
    let one = rig.first_session(&app, &a).await;
    let _two = rig.signin(&app, &mut a, None).await.cookie().unwrap();
    let sessions = send(&app, get("/api/v1/auth/sessions", Some(&one)))
        .await
        .json();
    let rows = sessions["sessions"].as_array().unwrap();
    let id_of = |current: bool| {
        rows.iter().find(|r| r["current"] == current).unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let revoke = |id: String, cookie: String| {
        let app = app.clone();
        async move {
            send(
                &app,
                post(
                    "/api/v1/auth/sessions/revoke",
                    &json!({"id": id}),
                    Some(&cookie),
                ),
            )
            .await
        }
    };
    let clears = |r: &crate::test_support::Resp| {
        r.set_cookie_lines()
            .iter()
            .any(|l| l.starts_with("__Host-session=;") && l.contains("Max-Age=0"))
    };
    // ending another session leaves this browser's cookie alone
    let r = revoke(id_of(false), one.clone()).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(!clears(&r), "{:?}", r.set_cookie_lines());
    // ending this one tells the browser to drop it
    let r = revoke(id_of(true), one.clone()).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(clears(&r), "{:?}", r.set_cookie_lines());
    assert_eq!(
        send(&app, get("/api/v1/auth/security", Some(&one)))
            .await
            .status,
        StatusCode::UNAUTHORIZED
    );
}

/// FT-1476: sign-in work waits for the auth dir's lock off the async threads,
/// so a held lock (a slow card, the owner CLI) does not stall everything else.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_auth_lock_does_not_stall_the_server() {
    use std::sync::mpsc::channel;

    let rig = Rig::new();
    let app = rig.app();
    let token_body = json!({
        "grant_type": "authorization_code",
        "code": "synthetic",
        "code_verifier": "synthetic",
        "redirect_uri": "synthetic",
        "client_id": "synthetic",
    });
    let signin = || post("/api/v1/auth/signin/begin", &json!({}), None);
    // the extension's token route, as the extension calls it: no Origin
    let token = || {
        http::Request::builder()
            .method("POST")
            .uri("/api/ext/v1/token")
            .header("host", HOST)
            .header("content-type", "application/json")
            .extension(PeerAddr(IpAddr::from([127, 0, 0, 1])))
            .body(Body::from(token_body.to_string()))
            .unwrap()
    };
    // two of each: as many as there are workers
    for reqs in [[signin(), signin()], [token(), token()]] {
        let (held_tx, held_rx) = channel();
        let (release_tx, release_rx) = channel::<()>();
        let dir = rig.auth_dir.clone();
        let holder = std::thread::spawn(move || {
            dir.update_file("held.json", |_| {
                held_tx.send(()).unwrap();
                // lets go by itself, so a failure cannot hang the test
                let _ = release_rx.recv_timeout(Duration::from_secs(10));
                Ok(((), None))
            })
            .unwrap();
        });
        held_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        let waiting = reqs.map(|r| {
            let app = app.clone();
            tokio::spawn(async move { send(&app, r).await.status })
        });
        std::thread::sleep(Duration::from_millis(200));
        let (ok_tx, ok_rx) = channel();
        let a = app.clone();
        tokio::spawn(async move {
            let _ = ok_tx.send(send(&a, get("/api/v1/health", None)).await.status);
        });
        // a std wait: it does not depend on a free worker to run its timer
        let health = ok_rx.recv_timeout(Duration::from_secs(2));
        release_tx.send(()).unwrap();
        holder.join().unwrap();
        assert_eq!(health, Ok(StatusCode::OK), "the workers were stalled");
        for w in waiting {
            let status = tokio::time::timeout(Duration::from_secs(10), w)
                .await
                .expect("no deadlock")
                .unwrap();
            assert!(
                status == StatusCode::OK || status == StatusCode::BAD_REQUEST,
                "{status}"
            );
        }
    }
}

/// The burn of a sign-in challenge stays one step when the calls run side by
/// side on the blocking pool: one answer sent eight times signs in once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_answer_sent_many_times_at_once_signs_in_once() {
    let rig = Rig::new();
    let app = rig.app();
    let mut key = phone();
    rig.first_session(&app, &key).await;
    let body = rig.signin_body(&app, &mut key).await;
    let calls: Vec<_> = (0..8)
        .map(|_| {
            let (app, body) = (app.clone(), body.clone());
            tokio::spawn(async move {
                send(&app, post("/api/v1/auth/signin/finish", &body, None))
                    .await
                    .status
            })
        })
        .collect();
    let mut ok = 0;
    for c in calls {
        let status = tokio::time::timeout(Duration::from_secs(20), c)
            .await
            .expect("no deadlock")
            .unwrap();
        match status {
            StatusCode::OK => ok += 1,
            s => assert_eq!(s, StatusCode::UNAUTHORIZED),
        }
    }
    assert_eq!(ok, 1);
}

/// How many passkeys the signed-in security page lists.
async fn passkey_count(app: &axum::Router, cookie: &str) -> usize {
    let r = send(app, get("/api/v1/auth/passkeys", Some(cookie))).await;
    r.json()["passkeys"].as_array().unwrap().len()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_enrol_answer_sent_many_times_at_once_enrols_once() {
    let rig = Rig::new();
    let app = rig.app();
    let link = rig.link(LinkKind::First, true);
    let begin = json!({"link": link});
    let opts = send(&app, post("/api/v1/auth/enrol/begin", &begin, None))
        .await
        .json();
    let r = phone().register(&rig.rp, &challenge_of(&opts), Fmt::None);
    let body = json!({
        "link": link,
        "challenge_id": opts["challenge_id"],
        "client_data_json": b64::encode(&r.client_data_json),
        "attestation_object": b64::encode(&r.attestation_object),
    });
    let all = race(&app, || post("/api/v1/auth/enrol/finish", &body, None)).await;
    let won = one_winner(all, StatusCode::BAD_REQUEST, "bad_link");
    assert_eq!(passkey_count(&app, &won.cookie().unwrap()).await, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_reauth_answer_sent_many_times_at_once_passes_once() {
    let rig = Rig::new();
    let app = rig.app();
    let mut key = phone();
    let c = rig.first_session(&app, &key).await;
    let begin = post("/api/v1/auth/reauth/begin", &json!({}), Some(&c));
    let opts = send(&app, begin).await.json();
    let x = key.assert(&rig.rp, &challenge_of(&opts));
    let body = assertion_json(opts["challenge_id"].as_str().unwrap(), &x);
    let all = race(&app, || post("/api/v1/auth/reauth/finish", &body, Some(&c))).await;
    one_winner(all, StatusCode::UNAUTHORIZED, "failed");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_new_passkey_answer_sent_many_times_at_once_adds_once() {
    let rig = Rig::new();
    let app = rig.app();
    let mut key = phone();
    let c = rig.first_session(&app, &key).await;
    assert_eq!(rig.reauth(&app, &c, &mut key).await.status, StatusCode::OK);
    let begin = post("/api/v1/auth/passkeys/add/begin", &json!({}), Some(&c));
    let opts = send(&app, begin).await.json();
    let r = laptop().register(&rig.rp, &challenge_of(&opts), Fmt::None);
    let body = json!({
        "challenge_id": opts["challenge_id"],
        "client_data_json": b64::encode(&r.client_data_json),
        "attestation_object": b64::encode(&r.attestation_object),
    });
    let all = race(&app, || {
        post("/api/v1/auth/passkeys/add/finish", &body, Some(&c))
    })
    .await;
    // the losers find the fresh check already used up
    one_winner(all, StatusCode::FORBIDDEN, "reauth_required");
    assert_eq!(passkey_count(&app, &c).await, 2);
}

/// FT-1790: signed-out calls stuck on a held lock take only their own slots.
/// The next one is refused when its wait runs out, a signed-in one is not, and
/// the slots come back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn signed_out_calls_are_capped_and_signed_in_ones_are_not() {
    use std::sync::mpsc::channel;

    let rig = Rig::new();
    let app = rig.app();
    let cookie = rig.first_session(&app, &phone()).await;
    let signin = || post("/api/v1/auth/signin/begin", &json!({}), None);
    // a short wait for a slot, so the refusals come quickly
    rig.auth
        .signed_out_wait_ms
        .store(200, std::sync::atomic::Ordering::Relaxed);

    let (held_tx, held_rx) = channel();
    let (release_tx, release_rx) = channel::<()>();
    let dir = rig.auth_dir.clone();
    let holder = std::thread::spawn(move || {
        dir.update_file("held.json", |_| {
            held_tx.send(()).unwrap();
            // lets go by itself, so a failure cannot hang the test
            let _ = release_rx.recv_timeout(Duration::from_secs(10));
            Ok(((), None))
        })
        .unwrap();
    });
    held_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    let waiting: Vec<_> = (0..MAX_SIGNED_OUT_CALLS)
        .map(|_| {
            let (app, r) = (app.clone(), signin());
            tokio::spawn(async move { send(&app, r).await.status })
        })
        .collect();
    tokio::time::timeout(Duration::from_secs(5), async {
        while rig.auth.signed_out.available_permits() > 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("every slot is taken");
    // without the cap this one waits for the lock and then answers 200
    let over = tokio::time::timeout(Duration::from_secs(20), send(&app, signin()))
        .await
        .expect("no deadlock");
    release_tx.send(()).unwrap();
    holder.join().unwrap();
    assert_eq!(
        over.status,
        StatusCode::SERVICE_UNAVAILABLE,
        "{}",
        over.body
    );
    assert_eq!(over.json(), json!({"error": "busy"}));
    for w in waiting {
        let status = tokio::time::timeout(Duration::from_secs(20), w)
            .await
            .expect("no deadlock")
            .unwrap();
        assert_eq!(status, StatusCode::OK);
    }
    assert_eq!(send(&app, signin()).await.status, StatusCode::OK);

    // every slot taken: a signed-in call still goes through
    let all = u32::try_from(MAX_SIGNED_OUT_CALLS).unwrap();
    let full = Arc::clone(&rig.auth.signed_out)
        .try_acquire_many_owned(all)
        .expect("the slots came back");
    assert_eq!(
        send(&app, signin()).await.status,
        StatusCode::SERVICE_UNAVAILABLE
    );
    let begin = post("/api/v1/auth/reauth/begin", &json!({}), Some(&cookie));
    assert_eq!(send(&app, begin).await.status, StatusCode::OK);
    drop(full);
    assert_eq!(send(&app, signin()).await.status, StatusCode::OK);
}

/// FT-1790: a call that finds every slot taken waits its turn and is served,
/// so a busy flood cannot lock the owner out.
#[tokio::test]
async fn a_signed_out_call_waits_for_a_slot_and_is_served() {
    let rig = Rig::new();
    let app = rig.app();
    let mut held: Vec<_> = (0..MAX_SIGNED_OUT_CALLS)
        .map(|_| {
            Arc::clone(&rig.auth.signed_out)
                .try_acquire_owned()
                .expect("a free slot")
        })
        .collect();
    let a = app.clone();
    let call = tokio::spawn(async move {
        send(&a, post("/api/v1/auth/signin/begin", &json!({}), None))
            .await
            .status
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!call.is_finished(), "it queues, it is not refused");
    drop(held.pop());
    // shorter than the wait for a slot: only the freed one can serve it
    let status = tokio::time::timeout(Duration::from_secs(4), call)
        .await
        .expect("served when a slot frees")
        .unwrap();
    assert_eq!(status, StatusCode::OK);
}
