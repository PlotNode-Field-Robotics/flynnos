//! Tests for `GET /api/v1/said` and the signed-out yes. Synthetic data only.

use crate::router;
use crate::test_support::{Rig, get, phone, rq, send};
use crate::{CommandEnvelope, CommandReply, Commands, SaidSource, StatusCode};
use axum::body::Body;
use flynnos_auth::portal_session::Stamp;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Fixed(AtomicUsize);

impl SaidSource for Fixed {
    fn today(&self) -> Value {
        self.0.fetch_add(1, Ordering::SeqCst);
        sample()
    }
}

struct Counting(AtomicUsize);

impl Commands for Counting {
    fn run(&self, _who: &Stamp, _envelope: CommandEnvelope) -> CommandReply {
        self.0.fetch_add(1, Ordering::SeqCst);
        CommandReply {
            status: StatusCode::OK,
            body: json!({"ok": true}),
        }
    }
}

fn sample() -> Value {
    json!({"day": "2026-03-09", "total": 1, "open": 1, "more": false,
        "rows": [{"comment": "cm-7", "label": "relayed", "words": "synthetic words"}]})
}

#[tokio::test]
async fn signed_out_the_said_route_is_401_and_nothing_is_read() {
    let rig = Rig::new();
    let src = Arc::new(Fixed(AtomicUsize::new(0)));
    let app = router(rig.state().with_said(src.clone()));
    for (m, p) in [
        ("GET", "/api/v1/said"),
        ("GET", "/api/v1/said?x=1"),
        ("POST", "/api/v1/said"),
        ("DELETE", "/api/v1/said"),
    ] {
        let r = send(&app, rq(m, p).body(Body::empty()).unwrap()).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{m} {p}");
        assert!(!r.body.contains("synthetic words"), "{m} {p}");
    }
    assert_eq!(src.0.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn signed_out_a_yes_is_401_and_nothing_runs() {
    let rig = Rig::new();
    let run = Arc::new(Counting(AtomicUsize::new(0)));
    let app = router(rig.state().with_commands(run.clone()));
    let body = json!({"v": 1, "mode": "apply", "idempotency_key": "k-said-0001",
        "ops": [{"op": "confirm_said", "to": "cm-7"}]});
    let r = send(
        &app,
        rq("POST", "/api/v1/command")
            .body(Body::from(body.to_string()))
            .unwrap(),
    )
    .await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    assert_eq!(run.0.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn signed_in_the_day_is_served_uncached_and_takes_no_query() {
    let rig = Rig::new();
    let app = router(rig.state().with_said(Arc::new(Fixed(AtomicUsize::new(0)))));
    let cookie = rig.first_session(&app, &phone()).await;
    let r = send(&app, get("/api/v1/said", Some(&cookie))).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json(), sample());
    assert_eq!(r.headers["cache-control"], "no-store");
    let r = send(&app, get("/api/v1/said?day=2026-03-08", Some(&cookie))).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
}
