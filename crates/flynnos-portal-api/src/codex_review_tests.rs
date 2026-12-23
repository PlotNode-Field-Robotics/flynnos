//! Tests for "I've read it" on a Codex article (FT-1031). Synthetic data only.

use crate::codex_review::MAX_REVIEWED_BYTES;
use crate::item::{ItemAnswer, ItemSource};
use crate::test_support::{Rig, phone, post, rq, send};
use crate::{CommandEnvelope, CommandReply, Commands, Mode, StatusCode, router};
use axum::Router;
use axum::body::Body;
use flynnos_auth::portal_session::{Role, Stamp};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Recorder {
    seen: Mutex<Vec<(String, Role, CommandEnvelope)>>,
}

impl Commands for Recorder {
    fn run(&self, who: &Stamp, env: CommandEnvelope) -> CommandReply {
        self.seen
            .lock()
            .unwrap()
            .push((who.writer_name().to_string(), who.role(), env.clone()));
        let body = if env.mode == Mode::Plan {
            json!({"ok": true, "plan_id": "pl-9"})
        } else {
            json!({"ok": true, "applied": 1})
        };
        CommandReply {
            status: StatusCode::OK,
            body,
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
    let app = router(rig.state().with_commands(rec.clone()));
    let cookie = rig.first_session(&app, &phone()).await;
    Rigged {
        _rig: rig,
        app,
        cookie,
        rec,
    }
}

fn mark(id: &str, body: &Value, cookie: Option<&str>) -> http::Request<Body> {
    post(&format!("/api/v1/items/{id}/reviewed"), body, cookie)
}

#[tokio::test]
async fn a_read_is_one_review_article_op_planned_then_applied_from_the_session_alone() {
    let r = rigged().await;
    let body = json!({"idempotency_key": "review-0001", "version": 7});
    let resp = send(&r.app, mark("CDX-3", &body, Some(&r.cookie))).await;
    assert_eq!(resp.status, StatusCode::OK, "{}", resp.body);
    let seen = r.rec.seen.lock().unwrap();
    // planned, then the plan applied: an apply without a plan takes only
    // merge-safe ops and refuses review_article (FT-1104)
    assert_eq!(seen.len(), 2);
    let (writer, role, env) = &seen[0];
    assert_eq!(writer, "flynn");
    assert_eq!(*role, Role::Human);
    assert_eq!(env.mode, Mode::Plan);
    assert_eq!(env.idempotency_key, "review-0001");
    assert_eq!(
        env.ops,
        vec![json!({"op": "review_article", "id": "CDX-3", "expected_version": "v:7"})]
    );
    let (writer, role, env) = &seen[1];
    assert_eq!(writer, "flynn");
    assert_eq!(*role, Role::Human);
    assert_eq!(env.mode, Mode::Apply);
    assert_eq!(env.plan_id.as_deref(), Some("pl-9"));
    assert_eq!(env.idempotency_key, "review-0001");
    assert!(env.ops.is_empty());
}

#[tokio::test]
async fn a_body_that_names_anything_else_or_a_bad_id_is_refused() {
    let r = rigged().await;
    for (id, b) in [
        ("CDX-3", json!({"idempotency_key": "review-0002"})),
        (
            "CDX-3",
            json!({"idempotency_key": "review-0002", "version": 0}),
        ),
        (
            "CDX-3",
            json!({"idempotency_key": "review-0002", "version": "v:2"}),
        ),
        (
            "CDX-3",
            json!({"idempotency_key": "review-0002", "version": 2, "agent": "x"}),
        ),
        (
            "CDX-3",
            json!({"idempotency_key": "review-0002", "version": 2, "op": "void"}),
        ),
        ("CDX-3", json!({"idempotency_key": "short", "version": 2})),
        (
            "FT-3",
            json!({"idempotency_key": "review-0002", "version": 2}),
        ),
        (
            "cdx-3",
            json!({"idempotency_key": "review-0002", "version": 2}),
        ),
    ] {
        let resp = send(&r.app, mark(id, &b, Some(&r.cookie))).await;
        assert_eq!(resp.status, StatusCode::BAD_REQUEST, "{id} {b}");
    }
    assert!(r.rec.seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn signed_out_or_with_an_agent_token_it_is_401_and_writes_nothing() {
    let r = rigged().await;
    let body = json!({"idempotency_key": "review-0003", "version": 2});
    assert_eq!(
        send(&r.app, mark("CDX-3", &body, None)).await.status,
        StatusCode::UNAUTHORIZED
    );
    let req = rq("POST", "/api/v1/items/CDX-3/reviewed")
        .header("authorization", "Bearer not-a-real-token-value")
        .body(Body::empty())
        .unwrap();
    assert_eq!(send(&r.app, req).await.status, StatusCode::UNAUTHORIZED);
    let req = rq("GET", "/api/v1/items/CDX-3/reviewed")
        .header("cookie", &r.cookie)
        .body(Body::empty())
        .unwrap();
    assert_ne!(send(&r.app, req).await.status, StatusCode::OK);
    let req = rq("POST", "/api/v1/items/CDX-3/reviewed")
        .header("cookie", &r.cookie)
        .header("content-type", "application/json")
        .body(Body::from(" ".repeat(MAX_REVIEWED_BYTES + 1)))
        .unwrap();
    assert_eq!(
        send(&r.app, req).await.status,
        StatusCode::PAYLOAD_TOO_LARGE
    );
    assert!(r.rec.seen.lock().unwrap().is_empty());
}

/// Refuses every plan as stale: the article has moved since the version read.
struct Stale;

impl Commands for Stale {
    fn run(&self, _who: &Stamp, _env: CommandEnvelope) -> CommandReply {
        CommandReply {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            body: json!({"problems": [{"code": "conflict"}]}),
        }
    }
}

/// CDX-3 with Flynn's receipt at v:7.
struct ReadAtSeven;

impl ItemSource for ReadAtSeven {
    fn item(&self, _id: &str) -> ItemAnswer {
        ItemAnswer::Found(json!({"id": "CDX-3", "article": {"review": {"read": 7}}}))
    }
}

/// FT-1476: the first press wrote the receipt and moved the article on, and
/// its answer was lost. The retry is a success; any other version is still a
/// conflict.
#[tokio::test]
async fn a_retry_of_a_press_that_worked_is_answered_200() {
    let rig = Rig::new();
    let app = router(
        rig.state()
            .with_commands(Arc::new(Stale))
            .with_items(Arc::new(ReadAtSeven)),
    );
    let cookie = rig.first_session(&app, &phone()).await;
    for (version, want) in [
        (7, StatusCode::OK),
        (6, StatusCode::CONFLICT),
        (8, StatusCode::CONFLICT),
    ] {
        let body = json!({"idempotency_key": "review-0004", "version": version});
        let resp = send(&app, mark("CDX-3", &body, Some(&cookie))).await;
        assert_eq!(resp.status, want, "v:{version} {}", resp.body);
    }
}
