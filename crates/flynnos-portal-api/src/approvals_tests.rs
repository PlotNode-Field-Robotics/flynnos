//! The physical OK page's routes end to end through the router (Portal stage
//! 11), with the software authenticator standing in for Face ID. Synthetic
//! devices, plans and keys only; nothing here can change a device (there is
//! no executor: approving only marks the record).

use crate::test_support::{HOST, ORIGIN, Resp, Rig, T0, get, laptop, phone, post, rq, send};
use crate::{ApprovalFail, PortalAuth};
use axum::Router;
use axum::body::Body;
use flynnos_auth::approval::{
    self, ApprovalError, ApprovalState, ApprovalStore, ChangeClass, OPENED_TTL_MS, SafetyCase,
};
use flynnos_auth::portal_session::{AgentPrincipal, LinkKind, OwnerPath, PortalConfig, Principal};
use flynnos_auth::store::LOCK;
use flynnos_auth::{CounterRng, Rng};
use flynnos_webauthn::b64;
use flynnos_webauthn::synth::Authenticator;
use http::StatusCode;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

/// A synthetic plan's canonical text, as TRON hashes it: set Inverter A's
/// charge current limit from 40 to `n`.
fn plan_text(n: u32) -> String {
    format!(
        r#"{{"device_ops":[{{"action":"set","args":{{"from":40,"setting":"charge_current_limit","to":{n}}},"device":"inverter-a","op":"device","why":"battery runs warm"}}]}}"#
    )
}

fn case() -> SafetyCase {
    SafetyCase {
        equipment: "Inverter A".into(),
        setting: "battery charge current limit".into(),
        old_value: "40 A".into(),
        new_value: "30 A".into(),
        why: "The battery bank runs warm in the afternoon.".into(),
        hazards: "Slower charging on cloudy days.".into(),
        rollback: "Set it back to 40 A.".into(),
        citations: vec!["Inverter A manual p. 12".into()],
    }
}

/// An agent proposes the plan that sets the limit to `n`, with a summary and
/// case that say 30 A whatever `n` is. Returns the record id.
fn propose(rig: &Rig, n: u32) -> String {
    let text = plan_text(n);
    let hash = approval::plan_hash(text.as_bytes());
    let agent = Principal::Agent(AgentPrincipal::new("code").unwrap());
    ApprovalStore::new(rig.auth_dir.clone())
        .update(|b| {
            approval::propose(
                b,
                &agent,
                "test-model-1",
                ChangeClass::PowerEquipment,
                &hash,
                text.as_bytes(),
                "Set Inverter A charge current from 40 A to 30 A",
                &case(),
                &CounterRng::default(),
                rig.auth.now_ms(),
            )
        })
        .unwrap()
        .unwrap()
        .id
}

fn state_of(rig: &Rig, id: &str) -> ApprovalState {
    ApprovalStore::new(rig.auth_dir.clone())
        .read()
        .unwrap()
        .get(id)
        .unwrap()
        .state
}

struct Setup {
    rig: Rig,
    app: Router,
    /// Flynn's iPhone: its session is the approval device.
    iphone: String,
    /// The iPhone's session id (the one bound).
    iphone_session: String,
    /// Flynn's Mac, signed in with the same synced passkey: not the device.
    mac: String,
    phone: Authenticator,
}

/// The phone enrols and is bound as the approval device; the Mac signs in
/// with the same (synced) passkey.
async fn setup() -> Setup {
    let rig = Rig::new();
    let app = rig.app();
    let mut phone = phone();
    let link = rig.link(LinkKind::First, true);
    let r = rig.enrol(&app, &link, &phone).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let iphone = r.cookie().unwrap();
    let session = r.json()["session_id"].as_str().unwrap().to_string();
    rig.auth
        .approval_device_bind(&OwnerPath::from_local_owner_cli(), &session)
        .unwrap();
    let r = rig.signin(&app, &mut phone, None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let mac = r.cookie().unwrap();
    assert_ne!(mac, iphone);
    Setup {
        rig,
        app,
        iphone,
        iphone_session: session,
        mac,
        phone,
    }
}

async fn open(s: &Setup, id: &str, cookie: &str) -> Resp {
    send(
        &s.app,
        post(
            &format!("/api/v1/approvals/{id}/open"),
            &json!({}),
            Some(cookie),
        ),
    )
    .await
}

/// The body that answers `options` with `a`'s signature.
fn answer(options: &Value, a: &mut Authenticator, rig: &Rig) -> Value {
    let ch = b64::decode(options["publicKey"]["challenge"].as_str().unwrap()).unwrap();
    let x = a.assert(&rig.rp, &ch);
    json!({"assertion": {
        "challenge_id": options["challenge_id"],
        "credential_id": b64::encode(&x.credential_id),
        "authenticator_data": b64::encode(&x.authenticator_data),
        "client_data_json": b64::encode(&x.client_data_json),
        "signature": b64::encode(&x.signature),
    }})
}

async fn decide(s: &Setup, id: &str, what: &str, body: &Value, cookie: &str) -> Resp {
    send(
        &s.app,
        post(
            &format!("/api/v1/approvals/{id}/{what}"),
            body,
            Some(cookie),
        ),
    )
    .await
}

fn assert_strict(r: &Resp) {
    let csp = r.headers["content-security-policy"].to_str().unwrap();
    assert!(csp.contains("default-src 'none'"), "{csp}");
    assert!(csp.contains("frame-ancestors 'none'"), "{csp}");
    assert_eq!(r.headers["x-frame-options"], "DENY");
    assert_eq!(r.headers["cache-control"], "no-store");
}

#[tokio::test]
async fn the_iphone_reads_the_plan_values_and_approves_with_face_id() {
    let mut s = setup().await;
    // the plan sets 20; the agent's summary and case say 30
    let id = propose(&s.rig, 20);

    // both devices see one thing waiting; only the iPhone is the device
    let l = send(&s.app, get("/api/v1/approvals", Some(&s.mac))).await;
    assert_eq!(l.status, StatusCode::OK, "{}", l.body);
    assert_strict(&l);
    let v = l.json();
    assert_eq!(v["pending"].as_array().unwrap().len(), 1);
    assert_eq!(v["pending"][0]["id"], id);
    assert_eq!(v["device"], json!({"bound": true, "this_device": false}));
    let l = send(&s.app, get("/api/v1/approvals", Some(&s.iphone))).await;
    assert_eq!(l.json()["device"]["this_device"], true);

    let o = open(&s, &id, &s.iphone).await;
    assert_eq!(o.status, StatusCode::OK, "{}", o.body);
    assert_strict(&o);
    let v = o.json();
    // the exact change, from the stored plan bytes
    let op = &v["approval"]["ops"][0];
    assert_eq!(op["device"], "inverter-a");
    assert_eq!(op["setting"], "charge_current_limit");
    assert_eq!(op["from"], 40);
    assert_eq!(
        op["to"], 20,
        "the page shows the plan's value, not the agent's"
    );
    // the agent's words beside it, unchanged
    assert_eq!(v["approval"]["case"]["new_value"], "30 A");
    assert_eq!(
        v["approval"]["summary"],
        "Set Inverter A charge current from 40 A to 30 A"
    );
    // no nonce, no evidence, nothing token-shaped on the page
    assert!(v["approval"].get("nonce").is_none());
    assert!(flynnos_auth::leak_scan::scan_json(&v["approval"]).is_empty());
    // one request each, Face ID required, only the session's own passkey
    for d in ["approve", "deny"] {
        assert_eq!(v[d]["publicKey"]["userVerification"], "required");
        assert_eq!(v[d]["publicKey"]["rpId"], HOST);
        assert_eq!(
            v[d]["publicKey"]["allowCredentials"],
            json!([{"type": "public-key", "id": b64::encode(&s.phone.credential_id)}])
        );
    }
    assert_ne!(
        v["approve"]["publicKey"]["challenge"],
        v["deny"]["publicKey"]["challenge"]
    );

    let body = answer(&v["approve"], &mut s.phone, &s.rig);
    let r = decide(&s, &id, "approve", &body, &s.iphone).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_strict(&r);
    assert_eq!(r.json()["state"], "approved");
    assert_eq!(state_of(&s.rig, &id), ApprovalState::Approved);
    assert!(s.rig.audit_has("approval_approved"));
    // the evidence re-checks from the stored record alone
    let book = ApprovalStore::new(s.rig.auth_dir.clone()).read().unwrap();
    approval::recheck_stored(book.get(&id).unwrap()).unwrap();

    // replayed: refused, the record is no longer open
    let r = decide(&s, &id, "approve", &body, &s.iphone).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    assert_eq!(r.json()["error"], "wrong_state");
    // and the list no longer shows it
    let l = send(&s.app, get("/api/v1/approvals", Some(&s.iphone))).await;
    assert!(l.json()["pending"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn the_mac_cannot_open_approve_or_deny() {
    let mut s = setup().await;
    let id = propose(&s.rig, 30);
    let r = open(&s, &id, &s.mac).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.body);
    assert_eq!(r.json()["error"], "not_approval_device");
    assert_eq!(state_of(&s.rig, &id), ApprovalState::Pending, "not opened");

    // even with a good signature made for the iPhone's opening
    let o = open(&s, &id, &s.iphone).await.json();
    for what in ["approve", "deny"] {
        let body = answer(&o[what], &mut s.phone, &s.rig);
        let r = decide(&s, &id, what, &body, &s.mac).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{what}: {}", r.body);
        assert_eq!(r.json()["error"], "not_approval_device");
    }
    assert_eq!(state_of(&s.rig, &id), ApprovalState::Opened);
    assert_eq!(
        ApprovalStore::new(s.rig.auth_dir.clone())
            .read()
            .unwrap()
            .get(&id)
            .unwrap()
            .failures,
        0,
        "the Mac's tries never reach the signature check"
    );
    assert!(s.rig.audit_has("approval_refused not_approval_device"));
}

#[tokio::test]
async fn nothing_is_the_device_until_flynn_binds_one() {
    let mut s = setup().await;
    s.rig
        .auth
        .approval_device_clear(&OwnerPath::from_local_owner_cli())
        .unwrap();
    let id = propose(&s.rig, 30);
    let l = send(&s.app, get("/api/v1/approvals", Some(&s.iphone))).await;
    assert_eq!(
        l.json()["device"],
        json!({"bound": false, "this_device": false})
    );
    let r = open(&s, &id, &s.iphone).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.body);
    // Flynn binds the iPhone's own session again (by its id, not whichever
    // session happens to be listed first): it opens again, the Mac still not
    let status = s.rig.auth.approval_device_status().unwrap();
    assert!(
        status.sessions.iter().any(|x| x.0 == s.iphone_session),
        "the iPhone's session is listed"
    );
    s.rig
        .auth
        .approval_device_bind(&OwnerPath::from_local_owner_cli(), &s.iphone_session)
        .unwrap();
    assert_eq!(
        s.rig.auth.approval_device_status().unwrap().bound,
        Some((s.iphone_session.clone(), true))
    );
    let r = open(&s, &id, &s.mac).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.body);
    let r = open(&s, &id, &s.iphone).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    // signing in again makes a new session: an old binding never carries over
    let r = s.rig.signin(&s.app, &mut s.phone, Some(&s.iphone)).await;
    let fresh = r.cookie().unwrap();
    let r = open(&s, &id, &fresh).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.body);
    // a session that does not exist cannot be bound
    assert!(
        s.rig
            .auth
            .approval_device_bind(&OwnerPath::from_local_owner_cli(), "ffffffffffff")
            .is_err()
    );
}

#[tokio::test]
async fn an_agent_token_is_refused_everywhere() {
    let s = setup().await;
    let id = propose(&s.rig, 30);
    let token = format!("fos_at_{}", "A".repeat(43));
    for (m, p) in [
        ("GET", "/api/v1/approvals".to_string()),
        ("POST", format!("/api/v1/approvals/{id}/open")),
        ("POST", format!("/api/v1/approvals/{id}/approve")),
        ("POST", format!("/api/v1/approvals/{id}/deny")),
    ] {
        let req = rq(m, &p)
            .header("authorization", format!("Bearer {token}"))
            .header("content-type", "application/json")
            .body(Body::from("{}"))
            .unwrap();
        let r = send(&s.app, req).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{m} {p}: {}", r.body);
        // and next to the iPhone's own cookie too
        let req = rq(m, &p)
            .header("authorization", format!("Bearer {token}"))
            .header("cookie", &s.iphone)
            .header("content-type", "application/json")
            .body(Body::from("{}"))
            .unwrap();
        let r = send(&s.app, req).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{m} {p}: {}", r.body);
    }
    assert_eq!(state_of(&s.rig, &id), ApprovalState::Pending);
}

#[tokio::test]
async fn an_expired_opening_is_refused() {
    let mut s = setup().await;
    let id = propose(&s.rig, 30);
    let o = open(&s, &id, &s.iphone).await.json();
    let body = answer(&o["approve"], &mut s.phone, &s.rig);
    s.rig.advance(OPENED_TTL_MS);
    let r = decide(&s, &id, "approve", &body, &s.iphone).await;
    assert_eq!(r.status, StatusCode::GONE, "{}", r.body);
    assert_eq!(state_of(&s.rig, &id), ApprovalState::Expired);
    // and it cannot be opened again
    let r = open(&s, &id, &s.iphone).await;
    assert_eq!(r.status, StatusCode::GONE, "{}", r.body);
}

#[tokio::test]
async fn wrong_key_wrong_challenge_and_cross_origin_are_refused() {
    let mut s = setup().await;
    // each refusal on its own record, so no record reaches the failure cap;
    // each record is still opened and still approvable afterwards
    let mut n = 40;
    let mut fresh = async |s: &Setup| {
        n += 1;
        let id = propose(&s.rig, n);
        let o = open(s, &id, &s.iphone).await.json();
        (id, o)
    };
    let refused = |r: &Resp| {
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{}", r.body);
        assert_eq!(r.json()["error"], "failed");
    };

    // wrong key: the phone's credential id, another key
    let (id, o) = fresh(&s).await;
    let mut forged = phone();
    forged.sign_with_other_key = true;
    let b = answer(&o["approve"], &mut forged, &s.rig);
    refused(&decide(&s, &id, "approve", &b, &s.iphone).await);
    assert_eq!(state_of(&s.rig, &id), ApprovalState::Opened);

    // wrong challenge: the deny challenge sent as approve, and the other way
    let (id, o) = fresh(&s).await;
    let b = answer(&o["deny"], &mut s.phone, &s.rig);
    refused(&decide(&s, &id, "approve", &b, &s.iphone).await);
    let b = answer(&o["approve"], &mut s.phone, &s.rig);
    refused(&decide(&s, &id, "deny", &b, &s.iphone).await);
    assert_eq!(state_of(&s.rig, &id), ApprovalState::Opened);
    // a signature made for another record's opening
    let (other, o2) = fresh(&s).await;
    let mut b = answer(&o2["approve"], &mut s.phone, &s.rig);
    b["assertion"]["challenge_id"] = json!(id);
    refused(&decide(&s, &id, "approve", &b, &s.iphone).await);
    // the body naming another record than the path
    let b = answer(&o["approve"], &mut s.phone, &s.rig);
    let r = decide(&s, &other, "approve", &b, &s.iphone).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.body);
    assert_eq!(state_of(&s.rig, &other), ApprovalState::Opened);

    // cross origin: a frame on another site, or another origin
    let (id, o) = fresh(&s).await;
    s.phone.cross_origin = true;
    let b = answer(&o["approve"], &mut s.phone, &s.rig);
    s.phone.cross_origin = false;
    refused(&decide(&s, &id, "approve", &b, &s.iphone).await);
    s.phone.origin_override = Some("https://evil.example.test".into());
    let b = answer(&o["approve"], &mut s.phone, &s.rig);
    s.phone.origin_override = None;
    refused(&decide(&s, &id, "approve", &b, &s.iphone).await);
    assert_eq!(state_of(&s.rig, &id), ApprovalState::Opened);

    // no Face ID (user present, not verified)
    let (id, o) = fresh(&s).await;
    s.phone.uv = false;
    let b = answer(&o["approve"], &mut s.phone, &s.rig);
    s.phone.uv = true;
    refused(&decide(&s, &id, "approve", &b, &s.iphone).await);
    assert_eq!(state_of(&s.rig, &id), ApprovalState::Opened);

    // a write from another site's page never reaches the check
    let b = answer(&o["approve"], &mut s.phone, &s.rig);
    let req = http::Request::builder()
        .method("POST")
        .uri(format!("/api/v1/approvals/{id}/approve"))
        .header("host", HOST)
        .header("sec-fetch-site", "cross-site")
        .header("origin", "https://evil.example.test")
        .header("cookie", &s.iphone)
        .header("content-type", "application/json")
        .extension(crate::PeerAddr(std::net::IpAddr::V4(
            std::net::Ipv4Addr::LOCALHOST,
        )))
        .body(Body::from(b.to_string()))
        .unwrap();
    let r = send(&s.app, req).await;
    assert!(r.status.is_client_error(), "{}: {}", r.status, r.body);
    assert_eq!(state_of(&s.rig, &id), ApprovalState::Opened);

    // the same answer from the page itself goes through: the refusals above
    // were the answers, not the record
    let r = decide(&s, &id, "approve", &b, &s.iphone).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.headers["content-type"], "application/json");
    let _ = ORIGIN;
}

#[tokio::test]
async fn five_bad_answers_deny_the_record() {
    let mut s = setup().await;
    let id = propose(&s.rig, 50);
    let o = open(&s, &id, &s.iphone).await.json();
    let mut forged = phone();
    forged.sign_with_other_key = true;
    for i in 1..=approval::MAX_APPROVE_TRIES {
        let b = answer(&o["approve"], &mut forged, &s.rig);
        let r = decide(&s, &id, "approve", &b, &s.iphone).await;
        if i < approval::MAX_APPROVE_TRIES {
            assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{}", r.body);
        } else {
            assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
            assert_eq!(r.json()["error"], "too_many_tries");
        }
    }
    assert_eq!(state_of(&s.rig, &id), ApprovalState::Denied);
    let b = answer(&o["approve"], &mut s.phone, &s.rig);
    let r = decide(&s, &id, "approve", &b, &s.iphone).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
}

#[tokio::test]
async fn deny_needs_face_id_and_closes_the_record() {
    let mut s = setup().await;
    let id = propose(&s.rig, 30);
    let o = open(&s, &id, &s.iphone).await.json();
    // no assertion: refused
    let r = decide(&s, &id, "deny", &json!({}), &s.iphone).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.body);
    assert_eq!(state_of(&s.rig, &id), ApprovalState::Opened);
    let body = answer(&o["deny"], &mut s.phone, &s.rig);
    let r = decide(&s, &id, "deny", &body, &s.iphone).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.json()["state"], "denied");
    assert_eq!(state_of(&s.rig, &id), ApprovalState::Denied);
    // replayed, or an approve after it: refused
    let r = decide(&s, &id, "deny", &body, &s.iphone).await;
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
    let r = {
        let b = answer(&o["approve"], &mut s.phone, &s.rig);
        decide(&s, &id, "approve", &b, &s.iphone).await
    };
    assert_eq!(r.status, StatusCode::CONFLICT, "{}", r.body);
}

#[tokio::test]
async fn unknown_records_and_methods_answer_plainly() {
    let s = setup().await;
    let r = open(&s, "0a0b0c0d.0e0f1011.12131415.16171819", &s.iphone).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.body);
    let r = open(&s, "not-an-id", &s.iphone).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.body);
    // signed out: 401
    let r = send(&s.app, get("/api/v1/approvals", None)).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    let r = send(&s.app, post("/api/v1/approvals/x/open", &json!({}), None)).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    // GET on an action, or an unknown action: not a route
    let r = send(
        &s.app,
        get(
            "/api/v1/approvals/0a0b0c0d.0e0f1011.12131415.16171819/open",
            Some(&s.iphone),
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.body);
    let r = send(
        &s.app,
        post(
            "/api/v1/approvals/0a0b0c0d.0e0f1011.12131415.16171819/consume",
            &json!({}),
            Some(&s.iphone),
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.body);
    let _ = T0;
}

#[tokio::test]
async fn another_passkey_on_the_bound_session_is_refused() {
    // the phone enrols; later a second passkey that is not synced to it (a
    // laptop's own) is added by recovery, which signs every session out
    let rig = Rig::new();
    let app = rig.app();
    let mut phone = phone();
    let link = rig.link(LinkKind::First, true);
    assert_eq!(rig.enrol(&app, &link, &phone).await.status, StatusCode::OK);
    let keep = rig.link(LinkKind::Recovery, false);
    let mut laptop = laptop();
    assert_eq!(rig.enrol(&app, &keep, &laptop).await.status, StatusCode::OK);
    // the iPhone signs in again with its own passkey and is bound
    let r = rig.signin(&app, &mut phone, None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let iphone = r.cookie().unwrap();
    let session = r.json()["session_id"].as_str().unwrap().to_string();
    rig.auth
        .approval_device_bind(&OwnerPath::from_local_owner_cli(), &session)
        .unwrap();
    let id = propose(&rig, 30);
    let o = send(
        &app,
        post(
            &format!("/api/v1/approvals/{id}/open"),
            &json!({}),
            Some(&iphone),
        ),
    )
    .await;
    assert_eq!(o.status, StatusCode::OK, "{}", o.body);
    let o = o.json();
    // the page is only offered the session's own passkey
    for d in ["approve", "deny"] {
        assert_eq!(
            o[d]["publicKey"]["allowCredentials"],
            json!([{"type": "public-key", "id": b64::encode(&phone.credential_id)}])
        );
    }
    // a good signature by the laptop's passkey (enrolled, valid, user
    // verified) over the right challenge, sent from the iPhone's session
    for what in ["approve", "deny"] {
        let body = answer(&o[what], &mut laptop, &rig);
        let r = send(
            &app,
            post(
                &format!("/api/v1/approvals/{id}/{what}"),
                &body,
                Some(&iphone),
            ),
        )
        .await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{what}: {}", r.body);
        assert_eq!(r.json()["error"], "failed");
    }
    assert_eq!(state_of(&rig, &id), ApprovalState::Opened);
    // the phone's own passkey still approves
    let body = answer(&o["approve"], &mut phone, &rig);
    let r = send(
        &app,
        post(
            &format!("/api/v1/approvals/{id}/approve"),
            &body,
            Some(&iphone),
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(state_of(&rig, &id), ApprovalState::Approved);
}

#[tokio::test]
async fn an_idle_session_is_neither_the_device_nor_listed_as_signed_in() {
    let s = setup().await;
    let id = propose(&s.rig, 30);
    // past the idle limit: the session is still stored (nothing tidied it)
    let idle = i64::from(flynnos_auth::portal_session::DEFAULT_IDLE_DAYS) * flynnos_auth::DAY_MS;
    s.rig.advance(idle + 1);
    let st = s.rig.auth.approval_device_status().unwrap();
    assert_eq!(st.bound, Some((s.iphone_session.clone(), false)));
    assert!(st.sessions.is_empty(), "no session is signed in");
    assert!(
        s.rig
            .auth
            .approval_device_bind(&OwnerPath::from_local_owner_cli(), &s.iphone_session)
            .is_err(),
        "an idle session cannot be bound"
    );
    // and its cookie no longer opens anything
    let r = open(&s, &id, &s.iphone).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{}", r.body);
    assert_eq!(state_of(&s.rig, &id), ApprovalState::Pending);
}

/// A random source that, once armed, stops inside its next call until the
/// test lets it go. The sign-in code calls it with the auth lock held.
#[derive(Default)]
struct GatedRng {
    inner: CounterRng,
    gate: Mutex<Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>>,
}

impl Rng for GatedRng {
    fn fill(&self, buf: &mut [u8]) {
        let armed = self.gate.lock().unwrap().take();
        if let Some((entered, release)) = armed {
            entered.send(()).unwrap();
            // bounded: a failed test can never leave this stuck
            let _ = release.recv_timeout(Duration::from_secs(20));
        }
        self.inner.fill(buf);
    }
}

/// FT-1789: the owner bind waits for the auth lock without holding the store
/// lock. Taking them the other way round from sign-in deadlocks the two.
#[test]
fn binding_the_approval_device_never_waits_for_auth_under_the_store_lock() {
    let rig = Rig::new();
    let rng = Arc::new(GatedRng::default());
    let auth = Arc::new(PortalAuth::new(
        rig.auth_dir.clone(),
        PortalConfig::new(rig.rp.clone()),
        Arc::clone(&rng) as Arc<dyn Rng>,
        Arc::new(|| T0),
        Arc::new(|_: &str, _: &str| {}),
    ));
    let (entered_tx, entered) = mpsc::channel();
    let (release, release_rx) = mpsc::channel();
    *rng.gate.lock().unwrap() = Some((entered_tx, release_rx));

    // a sign-in stops while it holds the auth lock
    let a = Arc::clone(&auth);
    let signin = std::thread::spawn(move || a.signin_begin("192.0.2.1").is_ok());
    entered.recv_timeout(Duration::from_secs(5)).unwrap();

    // the owner binds meanwhile; it has to wait for that lock
    let a = Arc::clone(&auth);
    let bind = std::thread::spawn(move || {
        a.approval_device_bind(&OwnerPath::from_local_owner_cli(), "ffffffffffff")
    });
    std::thread::sleep(Duration::from_secs(1));
    let waiting = !bind.is_finished();
    let store_lock = std::fs::File::open(rig.auth_dir.path().join(LOCK)).unwrap();
    // shared: a slow bind may still be reading; an update would refuse this
    let store_free = store_lock.try_lock_shared().is_ok();
    drop(store_lock);

    release.send(()).unwrap();
    assert!(signin.join().unwrap());
    let bound = bind.join().unwrap();
    assert!(waiting, "the bind did not wait for the auth lock");
    assert!(store_free, "the bind held the store lock while it waited");
    // no such session: refused, as before
    assert!(matches!(
        bound,
        Err(ApprovalFail::Approval(ApprovalError::NotFound))
    ));
}
