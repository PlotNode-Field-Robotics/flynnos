//! Tests for the Kora routes. Synthetic data only.

use crate::KoraSource;
use crate::StatusCode;
use crate::router;
use crate::test_support::{Rig, get, phone, post, rq, send};
use axum::body::Body;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Fake {
    seen: Mutex<Vec<(String, BTreeMap<String, String>)>>,
    scores: Mutex<Vec<(String, String, String, String)>>,
    occurrences: Mutex<Vec<Option<i64>>>,
}

impl KoraSource for Fake {
    fn view(&self, what: &str, p: &BTreeMap<String, String>) -> Option<Value> {
        self.seen.lock().unwrap().push((what.into(), p.clone()));
        Some(json!({"view": what, "provenance": "outside"}))
    }
    fn score(
        &self,
        ns: &str,
        target: &str,
        verdict: &str,
        _: &str,
        by: &str,
        occurrence: Option<i64>,
    ) -> Result<Value, String> {
        if verdict == "maybe" {
            return Err("verdict is agreed, missed, wrong or noise".into());
        }
        self.scores
            .lock()
            .unwrap()
            .push((ns.into(), target.into(), verdict.into(), by.into()));
        self.occurrences.lock().unwrap().push(occurrence);
        Ok(json!({"ok": true}))
    }
}

#[tokio::test]
async fn signed_out_every_kora_route_is_401() {
    let rig = Rig::new();
    let app = router(rig.state().with_kora(Arc::new(Fake::default())));
    for (m, p) in [
        ("GET", "/api/v1/kora/health"),
        ("GET", "/api/v1/kora/incidents?open=1"),
        ("POST", "/api/v1/kora/score"),
        ("GET", "/api/v1/kora/nope"),
    ] {
        let r = send(&app, rq(m, p).body(Body::empty()).unwrap()).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{m} {p}");
    }
}

#[tokio::test]
async fn signed_in_the_views_are_served_with_checked_parameters() {
    let rig = Rig::new();
    let fake = Arc::new(Fake::default());
    let app = router(
        rig.state()
            .with_kora(Arc::clone(&fake) as Arc<dyn KoraSource>),
    );
    let cookie = rig.first_session(&app, &phone()).await;
    for v in [
        "health",
        "incidents",
        "would-haves",
        "scorecard",
        "grants",
        "unexplained",
    ] {
        let r = send(&app, get(&format!("/api/v1/kora/{v}"), Some(&cookie))).await;
        assert_eq!(r.status, StatusCode::OK, "{v}");
        assert_eq!(r.json()["view"], v);
        assert_eq!(r.headers["cache-control"], "no-store");
    }
    let r = send(
        &app,
        get(
            "/api/v1/kora/would-haves?ns=lab&device=DV-13&unscored&limit=5",
            Some(&cookie),
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    let last = fake.seen.lock().unwrap().last().cloned().unwrap();
    assert_eq!(last.1["ns"], "lab");
    assert_eq!(last.1["unscored"], "1");
    for bad in [
        "/api/v1/kora/incidents?ns=prod",
        "/api/v1/kora/incidents?limit=lots",
        "/api/v1/kora/incidents?x=1",
        "/api/v1/kora/incidents?device=a%20b",
        "/api/v1/kora/incidents?ns=real&ns=lab",
    ] {
        let r = send(&app, get(bad, Some(&cookie))).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{bad}");
    }
    let r = send(&app, get("/api/v1/kora/nope", Some(&cookie))).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_score_is_taken_by_post_only_and_the_writer_is_the_session() {
    let rig = Rig::new();
    let fake = Arc::new(Fake::default());
    let app = router(
        rig.state()
            .with_kora(Arc::clone(&fake) as Arc<dyn KoraSource>),
    );
    let cookie = rig.first_session(&app, &phone()).await;
    let body =
        json!({"target": "wh-0123456789abcdef", "verdict": "agreed", "note": "same as I did"});
    let r = send(&app, post("/api/v1/kora/score", &body, Some(&cookie))).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let s = fake.scores.lock().unwrap().last().cloned().unwrap();
    assert_eq!(
        s,
        (
            "real".into(),
            "wh-0123456789abcdef".into(),
            "agreed".into(),
            "flynn (portal)".into()
        )
    );
    // the occurrence the page showed reaches Kora
    let body = json!({"target": "wh-1", "verdict": "wrong", "occurrence": 0});
    let r = send(&app, post("/api/v1/kora/score", &body, Some(&cookie))).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(*fake.occurrences.lock().unwrap(), vec![None, Some(0)]);
    // a body cannot name the writer; bad shapes are 400
    let r = send(
        &app,
        post(
            "/api/v1/kora/score",
            &json!({"target": "wh-1", "verdict": "agreed", "by": "someone"}),
            Some(&cookie),
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    let r = send(
        &app,
        post(
            "/api/v1/kora/score",
            &json!({"target": "wh-1", "verdict": "maybe"}),
            Some(&cookie),
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    let r = send(
        &app,
        post(
            "/api/v1/kora/score",
            &json!({"ns": "prod", "target": "wh-1", "verdict": "agreed"}),
            Some(&cookie),
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    let r = send(&app, get("/api/v1/kora/score", Some(&cookie))).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn without_a_source_the_routes_are_501_after_the_gate() {
    let rig = Rig::new();
    let app = router(rig.state());
    let cookie = rig.first_session(&app, &phone()).await;
    let r = send(&app, get("/api/v1/kora/health", Some(&cookie))).await;
    assert_eq!(r.status, StatusCode::NOT_IMPLEMENTED);
}
