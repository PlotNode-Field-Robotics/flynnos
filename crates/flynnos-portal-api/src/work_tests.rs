//! Tests for `GET /api/v1/work`. Synthetic data only. What the answer holds
//! (titles, claims, people) is the daemon's job and is tested there.

use crate::test_support::{Rig, get, phone, rq, send};
use crate::{StatusCode, WorkSource, router};
use axum::body::Body;
use serde_json::{Value, json};
use std::sync::Arc;

struct Fixed(Value);

impl WorkSource for Fixed {
    fn overview(&self) -> Value {
        self.0.clone()
    }
}

fn sample() -> Value {
    json!({"at_ms": 1, "working": [], "waiting_on_flynn": {"total": 0, "rows": []}})
}

#[tokio::test]
async fn signed_out_the_work_route_is_401_for_every_method_and_query() {
    let rig = Rig::new();
    let app = router(rig.state().with_work(Arc::new(Fixed(sample()))));
    for (m, p) in [
        ("GET", "/api/v1/work"),
        ("GET", "/api/v1/work?x=1"),
        ("POST", "/api/v1/work"),
        ("DELETE", "/api/v1/work"),
    ] {
        let resp = send(&app, rq(m, p).body(Body::empty()).unwrap()).await;
        assert_eq!(resp.status, StatusCode::UNAUTHORIZED, "{m} {p}");
        assert_eq!(resp.headers["cache-control"], "no-store", "{m} {p}");
        assert!(!resp.body.contains("working"), "{m} {p}");
    }
}

#[tokio::test]
async fn signed_in_the_overview_is_served_uncached_and_read_only() {
    let rig = Rig::new();
    let app = router(rig.state().with_work(Arc::new(Fixed(sample()))));
    let cookie = rig.first_session(&app, &phone()).await;
    let r = send(&app, get("/api/v1/work", Some(&cookie))).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json(), sample());
    assert_eq!(r.headers["cache-control"], "no-store");
    // read only: other methods are the same not-found as any unknown route
    for m in ["POST", "PUT", "DELETE", "PATCH"] {
        let r = send(
            &app,
            rq(m, "/api/v1/work")
                .header("cookie", &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{m}");
    }
    // no parameters, whatever they are
    for q in ["?entity=x", "?since=1", "?a"] {
        let r = send(&app, get(&format!("/api/v1/work{q}"), Some(&cookie))).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{q}");
    }
}

#[tokio::test]
async fn without_a_source_it_is_501_after_the_gate() {
    let rig = Rig::new();
    let app = router(rig.state());
    let cookie = rig.first_session(&app, &phone()).await;
    let r = send(&app, get("/api/v1/work", Some(&cookie))).await;
    assert_eq!(r.status, StatusCode::NOT_IMPLEMENTED);
}
