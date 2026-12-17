//! Tests for `GET /api/v1/devices`. Synthetic data only.

use crate::DeviceSource;
use crate::StatusCode;
use crate::router;
use crate::test_support::{Rig, get, phone, rq, send};
use axum::body::Body;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Fixed(Value, AtomicUsize);

impl DeviceSource for Fixed {
    fn view(&self) -> Value {
        self.1.fetch_add(1, Ordering::SeqCst);
        self.0.clone()
    }
}

fn sample() -> Value {
    json!({
        "at_ms": 1000,
        "reach": true,
        "devices": [{"id": "DV-1", "state": "ready", "name": "Synthetic bench",
                     "job": "test bench", "system": "Synthetic Linux", "notes": "",
                     "addresses": ["192.0.2.10"], "port": 22, "login": "claude",
                     "tags": [], "up": true, "checked_ms": 900, "last_used_ms": null,
                     "jobs": []}]
    })
}

#[tokio::test]
async fn signed_out_the_devices_route_is_401_for_every_method_and_query() {
    let rig = Rig::new();
    let src = Arc::new(Fixed(sample(), AtomicUsize::new(0)));
    let app = router(rig.state().with_devices(src.clone()));
    for (m, p) in [
        ("GET", "/api/v1/devices"),
        ("GET", "/api/v1/devices?x=1"),
        ("POST", "/api/v1/devices"),
        ("DELETE", "/api/v1/devices"),
    ] {
        let resp = send(&app, rq(m, p).body(Body::empty()).unwrap()).await;
        assert_eq!(resp.status, StatusCode::UNAUTHORIZED, "{m} {p}");
        assert_eq!(resp.headers["cache-control"], "no-store");
        assert!(!resp.body.contains("Synthetic bench"), "{m} {p}");
    }
    assert_eq!(src.1.load(Ordering::SeqCst), 0, "nothing was read");
}

#[tokio::test]
async fn signed_in_the_devices_are_served_uncached_and_read_only() {
    let rig = Rig::new();
    let app = router(
        rig.state()
            .with_devices(Arc::new(Fixed(sample(), AtomicUsize::new(0)))),
    );
    let cookie = rig.first_session(&app, &phone()).await;
    let r = send(&app, get("/api/v1/devices", Some(&cookie))).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json(), sample());
    assert_eq!(r.headers["cache-control"], "no-store");
    // other methods are the same not-found as any unknown route
    for m in ["POST", "PUT", "DELETE", "PATCH"] {
        let r = send(
            &app,
            rq(m, "/api/v1/devices")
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
    let app = router(rig.state().with_devices(src.clone()));
    let cookie = rig.first_session(&app, &phone()).await;
    for q in ["?device=DV-1", "?x", "?limit=1&limit=2"] {
        let r = send(&app, get(&format!("/api/v1/devices{q}"), Some(&cookie))).await;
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
    let r = send(&app, get("/api/v1/devices", Some(&cookie))).await;
    assert_eq!(r.status, StatusCode::NOT_IMPLEMENTED);
    let r = send(
        &app,
        rq("GET", "/api/v1/devices").body(Body::empty()).unwrap(),
    )
    .await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
}
