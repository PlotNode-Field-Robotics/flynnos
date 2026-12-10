//! Tests for `GET /api/v1/loops`. Synthetic data only.

use crate::LoopsSource;
use crate::StatusCode;
use crate::router;
use crate::test_support::{Rig, get, phone, rq, send};
use axum::body::Body;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Fixed(Value, AtomicUsize);

impl LoopsSource for Fixed {
    fn view(&self) -> Value {
        self.1.fetch_add(1, Ordering::SeqCst);
        self.0.clone()
    }
}

fn sample() -> Value {
    json!({
        "now_ms": 1000,
        "projects": [{"id": "PJ-1", "name": "Synthetic shed",
                      "checkpoint": null, "loops": {"total": 0, "rows": []}}],
        "no_project": {"checkpoint": null, "loops": {"total": 0, "rows": []}}
    })
}

#[tokio::test]
async fn signed_out_the_loops_route_is_401_for_every_method_and_query() {
    let rig = Rig::new();
    let src = Arc::new(Fixed(sample(), AtomicUsize::new(0)));
    let app = router(rig.state().with_loops(src.clone()));
    for (m, p) in [
        ("GET", "/api/v1/loops"),
        ("GET", "/api/v1/loops?x=1"),
        ("POST", "/api/v1/loops"),
        ("DELETE", "/api/v1/loops"),
    ] {
        let resp = send(&app, rq(m, p).body(Body::empty()).unwrap()).await;
        assert_eq!(resp.status, StatusCode::UNAUTHORIZED, "{m} {p}");
        assert_eq!(resp.headers["cache-control"], "no-store");
        assert!(!resp.body.contains("Synthetic shed"), "{m} {p}");
    }
    assert_eq!(src.1.load(Ordering::SeqCst), 0, "nothing was read");
}

#[tokio::test]
async fn signed_in_the_loops_are_served_uncached_and_read_only() {
    let rig = Rig::new();
    let app = router(
        rig.state()
            .with_loops(Arc::new(Fixed(sample(), AtomicUsize::new(0)))),
    );
    let cookie = rig.first_session(&app, &phone()).await;
    let r = send(&app, get("/api/v1/loops", Some(&cookie))).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json(), sample());
    assert_eq!(r.headers["cache-control"], "no-store");
    // other methods are the same not-found as any unknown route
    for m in ["POST", "PUT", "DELETE", "PATCH"] {
        let r = send(
            &app,
            rq(m, "/api/v1/loops")
                .header("cookie", &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{m}");
    }
}

#[tokio::test]
async fn any_query_parameter_is_a_400() {
    let rig = Rig::new();
    let src = Arc::new(Fixed(sample(), AtomicUsize::new(0)));
    let app = router(rig.state().with_loops(src.clone()));
    let cookie = rig.first_session(&app, &phone()).await;
    for q in ["?project=PJ-1", "?x", "?limit=1&limit=2"] {
        let r = send(&app, get(&format!("/api/v1/loops{q}"), Some(&cookie))).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{q}");
        assert_eq!(r.headers["cache-control"], "no-store");
    }
    assert_eq!(src.1.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn without_a_source_it_is_501_after_the_gate() {
    let rig = Rig::new();
    let app = router(rig.state());
    let cookie = rig.first_session(&app, &phone()).await;
    let r = send(&app, get("/api/v1/loops", Some(&cookie))).await;
    assert_eq!(r.status, StatusCode::NOT_IMPLEMENTED);
    let r = send(
        &app,
        rq("GET", "/api/v1/loops").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
}
