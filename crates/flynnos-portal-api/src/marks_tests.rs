//! Tests for `GET /api/v1/marks`. Synthetic data only.

use crate::test_support::{Rig, get, phone, rq, send};
use crate::{MarkQuery, MarkSource, StatusCode, router};
use axum::body::Body;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

const PATH: &str = "/api/v1/marks";

#[derive(Default)]
struct Fixed(Mutex<Vec<MarkQuery>>);

impl MarkSource for Fixed {
    fn list(&self, q: &MarkQuery) -> Value {
        self.0.lock().unwrap().push(q.clone());
        json!({"count": 1, "truncated": false, "marks": [
            {"id": "MK-1", "v": "v:1", "target": "gem:item-kind/bug", "style": "yellow",
             "quote": "Synthetic words", "before": null, "after": null, "section": null,
             "note": null, "created_ms": 1, "updated_ms": 1}]})
    }
}

#[tokio::test]
async fn signed_out_it_is_401_for_every_method_and_query_and_nothing_is_read() {
    let rig = Rig::new();
    let src = Arc::new(Fixed::default());
    let app = router(rig.state().with_marks(src.clone()));
    for (m, q) in [
        ("GET", ""),
        ("GET", "?target=gem:a/b"),
        ("GET", "?x=1"),
        ("POST", ""),
        ("DELETE", ""),
    ] {
        let r = send(
            &app,
            rq(m, &format!("{PATH}{q}")).body(Body::empty()).unwrap(),
        )
        .await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{m} {q}");
        assert!(!r.body.contains("Synthetic words"), "{m} {q}");
    }
    assert!(src.0.lock().unwrap().is_empty());
}

#[tokio::test]
async fn signed_in_the_list_is_served_uncached_with_the_filter_it_asked_for() {
    let rig = Rig::new();
    let src = Arc::new(Fixed::default());
    let app = router(rig.state().with_marks(src.clone()));
    let cookie = rig.first_session(&app, &phone()).await;
    for q in [
        "",
        "?target=gem:item-kind/bug",
        "?target=gem%3Aitem-kind%2Fbug",
    ] {
        let r = send(&app, get(&format!("{PATH}{q}"), Some(&cookie))).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        assert_eq!(r.headers["cache-control"], "no-store");
        let j = r.json();
        assert_eq!(j["count"], 1);
        assert_eq!(j["marks"][0]["id"], "MK-1");
        assert_eq!(j["truncated"], false);
    }
    let want = |t: Option<&str>| MarkQuery {
        target: t.map(str::to_owned),
    };
    assert_eq!(
        *src.0.lock().unwrap(),
        [
            want(None),
            want(Some("gem:item-kind/bug")),
            want(Some("gem:item-kind/bug"))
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
    let app = router(rig.state().with_marks(src.clone()));
    let cookie = rig.first_session(&app, &phone()).await;
    let long = format!("target=gem:a/{}", "x".repeat(210));
    for q in [
        "target=",
        "target",
        "target=a&target=b",
        "target=a%zz",
        "target=a%00b",
        "x=1",
        "limit=5",
        long.as_str(),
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
