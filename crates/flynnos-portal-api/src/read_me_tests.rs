//! Tests for "Read this for me" (stage 8, photo to fact). Synthetic data only.

use crate::read_me::{MAX_READ_ME_BYTES, READ_ME_TAG};
use crate::test_support::{Rig, phone, post, rq, send};
use crate::{CommandEnvelope, CommandReply, Commands, ItemAnswer, ItemSource, StatusCode, router};
use axum::Router;
use axum::body::Body;
use flynnos_auth::portal_session::{Role, Stamp};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

const PHOTO: &str = "blob:sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SHEET: &str = "blob:sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const ZIPFILE: &str =
    "blob:sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";

/// FT-1 holds a photo and a PDF, FT-2 only a zip, FT-3 nothing; others are unknown.
struct Items;

impl ItemSource for Items {
    fn item(&self, id: &str) -> ItemAnswer {
        let att = |blob: &str, mime: &str| {
            json!({"link": "LK-1", "hash": blob.trim_start_matches("blob:sha256:"),
                   "mime": mime, "filename": "f", "size": 1})
        };
        match id {
            "FT-1" => ItemAnswer::Found(json!({"id": "FT-1", "attachments": [
                att(PHOTO, "image/jpeg"), att(SHEET, "application/pdf")]})),
            "FT-2" => ItemAnswer::Found(json!({"id": "FT-2", "attachments": [
                att(ZIPFILE, "application/zip")]})),
            "FT-3" => ItemAnswer::Found(json!({"id": "FT-3", "attachments": []})),
            _ => ItemAnswer::NotFound,
        }
    }
}

#[derive(Default)]
struct Recorder {
    seen: Mutex<Vec<(String, Role, CommandEnvelope)>>,
}

impl Commands for Recorder {
    fn run(&self, who: &Stamp, env: CommandEnvelope) -> CommandReply {
        self.seen
            .lock()
            .unwrap()
            .push((who.writer_name().to_string(), who.role(), env));
        CommandReply {
            status: StatusCode::OK,
            body: json!({"ok": true, "applied": 1}),
        }
    }
}

struct Rigged {
    _rig: Rig,
    app: Router,
    cookie: String,
    rec: Arc<Recorder>,
}

async fn rigged() -> Rigged {
    let rig = Rig::new();
    let rec = Arc::new(Recorder::default());
    let app = router(
        rig.state()
            .with_commands(rec.clone())
            .with_items(Arc::new(Items)),
    );
    let cookie = rig.first_session(&app, &phone()).await;
    Rigged {
        _rig: rig,
        app,
        cookie,
        rec,
    }
}

fn mark(id: &str, body: &Value, cookie: &str) -> http::Request<Body> {
    post(&format!("/api/v1/items/{id}/read-me"), body, Some(cookie))
}

#[tokio::test]
async fn marking_is_one_tag_op_stamped_from_the_session_alone() {
    let r = rigged().await;
    let resp = send(
        &r.app,
        mark(
            "FT-1",
            &json!({"idempotency_key": "readme-0001", "blob": PHOTO}),
            &r.cookie,
        ),
    )
    .await;
    assert_eq!(resp.status, StatusCode::OK, "{}", resp.body);
    let seen = r.rec.seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    let (writer, role, env) = &seen[0];
    assert_eq!(writer, "flynn");
    assert_eq!(*role, Role::Human);
    assert_eq!(env.idempotency_key, "readme-0001");
    // only the existing tag op: no new record type, nothing the body chose
    assert_eq!(
        env.ops,
        vec![json!({"op": "tag", "id": "FT-1", "tags": [READ_ME_TAG]})]
    );
    assert_eq!(
        env.reason.as_deref(),
        Some(format!("Read this for me: {PHOTO}").as_str())
    );
}

#[tokio::test]
async fn the_blob_is_optional_and_any_readable_attachment_will_do() {
    let r = rigged().await;
    let resp = send(
        &r.app,
        mark(
            "FT-1",
            &json!({"idempotency_key": "readme-0002"}),
            &r.cookie,
        ),
    )
    .await;
    assert_eq!(resp.status, StatusCode::OK, "{}", resp.body);
    let seen = r.rec.seen.lock().unwrap();
    assert_eq!(
        seen[0].2.reason.as_deref(),
        Some("Read the files on this item for me")
    );
}

#[tokio::test]
async fn only_a_photo_or_a_pdf_can_be_marked_and_nothing_is_written_otherwise() {
    let r = rigged().await;
    for (id, body) in [
        // a zip is not readable
        ("FT-2", json!({"idempotency_key": "readme-0003"})),
        (
            "FT-2",
            json!({"idempotency_key": "readme-0003", "blob": ZIPFILE}),
        ),
        // nothing attached
        ("FT-3", json!({"idempotency_key": "readme-0003"})),
        // a blob the item does not hold
        (
            "FT-1",
            json!({"idempotency_key": "readme-0003", "blob": ZIPFILE}),
        ),
    ] {
        let resp = send(&r.app, mark(id, &body, &r.cookie)).await;
        assert_eq!(resp.status, StatusCode::UNPROCESSABLE_ENTITY, "{id} {body}");
        assert!(resp.body.contains("nothing_to_read"), "{}", resp.body);
    }
    let resp = send(
        &r.app,
        mark(
            "FT-9",
            &json!({"idempotency_key": "readme-0003"}),
            &r.cookie,
        ),
    )
    .await;
    assert_eq!(resp.status, StatusCode::NOT_FOUND);
    assert!(r.rec.seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_body_that_names_a_writer_an_op_or_a_tag_is_refused() {
    let r = rigged().await;
    for extra in [
        json!({"agent": "claude"}),
        json!({"op": "void"}),
        json!({"tags": ["secret"]}),
        json!({"reason": "because"}),
        json!({"blob": "blob:sha256:short"}),
        json!({"blob": "https://example.test/x"}),
        json!({"blob": PHOTO.to_uppercase()}),
    ] {
        let mut b = json!({"idempotency_key": "readme-0004"});
        b.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let resp = send(&r.app, mark("FT-1", &b, &r.cookie)).await;
        assert_eq!(resp.status, StatusCode::BAD_REQUEST, "{b}");
        assert!(resp.body.contains("bad_read_me"), "{}", resp.body);
    }
    for b in [
        json!({}),
        json!({"idempotency_key": "short"}),
        json!({"idempotency_key": "has space in it"}),
    ] {
        let resp = send(&r.app, mark("FT-1", &b, &r.cookie)).await;
        assert_eq!(resp.status, StatusCode::BAD_REQUEST, "{b}");
    }
    // not an item id
    let resp = send(
        &r.app,
        mark(
            "ft-1",
            &json!({"idempotency_key": "readme-0005"}),
            &r.cookie,
        ),
    )
    .await;
    assert_eq!(resp.status, StatusCode::BAD_REQUEST);
    assert!(r.rec.seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn signed_out_or_with_an_agent_token_it_is_401_and_reads_nothing() {
    let r = rigged().await;
    let body = json!({"idempotency_key": "readme-0006"});
    let req = post("/api/v1/items/FT-1/read-me", &body, None);
    assert_eq!(send(&r.app, req).await.status, StatusCode::UNAUTHORIZED);
    let req = rq("POST", "/api/v1/items/FT-1/read-me")
        .header("authorization", "Bearer not-a-real-token-value")
        .body(Body::empty())
        .unwrap();
    assert_eq!(send(&r.app, req).await.status, StatusCode::UNAUTHORIZED);
    // other methods are not this route
    let req = rq("GET", "/api/v1/items/FT-1/read-me")
        .header("cookie", &r.cookie)
        .body(Body::empty())
        .unwrap();
    assert_ne!(send(&r.app, req).await.status, StatusCode::OK);
    assert!(r.rec.seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn an_oversized_body_is_413() {
    let r = rigged().await;
    let req = rq("POST", "/api/v1/items/FT-1/read-me")
        .header("cookie", &r.cookie)
        .header("content-type", "application/json")
        .body(Body::from(" ".repeat(MAX_READ_ME_BYTES + 1)))
        .unwrap();
    assert_eq!(
        send(&r.app, req).await.status,
        StatusCode::PAYLOAD_TOO_LARGE
    );
    assert!(r.rec.seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn without_a_source_it_says_not_implemented_after_the_gate() {
    let rig = Rig::new();
    let app = router(rig.state());
    let cookie = rig.first_session(&app, &phone()).await;
    let resp = send(
        &app,
        mark("FT-1", &json!({"idempotency_key": "readme-0007"}), &cookie),
    )
    .await;
    assert_eq!(resp.status, StatusCode::NOT_IMPLEMENTED);
}
