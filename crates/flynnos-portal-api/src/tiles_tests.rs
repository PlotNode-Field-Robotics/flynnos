//! Tests for `GET /api/v1/tiles`. Synthetic data only.

use crate::StatusCode;
use crate::TileSource;
use crate::router;
use crate::test_support::{Rig, get, phone, rq, send};
use axum::body::Body;
use serde_json::{Value, json};
use std::sync::Arc;

struct Fixed(Value);

impl TileSource for Fixed {
    fn view(&self) -> Value {
        self.0.clone()
    }
}

fn sample() -> Value {
    json!({
        "configured": true,
        "source": "home_assistant",
        "provenance": "outside",
        "link": "up",
        "tiles": [{"id": "power", "state": "fresh", "entities": []}]
    })
}

#[tokio::test]
async fn signed_out_the_tiles_route_is_401_for_every_method_and_query() {
    let rig = Rig::new();
    let app = router(rig.state().with_tiles(Arc::new(Fixed(sample()))));
    for (m, p) in [
        ("GET", "/api/v1/tiles"),
        ("GET", "/api/v1/tiles?x=1"),
        ("POST", "/api/v1/tiles"),
        ("DELETE", "/api/v1/tiles"),
    ] {
        let resp = send(&app, rq(m, p).body(Body::empty()).unwrap()).await;
        assert_eq!(resp.status, StatusCode::UNAUTHORIZED, "{m} {p}");
        assert!(!resp.body.contains("home_assistant"), "{m} {p}");
    }
}

#[tokio::test]
async fn signed_in_the_tiles_are_served_uncached() {
    let rig = Rig::new();
    let app = router(rig.state().with_tiles(Arc::new(Fixed(sample()))));
    let cookie = rig.first_session(&app, &phone()).await;
    let r = send(&app, get("/api/v1/tiles", Some(&cookie))).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json(), sample());
    assert_eq!(r.headers["cache-control"], "no-store");
    // read only: other methods are the same not-found as any unknown route
    let r = send(
        &app,
        rq("POST", "/api/v1/tiles")
            .header("cookie", &cookie)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    // no parameters
    let r = send(&app, get("/api/v1/tiles?entity=sensor.x", Some(&cookie))).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn without_a_source_it_is_501_after_the_gate() {
    let rig = Rig::new();
    let app = router(rig.state());
    let cookie = rig.first_session(&app, &phone()).await;
    let r = send(&app, get("/api/v1/tiles", Some(&cookie))).await;
    assert_eq!(r.status, StatusCode::NOT_IMPLEMENTED);
}
