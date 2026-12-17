//! Tests for `GET /api/v1/notes` and `GET /api/v1/notes/{id}` (FT-862).
//! Synthetic data only.

use crate::test_support::{Rig, get, phone, rq, send};
use crate::{NoteQuery, NoteSource, StatusCode, router};
use axum::body::Body;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

const PATH: &str = "/api/v1/notes";

#[derive(Default)]
struct Fixed {
    asked: Mutex<Vec<NoteQuery>>,
    read: Mutex<Vec<String>>,
}

impl NoteSource for Fixed {
    fn list(&self, q: &NoteQuery) -> Value {
        self.asked.lock().unwrap().push(q.clone());
        json!({"count": 1, "truncated": false, "tags": [],
               "notes": [{"id": "NT-1", "title": "Synthetic note"}]})
    }
    fn note(&self, id: &str) -> Option<Value> {
        self.read.lock().unwrap().push(id.to_string());
        (id == "NT-1").then(|| json!({"id": "NT-1", "body": "Synthetic body"}))
    }
}

#[tokio::test]
async fn signed_out_it_is_401_for_every_method_and_query_and_nothing_is_read() {
    let rig = Rig::new();
    let src = Arc::new(Fixed::default());
    let app = router(rig.state().with_notes(src.clone()));
    for (m, p) in [
        ("GET", PATH.to_string()),
        ("GET", format!("{PATH}?who=nobody")),
        ("GET", format!("{PATH}/NT-1")),
        ("GET", format!("{PATH}/bad")),
        ("GET", format!("{PATH}/%FF")),
        ("POST", PATH.to_string()),
        ("DELETE", format!("{PATH}/NT-1")),
    ] {
        let r = send(&app, rq(m, &p).body(Body::empty()).unwrap()).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{m} {p}");
        assert!(!r.body.contains("Synthetic"), "{m} {p}");
    }
    assert!(src.asked.lock().unwrap().is_empty());
    assert!(src.read.lock().unwrap().is_empty());
}

#[tokio::test]
async fn signed_in_the_list_is_served_uncached_with_the_query_it_asked_for() {
    let rig = Rig::new();
    let src = Arc::new(Fixed::default());
    let app = router(rig.state().with_notes(src.clone()));
    let cookie = rig.first_session(&app, &phone()).await;
    for q in [
        "",
        "?who=for_me&tag=shed%20ideas&about=FT-12&q=buy+hooks&archived=1",
    ] {
        let r = send(&app, get(&format!("{PATH}{q}"), Some(&cookie))).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        assert_eq!(r.headers["cache-control"], "no-store");
        assert_eq!(r.json()["notes"][0]["id"], "NT-1");
    }
    assert_eq!(
        *src.asked.lock().unwrap(),
        [
            NoteQuery::default(),
            NoteQuery {
                who: Some("for_me".into()),
                tag: Some("shed ideas".into()),
                about: Some("FT-12".into()),
                q: Some("buy hooks".into()),
                archived: true,
            }
        ]
    );
    // read only: any other method is the same not-found as an unknown route
    let post = rq("POST", PATH)
        .header("cookie", &cookie)
        .body(Body::empty())
        .unwrap();
    assert_eq!(send(&app, post).await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_bad_query_is_a_400_and_nothing_is_read() {
    let rig = Rig::new();
    let src = Arc::new(Fixed::default());
    let app = router(rig.state().with_notes(src.clone()));
    let cookie = rig.first_session(&app, &phone()).await;
    for q in [
        "who=everyone",
        "who=mine&who=agents",
        "tag=",
        "tag=%ZZ",
        "tag=a%0Ab",
        "about=12",
        "about=ft-1",
        "about=FT-1&about=FT-2",
        "archived=0",
        "archived=1&archived=1",
        "q=",
        "x=1",
    ] {
        let r = send(&app, get(&format!("{PATH}?{q}"), Some(&cookie))).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{q}");
    }
    let long = "a".repeat(101);
    let r = send(&app, get(&format!("{PATH}?q={long}"), Some(&cookie))).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert!(src.asked.lock().unwrap().is_empty());
}

#[tokio::test]
async fn one_note_is_read_by_its_id_and_a_bad_or_unknown_id_is_refused() {
    let rig = Rig::new();
    let src = Arc::new(Fixed::default());
    let app = router(rig.state().with_notes(src.clone()));
    let cookie = rig.first_session(&app, &phone()).await;
    let r = send(&app, get(&format!("{PATH}/NT-1"), Some(&cookie))).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.headers["cache-control"], "no-store");
    assert_eq!(r.json()["body"], "Synthetic body");
    let r = send(&app, get(&format!("{PATH}/NT-2"), Some(&cookie))).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    for bad in ["FT-1", "NT-", "NT-x", "nt-1", "NT-1234567890123"] {
        let r = send(&app, get(&format!("{PATH}/{bad}"), Some(&cookie))).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{bad}");
    }
    let r = send(&app, get(&format!("{PATH}/NT-1?x=1"), Some(&cookie))).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert_eq!(*src.read.lock().unwrap(), ["NT-1", "NT-2"]);
}

#[tokio::test]
async fn without_a_source_it_is_501_after_the_gate() {
    let rig = Rig::new();
    let app = router(rig.state());
    let cookie = rig.first_session(&app, &phone()).await;
    for p in [PATH.to_string(), format!("{PATH}/NT-1")] {
        let r = send(&app, get(&p, Some(&cookie))).await;
        assert_eq!(r.status, StatusCode::NOT_IMPLEMENTED, "{p}");
        let r = send(&app, rq("GET", &p).body(Body::empty()).unwrap()).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{p}");
    }
}
