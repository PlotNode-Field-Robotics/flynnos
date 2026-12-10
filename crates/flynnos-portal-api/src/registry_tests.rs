//! Tests for `GET /api/v1/registry`. Synthetic data only.

use crate::RegistrySource;
use crate::StatusCode;
use crate::router;
use crate::test_support::{Rig, get, phone, rq, send};
use axum::body::Body;
use serde_json::{Value, json};
use std::sync::Arc;

struct Fixed(Value);

impl RegistrySource for Fixed {
    fn view(&self) -> Value {
        self.0.clone()
    }
}

fn sample() -> Value {
    json!({"version": "abc", "kinds": [{"name": "task", "label": "Tasks"}]})
}

#[tokio::test]
async fn signed_out_the_registry_route_is_401_for_every_method_and_query() {
    let rig = Rig::new();
    let app = router(rig.state().with_registry(Arc::new(Fixed(sample()))));
    for (m, p) in [
        ("GET", "/api/v1/registry"),
        ("GET", "/api/v1/registry?x=1"),
        ("POST", "/api/v1/registry"),
        ("DELETE", "/api/v1/registry"),
    ] {
        let resp = send(&app, rq(m, p).body(Body::empty()).unwrap()).await;
        assert_eq!(resp.status, StatusCode::UNAUTHORIZED, "{m} {p}");
        assert!(!resp.body.contains("Tasks"), "{m} {p}");
    }
}

#[tokio::test]
async fn signed_in_the_registry_is_served_uncached_and_read_only() {
    let rig = Rig::new();
    let app = router(rig.state().with_registry(Arc::new(Fixed(sample()))));
    let cookie = rig.first_session(&app, &phone()).await;
    let r = send(&app, get("/api/v1/registry", Some(&cookie))).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json(), sample());
    assert_eq!(r.headers["cache-control"], "no-store");
    let r = send(
        &app,
        rq("POST", "/api/v1/registry")
            .header("cookie", &cookie)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    let r = send(&app, get("/api/v1/registry?kind=task", Some(&cookie))).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn without_a_source_it_is_501_after_the_gate() {
    let rig = Rig::new();
    let app = router(rig.state());
    let cookie = rig.first_session(&app, &phone()).await;
    let r = send(&app, get("/api/v1/registry", Some(&cookie))).await;
    assert_eq!(r.status, StatusCode::NOT_IMPLEMENTED);
}
