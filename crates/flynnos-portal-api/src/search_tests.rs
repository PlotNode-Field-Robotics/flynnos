//! Tests for `GET /api/v1/search`. Synthetic data only.

use crate::SearchSource;
use crate::StatusCode;
use crate::router;
use crate::test_support::{Rig, get, phone, rq, send};
use axum::body::Body;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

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

/// Counts how many searches run at once.
#[derive(Default)]
struct Slow {
    running: AtomicUsize,
    most: AtomicUsize,
}

impl SearchSource for Slow {
    fn search(&self, _: &str, _: &[String], _: Option<bool>) -> Value {
        let now = self.running.fetch_add(1, SeqCst) + 1;
        self.most.fetch_max(now, SeqCst);
        std::thread::sleep(std::time::Duration::from_millis(100));
        self.running.fetch_sub(1, SeqCst);
        json!({})
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn searches_run_one_at_a_time() {
    let rig = Rig::new();
    let slow = Arc::new(Slow::default());
    let app = router(rig.state().with_search(slow.clone()));
    let cookie = rig.first_session(&app, &phone()).await;
    let ask = || send(&app, get("/api/v1/search?q=synthetic", Some(&cookie)));
    let (a, b, c) = tokio::join!(ask(), ask(), ask());
    for r in [a, b, c] {
        assert_eq!(r.status, StatusCode::OK);
    }
    assert_eq!(slow.most.load(SeqCst), 1);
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
