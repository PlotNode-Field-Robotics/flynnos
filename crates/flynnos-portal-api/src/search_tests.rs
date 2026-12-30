//! Tests for `GET /api/v1/search`. Synthetic data only.

use crate::SearchSource;
use crate::StatusCode;
use crate::router;
use crate::test_support::{Rig, get, phone, rq, send};
use axum::body::Body;
use serde_json::{Value, json};
use std::sync::Arc;

struct Echo;

impl SearchSource for Echo {
    fn search(&self, q: &str, types: &[String], open: Option<bool>) -> Value {
        json!({"q": q, "types": types, "open": open})
    }
}

#[tokio::test]
async fn signed_in_the_search_gets_its_text_and_filters() {
    let rig = Rig::new();
    let app = router(rig.state().with_search(Arc::new(Echo)));
    let cookie = rig.first_session(&app, &phone()).await;
    let r = send(
        &app,
        get(
            "/api/v1/search?q=synthetic%20pump&types=tickets%2Ccodex&state=open",
            Some(&cookie),
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(
        r.json(),
        json!({"q": "synthetic pump", "types": ["tickets", "codex"], "open": true})
    );
    assert_eq!(r.headers["cache-control"], "no-store");
    let long = format!("?q={}", "a".repeat(201));
    for q in [
        "",
        "?",
        "?q=",
        "?q=%20",
        "?x=a",
        "?q=a&x=b",
        "?q=a&q=b",
        "?q=%zz",
        "?q=a&state=new",
        "?q=a&types=",
        "?q=a&types=A",
        &long,
    ] {
        let r = send(&app, get(&format!("/api/v1/search{q}"), Some(&cookie))).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{q}");
    }
}

#[tokio::test]
async fn signed_out_the_search_is_401_and_says_nothing() {
    let rig = Rig::new();
    let app = router(rig.state().with_search(Arc::new(Echo)));
    for m in ["GET", "POST"] {
        let resp = send(
            &app,
            rq(m, "/api/v1/search?q=synthetic")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(resp.status, StatusCode::UNAUTHORIZED, "{m}");
        assert!(!resp.body.contains("synthetic"), "{m}");
    }
}
