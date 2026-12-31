//! Tests for `GET /api/v1/assets`. Synthetic data only. What the answer holds
//! is the daemon's job and is tested there.

use crate::test_support::{Rig, get, phone, rq, send};
use crate::{AssetsSource, StatusCode, router};
use axum::body::Body;
use serde_json::{Value, json};
use std::sync::Arc;

struct Fixed;

impl AssetsSource for Fixed {
    fn view(&self) -> Value {
        json!({"total": 0, "assets": []})
    }
}

#[tokio::test]
async fn signed_out_or_with_a_bearer_the_route_is_401_and_says_nothing() {
    let rig = Rig::new();
    let app = router(rig.state().with_assets(Arc::new(Fixed)));
    for (m, p) in [
        ("GET", "/api/v1/assets"),
        ("GET", "/api/v1/assets?x=1"),
        ("POST", "/api/v1/assets"),
    ] {
        for bearer in [false, true] {
            let mut req = rq(m, p);
            if bearer {
                req = req.header("authorization", "Bearer not-a-real-token-value");
            }
            let r = send(&app, req.body(Body::empty()).unwrap()).await;
            assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{m} {p} {bearer}");
            assert_eq!(r.headers["cache-control"], "no-store", "{m} {p}");
            assert!(!r.body.contains("total"), "{m} {p}");
        }
    }
}

#[tokio::test]
async fn signed_in_it_is_served_uncached_and_takes_no_query() {
    let rig = Rig::new();
    let app = router(rig.state().with_assets(Arc::new(Fixed)));
    let cookie = rig.first_session(&app, &phone()).await;
    let r = send(&app, get("/api/v1/assets", Some(&cookie))).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json(), Fixed.view());
    assert_eq!(r.headers["cache-control"], "no-store");
    let r = send(&app, get("/api/v1/assets?x=1", Some(&cookie))).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn without_a_source_it_is_501_after_the_gate() {
    let rig = Rig::new();
    let app = router(rig.state());
    let cookie = rig.first_session(&app, &phone()).await;
    let r = send(&app, get("/api/v1/assets", Some(&cookie))).await;
    assert_eq!(r.status, StatusCode::NOT_IMPLEMENTED);
}
