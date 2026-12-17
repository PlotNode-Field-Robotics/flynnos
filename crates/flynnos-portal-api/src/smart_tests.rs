//! Tests for `GET /api/v1/smart` and `/api/v1/smart/{id}`. Synthetic data only.

use crate::SmartSource;
use crate::StatusCode;
use crate::router;
use crate::test_support::{Rig, get, phone, rq, send};
use axum::body::Body;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Fixed {
    asked: Mutex<Vec<String>>,
}

impl SmartSource for Fixed {
    fn list(&self) -> Value {
        json!({"filters": [{"id": "due-this-week", "label": "Due this week"}]})
    }
    fn run(&self, id: &str) -> Option<Value> {
        self.asked.lock().unwrap().push(id.to_string());
        (id == "due-this-week").then(|| {
            json!({"id": id, "label": "Due this week", "total": 1, "truncated": false,
                   "rows": [{"id": "FT-1", "kind": "task", "title": "Synthetic"}]})
        })
    }
}

#[tokio::test]
async fn signed_out_both_routes_are_401_for_every_method_and_query() {
    let rig = Rig::new();
    let src = Arc::new(Fixed::default());
    let app = router(rig.state().with_smart(src.clone()));
    for (m, p) in [
        ("GET", "/api/v1/smart"),
        ("GET", "/api/v1/smart/due-this-week"),
        ("GET", "/api/v1/smart/due-this-week?x=1"),
        ("GET", "/api/v1/smart/Not_An_Id"),
        ("POST", "/api/v1/smart/due-this-week"),
        ("DELETE", "/api/v1/smart"),
    ] {
        let resp = send(&app, rq(m, p).body(Body::empty()).unwrap()).await;
        assert_eq!(resp.status, StatusCode::UNAUTHORIZED, "{m} {p}");
        assert!(!resp.body.contains("Synthetic"), "{m} {p}");
    }
    assert!(src.asked.lock().unwrap().is_empty());
}

#[tokio::test]
async fn signed_in_the_list_and_a_run_are_served_uncached() {
    let rig = Rig::new();
    let app = router(rig.state().with_smart(Arc::new(Fixed::default())));
    let cookie = rig.first_session(&app, &phone()).await;
    let r = send(&app, get("/api/v1/smart", Some(&cookie))).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json()["filters"][0]["id"], "due-this-week");
    assert_eq!(r.headers["cache-control"], "no-store");
    let r = send(&app, get("/api/v1/smart/due-this-week", Some(&cookie))).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json()["rows"][0]["id"], "FT-1");
    assert_eq!(r.headers["cache-control"], "no-store");
}

#[tokio::test]
async fn bad_ids_queries_unknown_filters_and_writes_are_refused() {
    let rig = Rig::new();
    let src = Arc::new(Fixed::default());
    let app = router(rig.state().with_smart(src.clone()));
    let cookie = rig.first_session(&app, &phone()).await;
    let r = send(&app, get("/api/v1/smart/Not_An_Id", Some(&cookie))).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    let r = send(&app, get("/api/v1/smart?kind=task", Some(&cookie))).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    let r = send(&app, get("/api/v1/smart/nothing-here", Some(&cookie))).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    // a bad id or a query never reaches the source; only the well-formed one did
    assert_eq!(*src.asked.lock().unwrap(), vec!["nothing-here".to_string()]);
    let r = send(
        &app,
        rq("POST", "/api/v1/smart")
            .header("cookie", &cookie)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn without_a_source_it_is_501_after_the_gate() {
    let rig = Rig::new();
    let app = router(rig.state());
    let cookie = rig.first_session(&app, &phone()).await;
    for p in ["/api/v1/smart", "/api/v1/smart/due-this-week"] {
        let r = send(&app, get(p, Some(&cookie))).await;
        assert_eq!(r.status, StatusCode::NOT_IMPLEMENTED, "{p}");
    }
}
