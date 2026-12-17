//! Tests for the recent-changes routes (stage 5). Synthetic data only.

use crate::changes::fixed::FixedChanges;
use crate::test_support::{HOST, ORIGIN, Rig, get, phone, post, rq, send};
use crate::{
    ChangeRefusal, CommandEnvelope, CommandReply, Commands, DEFAULT_REASON,
    MAX_CHANGE_REASON_CHARS, Mode, PeerAddr, StatusCode, router,
};
use axum::Router;
use axum::body::Body;
use flynnos_auth::portal_session::{Role, Stamp};
use http::Request;
use serde_json::{Value, json};
use std::net::{IpAddr, Ipv4Addr};
use std::sync::{Arc, Mutex};

/// What the runner saw; answers 200 unless told otherwise.
#[derive(Default)]
struct Runner {
    seen: Mutex<Vec<(String, Role, CommandEnvelope)>>,
    fixed: Mutex<Option<(StatusCode, Value)>>,
}

impl Commands for Runner {
    fn run(&self, who: &Stamp, env: CommandEnvelope) -> CommandReply {
        self.seen
            .lock()
            .unwrap()
            .push((who.writer_name().to_string(), who.role(), env));
        let planning = self
            .seen
            .lock()
            .unwrap()
            .last()
            .is_some_and(|s| s.2.mode == Mode::Plan);
        let (status, body) = self.fixed.lock().unwrap().clone().unwrap_or_else(|| {
            if planning {
                (StatusCode::OK, json!({"ok": true, "plan_id": "pl-7"}))
            } else {
                (StatusCode::OK, json!({"ok": true, "applied": 1}))
            }
        });
        CommandReply { status, body }
    }
}

struct Rigged {
    _rig: Rig,
    app: Router,
    cookie: String,
    src: Arc<FixedChanges>,
    run: Arc<Runner>,
}

async fn rigged() -> Rigged {
    let rig = Rig::new();
    let src = Arc::new(FixedChanges::new());
    let run = Arc::new(Runner::default());
    let app = router(
        rig.state()
            .with_changes(src.clone())
            .with_commands(run.clone()),
    );
    let cookie = rig.first_session(&app, &phone()).await;
    Rigged {
        _rig: rig,
        app,
        cookie,
        src,
        run,
    }
}

fn undo_body(receipt: &str, v: &str, key: &str) -> Value {
    json!({"receipt": receipt, "v": v, "idempotency_key": key})
}

#[tokio::test]
async fn signed_out_both_routes_are_401_and_nothing_is_read_or_run() {
    let r = rigged().await;
    for (m, p) in [
        ("GET", "/api/v1/changes"),
        ("GET", "/api/v1/changes?x=1"),
        ("POST", "/api/v1/changes"),
        ("GET", "/api/v1/changes/undo"),
        ("POST", "/api/v1/changes/undo"),
    ] {
        let resp = send(&r.app, rq(m, p).body(Body::empty()).unwrap()).await;
        assert_eq!(resp.status, StatusCode::UNAUTHORIZED, "{m} {p}");
        assert!(resp.body.contains("sign_in_required"), "{}", resp.body);
    }
    let resp = send(
        &r.app,
        post(
            "/api/v1/changes/undo",
            &undo_body("rc-4", "cv-1", "undo-0000-0001"),
            None,
        ),
    )
    .await;
    assert_eq!(resp.status, StatusCode::UNAUTHORIZED);
    assert!(r.src.asked.lock().unwrap().is_empty());
    assert!(r.run.seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn without_a_source_both_routes_say_not_implemented_after_the_gate() {
    let rig = Rig::new();
    let app = router(rig.state());
    let cookie = rig.first_session(&app, &phone()).await;
    let resp = send(&app, get("/api/v1/changes", Some(&cookie))).await;
    assert_eq!(resp.status, StatusCode::NOT_IMPLEMENTED);
    let resp = send(
        &app,
        post(
            "/api/v1/changes/undo",
            &undo_body("rc-4", "cv-1", "undo-0000-0001"),
            Some(&cookie),
        ),
    )
    .await;
    assert_eq!(resp.status, StatusCode::NOT_IMPLEMENTED);
}

#[tokio::test]
async fn the_list_is_the_sources_answer_for_this_session_and_takes_no_query() {
    let r = rigged().await;
    let resp = send(&r.app, get("/api/v1/changes", Some(&r.cookie))).await;
    assert_eq!(resp.status, StatusCode::OK, "{}", resp.body);
    assert_eq!(resp.headers["cache-control"], "no-store");
    // asked for the signed-in person, nobody a request could name
    assert_eq!(resp.json()["for"], "flynn");
    let resp = send(&r.app, get("/api/v1/changes?limit=5", Some(&r.cookie))).await;
    assert_eq!(resp.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn an_undo_is_checked_then_planned_and_applied_by_the_session_person() {
    let r = rigged().await;
    let resp = send(
        &r.app,
        post(
            "/api/v1/changes/undo",
            &undo_body("rc-4", "cv-abc", "undo-0000-0002"),
            Some(&r.cookie),
        ),
    )
    .await;
    assert_eq!(resp.status, StatusCode::OK, "{}", resp.body);
    assert_eq!(
        *r.src.asked.lock().unwrap(),
        [(
            "flynn".to_string(),
            "rc-4".to_string(),
            "cv-abc".to_string()
        )]
    );
    let seen = r.run.seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    let (who, _role, env) = &seen[0];
    // who: the session's person; why: the default reason, recorded
    assert_eq!(who, "flynn");
    assert_eq!(env.mode, Mode::Plan);
    assert_eq!(env.ops, [json!({"op": "undo", "receipt": "rc-4"})]);
    assert_eq!(env.reason.as_deref(), Some(DEFAULT_REASON));
    assert_eq!(env.idempotency_key, "undo-0000-0002");
    assert!(env.plan_id.is_none());
    // then that plan, applied by the same person under the same key
    let (who, _role, env) = &seen[1];
    assert_eq!(who, "flynn");
    assert_eq!(env.mode, Mode::Apply);
    assert_eq!(env.plan_id.as_deref(), Some("pl-7"));
    assert_eq!(env.reason.as_deref(), Some(DEFAULT_REASON));
    assert_eq!(env.idempotency_key, "undo-0000-0002");
}

#[tokio::test]
async fn a_persons_own_reason_is_kept_and_a_long_one_is_refused() {
    let r = rigged().await;
    let mut b = undo_body("rc-4", "cv-abc", "undo-0000-0003");
    b["reason"] = json!("  wrong ticket  ");
    let resp = send(&r.app, post("/api/v1/changes/undo", &b, Some(&r.cookie))).await;
    assert_eq!(resp.status, StatusCode::OK, "{}", resp.body);
    assert_eq!(
        r.run.seen.lock().unwrap()[0].2.reason.as_deref(),
        Some("wrong ticket")
    );
    // exactly the limit is accepted, one more is refused before anything runs
    b["reason"] = json!("x".repeat(MAX_CHANGE_REASON_CHARS));
    b["idempotency_key"] = json!("undo-0000-0005");
    let resp = send(&r.app, post("/api/v1/changes/undo", &b, Some(&r.cookie))).await;
    assert_eq!(resp.status, StatusCode::OK, "{}", resp.body);
    assert_eq!(r.run.seen.lock().unwrap().len(), 4, "a plan and an apply");
    b["reason"] = json!("x".repeat(MAX_CHANGE_REASON_CHARS + 1));
    let resp = send(&r.app, post("/api/v1/changes/undo", &b, Some(&r.cookie))).await;
    assert_eq!(resp.status, StatusCode::BAD_REQUEST);
    assert_eq!(r.run.seen.lock().unwrap().len(), 4);
}

#[tokio::test]
async fn bad_bodies_are_400_and_reach_neither_the_source_nor_the_runner() {
    let r = rigged().await;
    for body in [
        json!({}),
        json!({"receipt": "rc-4"}),
        json!({"receipt": "4", "v": "cv-1", "idempotency_key": "undo-0000-0004"}),
        json!({"receipt": "rc-0", "v": "cv-1", "idempotency_key": "undo-0000-0004"}),
        json!({"receipt": "rc-x", "v": "cv-1", "idempotency_key": "undo-0000-0004"}),
        json!({"receipt": "rc-4", "v": "", "idempotency_key": "undo-0000-0004"}),
        json!({"receipt": "rc-4", "v": "cv 1", "idempotency_key": "undo-0000-0004"}),
        json!({"receipt": "rc-4", "v": "cv-1", "idempotency_key": "short"}),
        json!({"receipt": "rc-4", "v": "cv-1", "idempotency_key": "undo-0000-0004", "ops": []}),
        json!({"receipt": "rc-4", "v": "cv-1", "idempotency_key": "undo-0000-0004", "writer": "claude"}),
    ] {
        let resp = send(&r.app, post("/api/v1/changes/undo", &body, Some(&r.cookie))).await;
        assert_eq!(resp.status, StatusCode::BAD_REQUEST, "{body}");
    }
    assert!(r.src.asked.lock().unwrap().is_empty());
    assert!(r.run.seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_refusal_from_the_check_is_passed_on_plainly_and_nothing_runs() {
    let r = rigged().await;
    for (status, code, message) in [
        (
            StatusCode::CONFLICT,
            "changed_since_listed",
            "That change moved on since the list was loaded. The list has been refreshed.",
        ),
        (
            StatusCode::NOT_FOUND,
            "not_listed",
            "That change is not in the list.",
        ),
        (
            StatusCode::CONFLICT,
            "too_late",
            "Too late: undo works for 15 minutes after a change.",
        ),
        (
            StatusCode::FORBIDDEN,
            "not_permitted",
            "Only the change's writer or the owner may undo it.",
        ),
    ] {
        *r.src.verdict.lock().unwrap() = Err(ChangeRefusal {
            status,
            code,
            message: message.into(),
        });
        let resp = send(
            &r.app,
            post(
                "/api/v1/changes/undo",
                &undo_body("rc-4", "cv-abc", "undo-0000-0005"),
                Some(&r.cookie),
            ),
        )
        .await;
        assert_eq!(resp.status, status, "{code}");
        let j = resp.json();
        assert_eq!(j["error"], code);
        assert_eq!(j["message"], message);
        // the page is told to refresh what it shows
        assert_eq!(j["refresh"], true);
    }
    assert!(r.run.seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_conflict_from_tron_is_passed_through_as_it_is() {
    let r = rigged().await;
    *r.run.fixed.lock().unwrap() = Some((
        StatusCode::CONFLICT,
        json!({"error": "conflict", "message": "status changed since", "problems": []}),
    ));
    let resp = send(
        &r.app,
        post(
            "/api/v1/changes/undo",
            &undo_body("rc-4", "cv-abc", "undo-0000-0006"),
            Some(&r.cookie),
        ),
    )
    .await;
    assert_eq!(resp.status, StatusCode::CONFLICT);
    assert_eq!(resp.json()["error"], "conflict");
}

#[tokio::test]
async fn a_cross_site_undo_is_403_even_with_a_good_session() {
    let r = rigged().await;
    let body = undo_body("rc-4", "cv-abc", "undo-0000-0007").to_string();
    let mk = |extra: &[(&str, &str)]| {
        let mut b = Request::builder()
            .method("POST")
            .uri("/api/v1/changes/undo")
            .header("host", HOST)
            .header("cookie", &r.cookie)
            .header("content-type", "application/json")
            .extension(PeerAddr(IpAddr::V4(Ipv4Addr::LOCALHOST)));
        for (k, v) in extra {
            b = b.header(*k, *v);
        }
        b.body(Body::from(body.clone())).unwrap()
    };
    for (extra, code) in [
        (vec![], "no_origin"),
        (vec![("sec-fetch-site", "cross-site")], "cross_site"),
        (
            vec![
                ("sec-fetch-site", "same-origin"),
                ("origin", "https://evil.example"),
            ],
            "bad_origin",
        ),
    ] {
        let resp = send(&r.app, mk(&extra)).await;
        assert_eq!(resp.status, StatusCode::FORBIDDEN, "{extra:?}");
        assert!(resp.body.contains(code), "{extra:?} {}", resp.body);
    }
    assert!(r.run.seen.lock().unwrap().is_empty());
    let ok = send(
        &r.app,
        mk(&[("sec-fetch-site", "same-origin"), ("origin", ORIGIN)]),
    )
    .await;
    assert_eq!(ok.status, StatusCode::OK, "{}", ok.body);
}

#[tokio::test]
async fn other_methods_are_not_found_after_the_gate() {
    let r = rigged().await;
    for (m, p) in [
        ("POST", "/api/v1/changes"),
        ("GET", "/api/v1/changes/undo"),
        ("DELETE", "/api/v1/changes/undo"),
    ] {
        let req = rq(m, p)
            .header("cookie", &r.cookie)
            .body(Body::empty())
            .unwrap();
        let resp = send(&r.app, req).await;
        assert_eq!(resp.status, StatusCode::NOT_FOUND, "{m} {p}");
    }
}
