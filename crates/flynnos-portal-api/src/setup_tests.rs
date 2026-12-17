//! Tests for `/api/v1/setup*`. Synthetic data only.

use crate::test_support::{Rig, get, send};
use crate::{SetupDesk, StatusCode, router};
use axum::body::Body;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Desk(Mutex<Vec<(String, String)>>);

impl SetupDesk for Desk {
    fn script(&self, origin: &str) -> Result<String, String> {
        Ok(format!("script for {origin}"))
    }
    fn card(&self, _: &str, form: &[(String, String)]) -> Result<String, String> {
        form.first()
            .map(|(_, v)| format!("card for {v}"))
            .ok_or_else(|| "a card needs a name".into())
    }
    fn join(&self, form: &[(String, String)]) -> Result<String, String> {
        self.0.lock().unwrap().extend_from_slice(form);
        Ok("on the list".into())
    }
}

fn join(body: &str, extra: &[(&str, &str)]) -> http::Request<Body> {
    let mut r = http::Request::post("/api/v1/setup/join").header("host", "localhost");
    for (k, v) in extra {
        r = r.header(*k, *v);
    }
    r.body(Body::from(body.to_owned())).unwrap()
}

#[tokio::test]
async fn a_device_gets_the_script_and_joins_with_no_sign_in() {
    let desk = Arc::new(Desk::default());
    let app = router(Rig::new().state().with_setup(desk.clone()));
    let r = send(&app, get("/api/v1/setup", None)).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.headers["cache-control"], "no-store");
    let r = send(&app, get("/api/v1/setup/card?name=a%20b", None)).await;
    assert_eq!(r.status, StatusCode::OK);
    let r = send(&app, get("/api/v1/setup/card", None)).await;
    assert_eq!(r.status, StatusCode::UNPROCESSABLE_ENTITY);
    let r = send(&app, join("name=a+b&host_key=x%2By", &[])).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(
        *desk.0.lock().unwrap(),
        [
            ("name".to_owned(), "a b".to_owned()),
            ("host_key".to_owned(), "x+y".to_owned())
        ]
    );
}

#[tokio::test]
async fn a_web_page_cannot_add_a_device() {
    let desk = Arc::new(Desk::default());
    let app = router(Rig::new().state().with_setup(desk.clone()));
    for h in [
        ("origin", "https://elsewhere.example"),
        ("sec-fetch-site", "cross-site"),
        ("sec-fetch-site", "same-origin"),
    ] {
        let r = send(&app, join("name=a", &[h])).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{h:?}");
    }
    let r = send(&app, join(&"a".repeat(9000), &[])).await;
    assert_eq!(r.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert!(desk.0.lock().unwrap().is_empty());
    // any other step, and a service without a desk, is nothing
    let r = send(&app, get("/api/v1/setup/other", None)).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    let r = send(&router(Rig::new().state()), get("/api/v1/setup", None)).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
}
