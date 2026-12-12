//! Tests for `GET /api/v1/status-updates`. Synthetic data only.

use crate::test_support::{Rig, get, phone, rq, send};
use crate::{StatusCode, StatusQuery, StatusSource, router};
use axum::body::Body;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

const PATH: &str = "/api/v1/status-updates";

#[derive(Default)]
struct Fixed(Mutex<Vec<StatusQuery>>);

impl StatusSource for Fixed {
    fn list(&self, q: &StatusQuery) -> Value {
        self.0.lock().unwrap().push(q.clone());
        json!({"now_ms": 1, "total": 1, "next": null,
               "updates": [{"id": "SU-1", "title": "Synthetic update"}]})
    }
}

#[tokio::test]
async fn signed_out_it_is_401_for_every_method_and_query_and_nothing_is_read() {
    let rig = Rig::new();
    let src = Arc::new(Fixed::default());
    let app = router(rig.state().with_status_updates(src.clone()));
    for (m, q) in [
        ("GET", ""),
        ("GET", "?limit=0"),
        ("POST", ""),
        ("DELETE", ""),
    ] {
        let r = send(
            &app,
            rq(m, &format!("{PATH}{q}")).body(Body::empty()).unwrap(),
        )
        .await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{m} {q}");
        assert!(!r.body.contains("Synthetic update"), "{m} {q}");
    }
    assert!(src.0.lock().unwrap().is_empty());
}

#[tokio::test]
async fn signed_in_a_page_is_served_uncached_with_the_query_it_asked_for() {
    let rig = Rig::new();
    let src = Arc::new(Fixed::default());
    let app = router(rig.state().with_status_updates(src.clone()));
    let cookie = rig.first_session(&app, &phone()).await;
    for q in ["", "?limit=50&before=SU-12"] {
        let r = send(&app, get(&format!("{PATH}{q}"), Some(&cookie))).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        assert_eq!(r.headers["cache-control"], "no-store");
        assert_eq!(r.json()["updates"][0]["id"], "SU-1");
    }
    assert_eq!(
        *src.0.lock().unwrap(),
        [
            StatusQuery {
                limit: 10,
                before: None
            },
            StatusQuery {
                limit: 50,
                before: Some(12)
            }
        ]
    );
    // read only: any other method is the same not-found as an unknown route
    let post = rq("POST", PATH)
        .header("cookie", &cookie)
        .body(Body::empty())
        .unwrap();
    assert_eq!(send(&app, post).await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_bad_query_is_a_400_and_nothing_is_read() {
    let rig = Rig::new();
    let src = Arc::new(Fixed::default());
    let app = router(rig.state().with_status_updates(src.clone()));
    let cookie = rig.first_session(&app, &phone()).await;
    for q in [
        "limit=0",
        "limit=51",
        "limit=x",
        "limit",
        "limit=1&limit=2",
        "before=12",
        "before=FT-1",
        "before=SU-0",
        "before=SU-",
        "x=1",
    ] {
        let r = send(&app, get(&format!("{PATH}?{q}"), Some(&cookie))).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{q}");
    }
    assert!(src.0.lock().unwrap().is_empty());
}

#[tokio::test]
async fn without_a_source_it_is_501_after_the_gate() {
    let rig = Rig::new();
    let app = router(rig.state());
    let cookie = rig.first_session(&app, &phone()).await;
    let r = send(&app, get(PATH, Some(&cookie))).await;
    assert_eq!(r.status, StatusCode::NOT_IMPLEMENTED);
    let r = send(&app, rq("GET", PATH).body(Body::empty()).unwrap()).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
}
