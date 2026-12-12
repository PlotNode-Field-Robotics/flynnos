//! Tests for `GET /api/v1/categories`. Synthetic data only.

use crate::test_support::{Rig, get, phone, rq, send};
use crate::{CategorySource, StatusCode, router};
use axum::body::Body;
use serde_json::{Value, json};
use std::sync::Arc;

const PATH: &str = "/api/v1/categories";

struct Fixed;

impl CategorySource for Fixed {
    fn list(&self) -> Value {
        json!({"unsorted_open": 2, "categories": [
            {"id": "CAT-1", "v": "v:1", "code": "home", "label": "Synthetic home", "hidden": false, "open": 3}]})
    }
}

#[tokio::test]
async fn signed_out_it_is_401_for_every_method_and_query() {
    let rig = Rig::new();
    let app = router(rig.state().with_categories(Arc::new(Fixed)));
    for (m, q) in [("GET", ""), ("GET", "?x=1"), ("POST", ""), ("DELETE", "")] {
        let r = send(
            &app,
            rq(m, &format!("{PATH}{q}")).body(Body::empty()).unwrap(),
        )
        .await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{m} {q}");
        assert!(!r.body.contains("Synthetic home"), "{m} {q}");
    }
}

#[tokio::test]
async fn signed_in_the_list_is_served_uncached_and_takes_no_parameters() {
    let rig = Rig::new();
    let app = router(rig.state().with_categories(Arc::new(Fixed)));
    let cookie = rig.first_session(&app, &phone()).await;
    let r = send(&app, get(PATH, Some(&cookie))).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.headers["cache-control"], "no-store");
    assert_eq!(r.json()["categories"][0]["label"], "Synthetic home");
    let r = send(&app, get(&format!("{PATH}?area=home"), Some(&cookie))).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn without_a_source_it_is_501_after_the_gate() {
    let rig = Rig::new();
    let app = router(rig.state());
    let cookie = rig.first_session(&app, &phone()).await;
    let r = send(&app, get(PATH, Some(&cookie))).await;
    assert_eq!(r.status, StatusCode::NOT_IMPLEMENTED);
}
