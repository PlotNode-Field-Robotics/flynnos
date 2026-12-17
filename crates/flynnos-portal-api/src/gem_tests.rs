//! Tests for `GET /api/v1/gem` and `GET /api/v1/gem/{kind}/{name}`.
//! Synthetic pages only.

use crate::GemSource;
use crate::StatusCode;
use crate::router;
use crate::test_support::{Rig, get, phone, rq, send};
use axum::body::Body;
use serde_json::{Value, json};
use std::sync::Arc;

struct Fixed;

impl GemSource for Fixed {
    fn list(&self) -> Value {
        json!({"count": 1, "pages": [
            {"kind": "demo", "slug": "hello", "id": "hello", "summary": "A synthetic page", "stub": false}
        ]})
    }
    fn page(&self, kind: &str, slug: &str) -> Option<Value> {
        (kind == "demo" && slug == "hello").then(|| {
            json!({"kind": "demo", "slug": "hello", "id": "hello",
                   "summary": "A synthetic page", "body": "# hello\n\nText.\n"})
        })
    }
    fn search(&self, q: &str) -> Value {
        json!({"count": 1, "pages": [{"kind": "demo", "slug": "hello", "rank": 2, "line": q}]})
    }
}

#[tokio::test]
async fn the_search_takes_one_text_and_nothing_else() {
    let rig = Rig::new();
    let app = router(rig.state().with_gem(Arc::new(Fixed)));
    let cookie = rig.first_session(&app, &phone()).await;
    let r = send(
        &app,
        get("/api/v1/gem/search?q=face%20id%C3%A9", Some(&cookie)),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json()["pages"][0]["line"], "face id\u{e9}");
    assert_eq!(r.headers["cache-control"], "no-store");
    let long = format!("?q={}", "a".repeat(101));
    for q in [
        "", "?", "?q=", "?q=%20", "?x=a", "?q=a&x=b", "?q=%zz", "?q=%0a", &long,
    ] {
        let r = send(&app, get(&format!("/api/v1/gem/search{q}"), Some(&cookie))).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{q}");
    }
}

#[tokio::test]
async fn signed_out_both_routes_are_401_for_every_method() {
    let rig = Rig::new();
    let app = router(rig.state().with_gem(Arc::new(Fixed)));
    for (m, p) in [
        ("GET", "/api/v1/gem"),
        ("GET", "/api/v1/gem/demo/hello"),
        ("GET", "/api/v1/gem/demo/nope"),
        ("GET", "/api/v1/gem/search?q=synthetic"),
        ("POST", "/api/v1/gem/search?q=synthetic"),
        ("POST", "/api/v1/gem"),
        ("DELETE", "/api/v1/gem/demo/hello"),
    ] {
        let resp = send(&app, rq(m, p).body(Body::empty()).unwrap()).await;
        assert_eq!(resp.status, StatusCode::UNAUTHORIZED, "{m} {p}");
        assert!(!resp.body.contains("synthetic"), "{m} {p}");
    }
}

#[tokio::test]
async fn signed_in_the_list_is_served_uncached() {
    let rig = Rig::new();
    let app = router(rig.state().with_gem(Arc::new(Fixed)));
    let cookie = rig.first_session(&app, &phone()).await;
    let r = send(&app, get("/api/v1/gem", Some(&cookie))).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json()["pages"][0]["summary"], "A synthetic page");
    assert_eq!(r.headers["cache-control"], "no-store");
    let r = send(&app, get("/api/v1/gem?x=1", Some(&cookie))).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn signed_in_one_page_is_its_markdown() {
    let rig = Rig::new();
    let app = router(rig.state().with_gem(Arc::new(Fixed)));
    let cookie = rig.first_session(&app, &phone()).await;
    let r = send(&app, get("/api/v1/gem/demo/hello", Some(&cookie))).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json()["body"], "# hello\n\nText.\n");
    assert_eq!(r.headers["cache-control"], "no-store");
}

#[tokio::test]
async fn unknown_or_odd_names_are_404_and_writes_are_not_routes() {
    let rig = Rig::new();
    let app = router(rig.state().with_gem(Arc::new(Fixed)));
    let cookie = rig.first_session(&app, &phone()).await;
    for p in [
        "/api/v1/gem/demo/nope",
        "/api/v1/gem/nokind/hello",
        "/api/v1/gem/demo/..",
        "/api/v1/gem/../hello",
        "/api/v1/gem/demo/he%2Fllo",
        "/api/v1/gem/demo/hello/extra",
        "/api/v1/gem/demo",
        "/api/v1/gem/demo/%2e%2e%2f%2e%2e%2fetc",
    ] {
        let r = send(&app, get(p, Some(&cookie))).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{p}");
    }
    for m in ["POST", "PUT", "DELETE"] {
        let r = send(
            &app,
            rq(m, "/api/v1/gem/demo/hello")
                .header("cookie", &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{m}");
    }
}

#[tokio::test]
async fn without_a_source_the_routes_are_501_after_the_gate() {
    let rig = Rig::new();
    let app = router(rig.state());
    let cookie = rig.first_session(&app, &phone()).await;
    let r = send(&app, get("/api/v1/gem", Some(&cookie))).await;
    assert_eq!(r.status, StatusCode::NOT_IMPLEMENTED);
}
