//! Tests for `GET /api/v1/codex` (Codex C3, FT-1030). Synthetic data only.

use crate::test_support::{Rig, get, phone, rq, send};
use crate::{CodexSource, StatusCode, router};
use axum::body::Body;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

const PATH: &str = "/api/v1/codex";

#[derive(Default)]
struct Fixed {
    asked: Mutex<Vec<Option<String>>>,
}

impl CodexSource for Fixed {
    fn landing(&self, q: Option<&str>) -> Value {
        self.asked.lock().unwrap().push(q.map(str::to_string));
        json!({"count": 1, "waiting_files": 0,
               "cards": [{"id": "CDX-1", "title": "Synthetic article"}]})
    }
}

#[tokio::test]
async fn signed_out_it_is_401_and_nothing_is_read() {
    let rig = Rig::new();
    let src = Arc::new(Fixed::default());
    let app = router(rig.state().with_codex(src.clone()));
    for (m, p) in [
        ("GET", PATH.to_string()),
        ("GET", format!("{PATH}?q=solar")),
        ("GET", format!("{PATH}?nope=1")),
        ("POST", PATH.to_string()),
    ] {
        let r = send(&app, rq(m, &p).body(Body::empty()).unwrap()).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{m} {p}");
        assert!(!r.body.contains("Synthetic"), "{m} {p}");
    }
    assert!(src.asked.lock().unwrap().is_empty());
}

#[tokio::test]
async fn signed_in_the_landing_is_served_uncached_with_the_words_asked_for() {
    let rig = Rig::new();
    let src = Arc::new(Fixed::default());
    let app = router(rig.state().with_codex(src.clone()));
    let cookie = rig.first_session(&app, &phone()).await;
    for q in ["", "?q=", "?q=eg4+firmware%20tag%3Asolar"] {
        let r = send(&app, get(&format!("{PATH}{q}"), Some(&cookie))).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        assert_eq!(r.headers["cache-control"], "no-store");
        assert_eq!(r.json()["cards"][0]["id"], "CDX-1");
    }
    assert_eq!(
        *src.asked.lock().unwrap(),
        [None, None, Some("eg4 firmware tag:solar".to_string())]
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
    let app = router(rig.state().with_codex(src.clone()));
    let cookie = rig.first_session(&app, &phone()).await;
    let long = format!("q={}", "a".repeat(301));
    for q in ["q=a&q=b", "tag=solar", "q=%ZZ", "q=a%0Ab", long.as_str()] {
        let r = send(&app, get(&format!("{PATH}?{q}"), Some(&cookie))).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{q}");
    }
    assert!(src.asked.lock().unwrap().is_empty());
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
