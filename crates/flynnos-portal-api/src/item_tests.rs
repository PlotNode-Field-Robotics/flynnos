//! Tests for the item route (stage 5). Synthetic data only.

use crate::item::fixed::FixedItems;
use crate::item::id_shape_ok;
use crate::test_support::{Rig, phone, rq, send};
use crate::{StatusCode, router};
use axum::Router;
use axum::body::Body;
use std::sync::Arc;

struct Rigged {
    _rig: Rig,
    app: Router,
    cookie: String,
    items: Arc<FixedItems>,
}

async fn rigged() -> Rigged {
    let rig = Rig::new();
    let items = Arc::new(FixedItems::default());
    let app = router(rig.state().with_items(items.clone()));
    let cookie = rig.first_session(&app, &phone()).await;
    Rigged {
        _rig: rig,
        app,
        cookie,
        items,
    }
}

fn get(path: &str, cookie: Option<&str>) -> http::Request<Body> {
    let mut b = rq("GET", path);
    if let Some(c) = cookie {
        b = b.header("cookie", c);
    }
    b.body(Body::empty()).unwrap()
}

#[test]
fn the_id_shape() {
    for ok in ["FT-1", "AS-142", "CDX-7", "F-058"] {
        assert!(id_shape_ok(ok), "{ok}");
    }
    for bad in [
        "",
        "ft-1",
        "FT-",
        "-1",
        "FT1",
        "FTXX-1",
        "FT-1a",
        "FT-1/2",
        "FT-1234567890123",
        "FT--1",
    ] {
        assert!(!id_shape_ok(bad), "{bad}");
    }
}

#[tokio::test]
async fn signed_out_is_401_and_reads_nothing() {
    let r = rigged().await;
    for p in [
        "/api/v1/items/FT-1",
        "/api/v1/items/nonsense",
        "/api/v1/items/FT-9",
    ] {
        let resp = send(&r.app, get(p, None)).await;
        assert_eq!(resp.status, StatusCode::UNAUTHORIZED, "{p}");
        assert_eq!(resp.headers["cache-control"], "no-store");
        assert!(resp.body.contains("sign_in_required"), "{}", resp.body);
    }
    let post = rq("POST", "/api/v1/items/FT-1")
        .body(Body::empty())
        .unwrap();
    assert_eq!(send(&r.app, post).await.status, StatusCode::UNAUTHORIZED);
    assert!(r.items.asked.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_signed_in_read_is_no_store_and_asks_the_source_once() {
    let r = rigged().await;
    let resp = send(&r.app, get("/api/v1/items/FT-1", Some(&r.cookie))).await;
    assert_eq!(resp.status, StatusCode::OK, "{}", resp.body);
    assert_eq!(resp.headers["cache-control"], "no-store");
    assert_eq!(resp.json()["id"], "FT-1");
    assert_eq!(*r.items.asked.lock().unwrap(), ["FT-1"]);
}

#[tokio::test]
async fn bad_ids_are_400_and_unknown_ids_are_404() {
    let r = rigged().await;
    for p in [
        "/api/v1/items/ft-1",
        "/api/v1/items/FT-x",
        "/api/v1/items/FT-1?x=1",
        "/api/v1/items/FT-1?at=0",
        "/api/v1/items/FT-1?at=",
        "/api/v1/items/FT-1?at=1&x=2",
        "/api/v1/items/FT-1?at=-1",
        "/api/v1/items/FT-1?at=9999999999",
    ] {
        let resp = send(&r.app, get(p, Some(&r.cookie))).await;
        assert_eq!(resp.status, StatusCode::BAD_REQUEST, "{p}");
    }
    let resp = send(&r.app, get("/api/v1/items/FT-99", Some(&r.cookie))).await;
    assert_eq!(resp.status, StatusCode::NOT_FOUND);
    assert!(resp.body.contains("not_found"));
    // only the well formed, unknown id reached the source
    assert_eq!(*r.items.asked.lock().unwrap(), ["FT-99"]);
}

#[tokio::test]
async fn other_methods_are_not_this_route() {
    let r = rigged().await;
    let req = rq("DELETE", "/api/v1/items/FT-1")
        .header("cookie", &r.cookie)
        .body(Body::empty())
        .unwrap();
    let resp = send(&r.app, req).await;
    assert_ne!(resp.status, StatusCode::OK);
    assert!(r.items.asked.lock().unwrap().is_empty());
}

#[tokio::test]
async fn without_a_source_it_says_not_implemented_after_the_gate() {
    let rig = Rig::new();
    let app = router(rig.state());
    let cookie = rig.first_session(&app, &phone()).await;
    let resp = send(&app, get("/api/v1/items/FT-1", Some(&cookie))).await;
    assert_eq!(resp.status, StatusCode::NOT_IMPLEMENTED);
}

/// C6 (FT-1033): `?at=N` reads an old version, and nothing else is taken.
#[tokio::test]
async fn at_reads_an_old_version() {
    let r = rigged().await;
    let resp = send(&r.app, get("/api/v1/items/FT-1?at=1", Some(&r.cookie))).await;
    assert_eq!(resp.status, StatusCode::OK, "{}", resp.body);
    assert_eq!(resp.headers["cache-control"], "no-store");
    assert_eq!(resp.json()["at"], 1);
    let resp = send(&r.app, get("/api/v1/items/FT-1?at=7", Some(&r.cookie))).await;
    assert_eq!(resp.status, StatusCode::NOT_FOUND);
    assert_eq!(*r.items.asked.lock().unwrap(), ["FT-1@1", "FT-1@7"]);
}
