//! Tests for `GET /api/v1/github`. Synthetic data only.

use crate::GithubSource;
use crate::StatusCode;
use crate::github::scrub;
use crate::router;
use crate::test_support::{Rig, get, phone, rq, send};
use axum::body::Body;
use serde_json::{Value, json};
use std::sync::Arc;

struct Fixed(Value);

impl GithubSource for Fixed {
    fn view(&self) -> Value {
        self.0.clone()
    }
}

fn sample() -> Value {
    json!({
        "configured": true,
        "reported": true,
        "stale": false,
        "provenance": "outside",
        "source": "GitHub, observed by PERISCOPE (titles are outside text)",
        "repos": [{"repo": "example/app", "name": "app", "main_state": "green",
                   "open_prs": [{"pr": 7, "title": "synthetic title", "draft": false}]}],
        "errors": [],
    })
}

#[tokio::test]
async fn signed_out_the_github_route_is_401_for_every_method_and_query() {
    let rig = Rig::new();
    let app = router(rig.state().with_github(Arc::new(Fixed(sample()))));
    for (m, p) in [
        ("GET", "/api/v1/github"),
        ("GET", "/api/v1/github?x=1"),
        ("POST", "/api/v1/github"),
        ("DELETE", "/api/v1/github"),
    ] {
        let resp = send(&app, rq(m, p).body(Body::empty()).unwrap()).await;
        assert_eq!(resp.status, StatusCode::UNAUTHORIZED, "{m} {p}");
        assert!(!resp.body.contains("example/app"), "{m} {p}");
    }
}

#[tokio::test]
async fn signed_in_it_is_served_uncached_read_only_and_without_parameters() {
    let rig = Rig::new();
    let app = router(rig.state().with_github(Arc::new(Fixed(sample()))));
    let cookie = rig.first_session(&app, &phone()).await;
    let r = send(&app, get("/api/v1/github", Some(&cookie))).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json(), sample());
    assert_eq!(r.headers["cache-control"], "no-store");
    for m in ["POST", "PUT", "DELETE"] {
        let r = send(
            &app,
            rq(m, "/api/v1/github")
                .header("cookie", &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{m}");
    }
    let r = send(&app, get("/api/v1/github?repo=example/app", Some(&cookie))).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_stale_answer_is_passed_on_as_stale_never_hidden() {
    let rig = Rig::new();
    let stale = json!({
        "configured": true, "reported": true, "stale": true, "stale_after_s": 600,
        "age_s": 7200, "repos": [], "errors": [],
    });
    let app = router(rig.state().with_github(Arc::new(Fixed(stale.clone()))));
    let cookie = rig.first_session(&app, &phone()).await;
    let r = send(&app, get("/api/v1/github", Some(&cookie))).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json()["stale"], true);
    assert_eq!(r.json()["age_s"], 7200);
}

#[tokio::test]
async fn errors_are_passed_through_without_urls_or_credentials() {
    let rig = Rig::new();
    let v = json!({
        "configured": true, "reported": true, "stale": false,
        "repos": [{"repo": "example/app", "error":
            "rate limited; see https://user:hunter2@api.example.test/x?access_token=abc"}],
        "errors": [
            {"repo": "app", "error": "bad credentials: Bearer ghp_0123456789abcdef"},
            {"repo": "app", "error": "request failed with token abc123 for api.example.test"},
            {"repo": "lab", "error": "timed out"},
        ],
    });
    let app = router(rig.state().with_github(Arc::new(Fixed(v))));
    let cookie = rig.first_session(&app, &phone()).await;
    let r = send(&app, get("/api/v1/github", Some(&cookie))).await;
    assert_eq!(r.status, StatusCode::OK);
    for needle in ["hunter2", "ghp_", "abc123", "access_token", "https://", "@"] {
        assert!(!r.body.contains(needle), "leaked {needle}: {}", r.body);
    }
    let j = r.json();
    assert_eq!(j["errors"][2]["error"], "timed out");
    assert!(
        j["errors"][0]["error"]
            .as_str()
            .unwrap()
            .starts_with("bad credentials:")
    );
}

#[test]
fn scrub_removes_addresses_and_credentials_and_cuts_long_lines() {
    assert_eq!(scrub("plain failure"), "plain failure");
    assert_eq!(scrub("GET https://x.test/a failed"), "GET [removed] failed");
    assert_eq!(
        scrub("Authorization: Bearer abc"),
        "Authorization: [removed] [removed]"
    );
    assert_eq!(scrub("token=abc failed"), "[removed] failed");
    assert_eq!(scrub("github_pat_AAAA used"), "[removed] used");
    assert!(scrub(&"x ".repeat(400)).chars().count() <= 160);
}

#[tokio::test]
async fn without_a_source_it_is_501_after_the_gate() {
    let rig = Rig::new();
    let app = router(rig.state());
    let cookie = rig.first_session(&app, &phone()).await;
    let r = send(&app, get("/api/v1/github", Some(&cookie))).await;
    assert_eq!(r.status, StatusCode::NOT_IMPLEMENTED);
}
