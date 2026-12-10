//! Tests for the Home routes (stage 3). Synthetic data only.

use crate::home::fixed::FixedHome;
use crate::test_support::{Rig, phone, post, rq, send};
use crate::{DigestQuery, StatusCode, router};
use axum::Router;
use axum::body::Body;
use serde_json::json;
use std::sync::Arc;

struct Rigged {
    /// kept alive: it owns the sign-in service the app's gate talks to
    _rig: Rig,
    app: Router,
    cookie: String,
    home: Arc<FixedHome>,
}

async fn rigged(head: u64) -> Rigged {
    let rig = Rig::new();
    let home = Arc::new(FixedHome {
        head,
        ..FixedHome::default()
    });
    let app = router(rig.state().with_home(home.clone()));
    let cookie = rig.first_session(&app, &phone()).await;
    Rigged {
        _rig: rig,
        app,
        cookie,
        home,
    }
}

fn get_home(path: &str, cookie: &str) -> http::Request<Body> {
    rq("GET", path)
        .header("cookie", cookie)
        .body(Body::empty())
        .unwrap()
}

#[tokio::test]
async fn signed_out_every_home_route_is_401_and_reads_nothing() {
    let r = rigged(10).await;
    for (m, p) in [
        ("GET", "/api/v1/home/digest"),
        ("GET", "/api/v1/home/digest?hours=24"),
        ("GET", "/api/v1/home/digest?nonsense"),
        ("GET", "/api/v1/home/health"),
        ("POST", "/api/v1/home/caught-up"),
        ("GET", "/api/v1/home/caught-up"),
        ("POST", "/api/v1/home/digest"),
    ] {
        let req = rq(m, p).body(Body::empty()).unwrap();
        let resp = send(&r.app, req).await;
        assert_eq!(resp.status, StatusCode::UNAUTHORIZED, "{m} {p}");
        assert_eq!(resp.headers["cache-control"], "no-store");
        assert!(resp.body.contains("sign_in_required"), "{}", resp.body);
    }
    let resp = send(
        &r.app,
        post("/api/v1/home/caught-up", &json!({"head": 3}), None),
    )
    .await;
    assert_eq!(resp.status, StatusCode::UNAUTHORIZED);
    assert!(r.home.asked.lock().unwrap().is_empty());
    assert!(r.home.marks.lock().unwrap().is_empty());
}

#[tokio::test]
async fn without_a_source_the_routes_say_not_implemented_after_the_gate() {
    let rig = Rig::new();
    let app = router(rig.state());
    let cookie = rig.first_session(&app, &phone()).await;
    for p in ["/api/v1/home/digest", "/api/v1/home/health"] {
        let resp = send(&app, get_home(p, &cookie)).await;
        assert_eq!(resp.status, StatusCode::NOT_IMPLEMENTED, "{p}");
    }
}

#[tokio::test]
async fn the_digest_passes_the_look_back_and_refuses_bad_queries() {
    let r = rigged(10).await;
    let resp = send(&r.app, get_home("/api/v1/home/digest", &r.cookie)).await;
    assert_eq!(resp.status, StatusCode::OK, "{}", resp.body);
    assert_eq!(resp.json()["head"], 10);
    assert_eq!(resp.headers["cache-control"], "no-store");

    let resp = send(&r.app, get_home("/api/v1/home/digest?since=4", &r.cookie)).await;
    assert_eq!(resp.status, StatusCode::OK);
    let resp = send(&r.app, get_home("/api/v1/home/digest?hours=72", &r.cookie)).await;
    assert_eq!(resp.status, StatusCode::OK);
    let asked = r.home.asked.lock().unwrap().clone();
    assert_eq!(
        asked,
        [
            DigestQuery::default(),
            DigestQuery {
                since: Some(4),
                hours: None
            },
            DigestQuery {
                since: None,
                hours: Some(72)
            },
        ]
    );

    for q in [
        "?since=x",
        "?since=",
        "?hours=0",
        "?hours=721",
        "?hours=1&since=2",
        "?other=1",
        "?since=-1",
    ] {
        let resp = send(
            &r.app,
            get_home(&format!("/api/v1/home/digest{q}"), &r.cookie),
        )
        .await;
        assert_eq!(resp.status, StatusCode::BAD_REQUEST, "{q}");
    }
    // none of the bad ones reached the source
    assert_eq!(r.home.asked.lock().unwrap().len(), 3);
}

#[tokio::test]
async fn caught_up_moves_the_mark_and_refuses_a_position_past_the_ledger() {
    let r = rigged(10).await;
    let resp = send(
        &r.app,
        post(
            "/api/v1/home/caught-up",
            &json!({"head": 10}),
            Some(&r.cookie),
        ),
    )
    .await;
    assert_eq!(resp.status, StatusCode::OK, "{}", resp.body);
    assert_eq!(*r.home.marks.lock().unwrap(), [10]);

    let resp = send(
        &r.app,
        post(
            "/api/v1/home/caught-up",
            &json!({"head": 11}),
            Some(&r.cookie),
        ),
    )
    .await;
    assert_eq!(resp.status, StatusCode::CONFLICT);
    assert!(resp.body.contains("ahead_of_ledger"));

    // a body with anything else, or no head, is refused and writes nothing
    for body in [
        json!({}),
        json!({"head": 1, "extra": true}),
        json!({"head": "1"}),
    ] {
        let resp = send(
            &r.app,
            post("/api/v1/home/caught-up", &body, Some(&r.cookie)),
        )
        .await;
        assert_eq!(resp.status, StatusCode::BAD_REQUEST, "{body}");
    }
    assert_eq!(*r.home.marks.lock().unwrap(), [10]);
}

#[tokio::test]
async fn the_health_route_returns_the_sources_answer() {
    let r = rigged(1).await;
    let resp = send(&r.app, get_home("/api/v1/home/health", &r.cookie)).await;
    assert_eq!(resp.status, StatusCode::OK, "{}", resp.body);
    assert!(resp.json()["devices"]["targets"].is_array());
}
