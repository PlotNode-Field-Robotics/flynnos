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
    snoozes: Mutex<Vec<(String, Option<u32>)>>,
    marks: Mutex<Vec<(String, Option<bool>)>>,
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
    fn snooze(&self, incident: &str, hours: Option<u32>) -> Result<Value, String> {
        if incident != "sinc-1" {
            return Err("no such incident".into());
        }
        self.snoozes.lock().unwrap().push((incident.into(), hours));
        Ok(json!({"incident": incident}))
    }
    fn mark_alert(&self, id: &str, worth: Option<bool>) -> Result<Value, String> {
        self.marks.lock().unwrap().push((id.into(), worth));
        Ok(json!({"id": id}))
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
        ("POST", "/api/v1/kora/snooze"),
        ("POST", "/api/v1/kora/alert"),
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
        "for-you",
        "page",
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
    // an agent's token is not the owner: no mark and no undo through here
    let marked = fake.scores.lock().unwrap().len();
    for body in [
        json!({"target": "wh-1", "verdict": "agreed"}),
        json!({"target": "wh-1", "undo": true}),
    ] {
        let mut req = post("/api/v1/kora/score", &body, None);
        req.headers_mut()
            .insert("authorization", "Bearer agent-token".parse().unwrap());
        let r = send(&app, req).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{body}");
    }
    assert_eq!(fake.scores.lock().unwrap().len(), marked);
    // undo alone, or a verdict alone
    for bad in [
        json!({"target": "wh-1", "undo": true, "verdict": "agreed"}),
        json!({"target": "wh-1"}),
    ] {
        let r = send(&app, post("/api/v1/kora/score", &bad, Some(&cookie))).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{bad}");
    }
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

#[tokio::test]
async fn a_snooze_is_a_same_origin_post_about_a_known_incident() {
    let rig = Rig::new();
    let fake = Arc::new(Fake::default());
    let app = router(
        rig.state()
            .with_kora(Arc::clone(&fake) as Arc<dyn KoraSource>),
    );
    let cookie = rig.first_session(&app, &phone()).await;
    let url = "/api/v1/kora/snooze";
    let body = json!({"incident": "sinc-1", "hours": 24});
    // from another site, with the person's cookie
    let mut req = post(url, &body, Some(&cookie));
    req.headers_mut()
        .insert("origin", "https://other.example.test".parse().unwrap());
    req.headers_mut()
        .insert("sec-fetch-site", "cross-site".parse().unwrap());
    let r = send(&app, req).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.body);
    let r = send(&app, get(url, Some(&cookie))).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert!(fake.snoozes.lock().unwrap().is_empty());
    for bad in [
        json!({"incident": "sinc-9"}),
        json!({"incident": "a b"}),
        json!({"incident": "sinc-1", "hours": -1}),
        json!({"incident": "sinc-1", "by": "someone"}),
    ] {
        let r = send(&app, post(url, &bad, Some(&cookie))).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{bad}");
    }
    let r = send(&app, post(url, &body, Some(&cookie))).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(
        *fake.snoozes.lock().unwrap(),
        [("sinc-1".to_string(), Some(24))]
    );
}

#[tokio::test]
async fn a_mark_on_an_alert_says_worth_and_is_same_origin() {
    let rig = Rig::new();
    let fake = Arc::new(Fake::default());
    let app = router(
        rig.state()
            .with_kora(Arc::clone(&fake) as Arc<dyn KoraSource>),
    );
    let cookie = rig.first_session(&app, &phone()).await;
    let url = "/api/v1/kora/alert";
    let mut req = post(url, &json!({"id": "al-1", "worth": true}), Some(&cookie));
    req.headers_mut()
        .insert("origin", "https://other.example.test".parse().unwrap());
    req.headers_mut()
        .insert("sec-fetch-site", "cross-site".parse().unwrap());
    assert_eq!(send(&app, req).await.status, StatusCode::FORBIDDEN);
    for bad in [
        json!({"id": "al-1"}),
        json!({"id": "al-1", "worth": "yes"}),
        json!({"id": "a b", "worth": true}),
    ] {
        let r = send(&app, post(url, &bad, Some(&cookie))).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{bad}");
    }
    for worth in [json!(true), json!(null)] {
        let r = send(
            &app,
            post(url, &json!({"id": "al-1", "worth": worth}), Some(&cookie)),
        )
        .await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    }
    assert_eq!(
        *fake.marks.lock().unwrap(),
        [("al-1".to_string(), Some(true)), ("al-1".to_string(), None)]
    );
}
