//! Tests for the decision register routes. Synthetic data only.

use crate::decisions::fixed::FixedDecisions;
use crate::test_support::{Rig, get, phone, rq, send};
use crate::{DecisionQuery, StatusCode, router};
use axum::Router;
use axum::body::Body;
use serde_json::json;
use std::sync::Arc;

struct Rigged {
    /// kept alive: it owns the sign-in service the app's gate talks to
    _rig: Rig,
    app: Router,
    cookie: String,
    src: Arc<FixedDecisions>,
}

async fn rigged() -> Rigged {
    let rig = Rig::new();
    let src = Arc::new(FixedDecisions {
        list: json!({"total": 1, "rows": [{"id": "F-2", "title": "Synthetic newer",
                     "status": "decided", "superseded": false,
                     "supersedes": [{"id": "F-1", "title": "Synthetic older"}]}]}),
        details: vec![(
            "F-2".into(),
            json!({"id": "F-2", "title": "Synthetic newer",
                   "words": {"text": "synthetic words", "label": "owner"}}),
        )],
        ..FixedDecisions::default()
    });
    let app = router(rig.state().with_decisions(src.clone()));
    let cookie = rig.first_session(&app, &phone()).await;
    Rigged {
        _rig: rig,
        app,
        cookie,
        src,
    }
}

#[tokio::test]
async fn signed_out_both_routes_are_401_and_read_nothing() {
    let r = rigged().await;
    for (m, p) in [
        ("GET", "/api/v1/decisions"),
        ("GET", "/api/v1/decisions?q=pump"),
        ("GET", "/api/v1/decisions?nonsense=1"),
        ("GET", "/api/v1/decisions?status=bogus"),
        ("GET", "/api/v1/decisions/F-2"),
        ("GET", "/api/v1/decisions/not-an-id"),
        ("POST", "/api/v1/decisions"),
        ("DELETE", "/api/v1/decisions/F-2"),
    ] {
        let resp = send(&r.app, rq(m, p).body(Body::empty()).unwrap()).await;
        assert_eq!(resp.status, StatusCode::UNAUTHORIZED, "{m} {p}");
        assert_eq!(resp.headers["cache-control"], "no-store");
        assert!(resp.body.contains("sign_in_required"), "{}", resp.body);
        assert!(!resp.body.contains("Synthetic"), "{}", resp.body);
    }
    assert!(r.src.asked.lock().unwrap().is_empty());
}

#[tokio::test]
async fn signed_in_the_list_and_the_detail_are_served_uncached() {
    let r = rigged().await;
    let resp = send(&r.app, get("/api/v1/decisions", Some(&r.cookie))).await;
    assert_eq!(resp.status, StatusCode::OK);
    assert_eq!(resp.headers["cache-control"], "no-store");
    assert_eq!(resp.headers["x-content-type-options"], "nosniff");
    assert_eq!(resp.json()["rows"][0]["supersedes"][0]["id"], "F-1");
    let resp = send(&r.app, get("/api/v1/decisions/F-2", Some(&r.cookie))).await;
    assert_eq!(resp.status, StatusCode::OK);
    assert_eq!(resp.headers["cache-control"], "no-store");
    assert_eq!(resp.json()["words"]["label"], "owner");
    // an id the source has nothing for
    let resp = send(&r.app, get("/api/v1/decisions/F-999", Some(&r.cookie))).await;
    assert_eq!(resp.status, StatusCode::NOT_FOUND);
    assert_eq!(resp.headers["cache-control"], "no-store");
}

#[tokio::test]
async fn the_query_is_decoded_and_checked_strictly() {
    let r = rigged().await;
    let resp = send(
        &r.app,
        get(
            "/api/v1/decisions?q=pi%205+board&status=decided",
            Some(&r.cookie),
        ),
    )
    .await;
    assert_eq!(resp.status, StatusCode::OK);
    assert_eq!(
        r.src.asked.lock().unwrap().last().unwrap(),
        &DecisionQuery {
            q: Some("pi 5 board".into()),
            status: Some("decided".into())
        }
    );
    // an empty q is no q
    let resp = send(&r.app, get("/api/v1/decisions?q=", Some(&r.cookie))).await;
    assert_eq!(resp.status, StatusCode::OK);
    assert_eq!(
        r.src.asked.lock().unwrap().last().unwrap(),
        &DecisionQuery::default()
    );
    let long = "a".repeat(101);
    for bad in [
        "/api/v1/decisions?x=1".to_string(),
        "/api/v1/decisions?status=bogus".to_string(),
        "/api/v1/decisions?status=decided&status=proposed".to_string(),
        "/api/v1/decisions?q=a&q=b".to_string(),
        "/api/v1/decisions?q=%zz".to_string(),
        "/api/v1/decisions?q=%ff%fe".to_string(),
        "/api/v1/decisions?q=a%00b".to_string(),
        format!("/api/v1/decisions?q={long}"),
        "/api/v1/decisions/F-2?x=1".to_string(),
        "/api/v1/decisions/PE-1".to_string(),
        "/api/v1/decisions/FT-1".to_string(),
        "/api/v1/decisions/F-".to_string(),
        "/api/v1/decisions/F-1234567".to_string(),
        "/api/v1/decisions/f-2".to_string(),
        "/api/v1/decisions/F-2x".to_string(),
    ] {
        let before = r.src.asked.lock().unwrap().len();
        let resp = send(&r.app, get(&bad, Some(&r.cookie))).await;
        assert_eq!(resp.status, StatusCode::BAD_REQUEST, "{bad}");
        assert_eq!(resp.headers["cache-control"], "no-store");
        assert_eq!(r.src.asked.lock().unwrap().len(), before, "{bad}");
    }
}

#[tokio::test]
async fn the_register_is_read_only() {
    let r = rigged().await;
    for (m, p) in [
        ("POST", "/api/v1/decisions"),
        ("PUT", "/api/v1/decisions/F-2"),
        ("DELETE", "/api/v1/decisions/F-2"),
    ] {
        let resp = send(
            &r.app,
            rq(m, p)
                .header("cookie", &r.cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(resp.status, StatusCode::NOT_FOUND, "{m} {p}");
    }
}

#[tokio::test]
async fn without_a_source_it_is_501_after_the_gate() {
    let rig = Rig::new();
    let app = router(rig.state());
    let cookie = rig.first_session(&app, &phone()).await;
    for p in ["/api/v1/decisions", "/api/v1/decisions/F-2"] {
        let resp = send(&app, get(p, Some(&cookie))).await;
        assert_eq!(resp.status, StatusCode::NOT_IMPLEMENTED, "{p}");
    }
    let resp = send(&app, get("/api/v1/decisions", None)).await;
    assert_eq!(resp.status, StatusCode::UNAUTHORIZED);
}
