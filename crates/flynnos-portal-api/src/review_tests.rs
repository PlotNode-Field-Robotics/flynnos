//! Tests for the Review stack routes (stage 5). Synthetic data only.

use crate::review::fixed::FixedReview;
use crate::test_support::{HOST, ORIGIN, Rig, get, phone, post, rq, send};
use crate::{
    ASK_PREFIX, CommandEnvelope, CommandReply, Commands, DEFAULT_QUESTION, DEFAULT_REJECT_REASON,
    Mode, PeerAddr, StatusCode, router,
};
use axum::Router;
use axum::body::Body;
use flynnos_auth::portal_session::{Role, Stamp};
use http::Request;
use serde_json::{Value, json};
use std::net::{IpAddr, Ipv4Addr};
use std::sync::{Arc, Mutex};

/// What the runner saw, in order: (writer, role, mode, ops, plan id, reason).
type Seen = (
    String,
    Role,
    Mode,
    Vec<Value>,
    Option<String>,
    Option<String>,
);

#[derive(Default)]
struct Recorder {
    seen: Mutex<Vec<Seen>>,
    /// answer a plan with this instead (a conflict, a refusal)
    plan_answer: Mutex<Option<(StatusCode, Value)>>,
}

impl Commands for Recorder {
    fn run(&self, who: &Stamp, env: CommandEnvelope) -> CommandReply {
        self.seen.lock().unwrap().push((
            who.writer_name().to_string(),
            who.role(),
            env.mode,
            env.ops.clone(),
            env.plan_id.clone(),
            env.reason.clone(),
        ));
        match env.mode {
            Mode::Plan => match self.plan_answer.lock().unwrap().clone() {
                Some((status, body)) => CommandReply { status, body },
                None => CommandReply {
                    status: StatusCode::OK,
                    body: json!({"ok": true, "plan_id": "pl-7"}),
                },
            },
            Mode::Apply => CommandReply {
                status: StatusCode::OK,
                body: json!({"ok": true, "applied": 1, "receipt": "rc-41"}),
            },
        }
    }
}

struct Rigged {
    _rig: Rig,
    app: Router,
    cookie: String,
    rec: Arc<Recorder>,
    src: Arc<FixedReview>,
}

fn stack() -> Value {
    json!({"head": 9, "total": 1, "items": [
        {"id": "AS-1", "kind": "asset", "title": "Synthetic pump", "v": "v:3"}
    ]})
}

async fn rigged() -> Rigged {
    let rig = Rig::new();
    let rec = Arc::new(Recorder::default());
    let src = Arc::new(FixedReview {
        stack: stack(),
        reads: Mutex::new(0),
    });
    let app = router(
        rig.state()
            .with_commands(rec.clone())
            .with_review(src.clone()),
    );
    let cookie = rig.first_session(&app, &phone()).await;
    Rigged {
        _rig: rig,
        app,
        cookie,
        rec,
        src,
    }
}

fn act(body: &Value, cookie: &str) -> Request<Body> {
    post("/api/v1/review/act", body, Some(cookie))
}

#[tokio::test]
async fn signed_out_both_routes_are_401_and_nothing_runs() {
    let r = rigged().await;
    for (m, p) in [
        ("GET", "/api/v1/review"),
        ("POST", "/api/v1/review"),
        ("POST", "/api/v1/review/act"),
        ("GET", "/api/v1/review/act"),
    ] {
        let resp = send(&r.app, rq(m, p).body(Body::empty()).unwrap()).await;
        assert_eq!(resp.status, StatusCode::UNAUTHORIZED, "{m} {p}");
        assert!(resp.body.contains("sign_in_required"), "{}", resp.body);
    }
    // a good-looking act with no session: not read, not run
    let resp = send(
        &r.app,
        post(
            "/api/v1/review/act",
            &json!({"id": "AS-1", "action": "confirm", "expected_version": "v:3",
                    "idempotency_key": "rev-0000-0001"}),
            None,
        ),
    )
    .await;
    assert_eq!(resp.status, StatusCode::UNAUTHORIZED);
    assert!(r.rec.seen.lock().unwrap().is_empty());
    assert_eq!(*r.src.reads.lock().unwrap(), 0);
}

#[tokio::test]
async fn an_agent_token_is_no_way_into_the_review_routes() {
    let r = rigged().await;
    for (m, p) in [("GET", "/api/v1/review"), ("POST", "/api/v1/review/act")] {
        let req = rq(m, p)
            .header("authorization", "Bearer not-a-real-token-value")
            .body(Body::empty())
            .unwrap();
        assert_eq!(send(&r.app, req).await.status, StatusCode::UNAUTHORIZED);
    }
    assert!(r.rec.seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn without_a_source_the_routes_say_not_implemented_after_the_gate() {
    let rig = Rig::new();
    let app = router(rig.state());
    let cookie = rig.first_session(&app, &phone()).await;
    assert_eq!(
        send(&app, get("/api/v1/review", Some(&cookie)))
            .await
            .status,
        StatusCode::NOT_IMPLEMENTED
    );
    assert_eq!(
        send(
            &app,
            act(
                &json!({"id": "AS-1", "action": "ask", "idempotency_key": "rev-0000-0002"}),
                &cookie
            )
        )
        .await
        .status,
        StatusCode::NOT_IMPLEMENTED
    );
}

#[tokio::test]
async fn the_stack_is_read_with_no_store() {
    let r = rigged().await;
    let resp = send(&r.app, get("/api/v1/review", Some(&r.cookie))).await;
    assert_eq!(resp.status, StatusCode::OK);
    assert_eq!(resp.headers["cache-control"], "no-store");
    assert_eq!(resp.json(), stack());
    assert_eq!(*r.src.reads.lock().unwrap(), 1);
    // reading writes nothing
    assert!(r.rec.seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn confirm_is_planned_then_applied_as_flynn_with_the_version_it_was_read_at() {
    let r = rigged().await;
    let resp = send(
        &r.app,
        act(
            &json!({"id": "AS-1", "action": "confirm", "expected_version": "v:3",
                    "idempotency_key": "rev-0000-0003"}),
            &r.cookie,
        ),
    )
    .await;
    assert_eq!(resp.status, StatusCode::OK, "{}", resp.body);
    let v = resp.json();
    assert_eq!(v["action"], "confirm");
    assert_eq!(v["id"], "AS-1");
    // the receipt (what undo takes) is the runner's, passed through
    assert_eq!(v["receipt"], "rc-41");
    let seen = r.rec.seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    let (writer, role, mode, ops, plan_id, reason) = &seen[0];
    assert_eq!(
        (writer.as_str(), *role, *mode),
        ("flynn", Role::Human, Mode::Plan)
    );
    assert_eq!(
        ops,
        &vec![json!({"op": "confirm", "id": "AS-1", "expected_version": "v:3"})]
    );
    assert!(plan_id.is_none());
    assert_eq!(
        reason.as_deref(),
        Some("Confirmed in the Review stack (Portal)")
    );
    let (writer, role, mode, ops, plan_id, _) = &seen[1];
    assert_eq!(
        (writer.as_str(), *role, *mode),
        ("flynn", Role::Human, Mode::Apply)
    );
    assert!(ops.is_empty());
    assert_eq!(plan_id.as_deref(), Some("pl-7"));
}

#[tokio::test]
async fn reject_is_an_ignore_with_the_typed_reason_or_a_plain_default() {
    let r = rigged().await;
    let body = |extra: Value| {
        let mut b = json!({"id": "AS-1", "action": "reject", "expected_version": "v:3",
                           "idempotency_key": "rev-0000-0004"});
        for (k, v) in extra.as_object().unwrap() {
            b[k] = v.clone();
        }
        b
    };
    let a = send(
        &r.app,
        act(&body(json!({"reason": "  a guest's phone  "})), &r.cookie),
    )
    .await;
    assert_eq!(a.status, StatusCode::OK, "{}", a.body);
    let b = send(&r.app, act(&body(json!({})), &r.cookie)).await;
    assert_eq!(b.status, StatusCode::OK, "{}", b.body);
    let seen = r.rec.seen.lock().unwrap();
    assert_eq!(seen.len(), 4);
    for i in [0, 2] {
        assert_eq!(
            seen[i].3,
            vec![json!({"op": "ignore", "id": "AS-1", "expected_version": "v:3"})]
        );
    }
    assert_eq!(seen[0].5.as_deref(), Some("a guest's phone"));
    assert_eq!(seen[2].5.as_deref(), Some(DEFAULT_REJECT_REASON));
}

#[tokio::test]
async fn ask_leaves_a_comment_for_the_agents_and_changes_nothing_else() {
    let r = rigged().await;
    let resp = send(
        &r.app,
        act(
            &json!({"id": "AS-1", "action": "ask", "question": "Which serial did you read?",
                    "idempotency_key": "rev-0000-0005"}),
            &r.cookie,
        ),
    )
    .await;
    assert_eq!(resp.status, StatusCode::OK, "{}", resp.body);
    assert_eq!(resp.json()["action"], "ask");
    // no question typed: the plain default
    let resp = send(
        &r.app,
        act(
            &json!({"id": "AS-1", "action": "ask", "idempotency_key": "rev-0000-0006"}),
            &r.cookie,
        ),
    )
    .await;
    assert_eq!(resp.status, StatusCode::OK, "{}", resp.body);
    let seen = r.rec.seen.lock().unwrap();
    // one inline apply each, never a plan
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0].0, "flynn");
    assert_eq!(seen[0].2, Mode::Apply);
    assert_eq!(
        seen[0].3,
        vec![json!({"op": "comment", "id": "AS-1",
                    "body": format!("{ASK_PREFIX}Which serial did you read?")})]
    );
    assert_eq!(
        seen[1].3[0]["body"],
        json!(format!("{ASK_PREFIX}{DEFAULT_QUESTION}"))
    );
}

#[tokio::test]
async fn undo_runs_the_undo_op_for_the_receipt_given() {
    let r = rigged().await;
    let resp = send(
        &r.app,
        act(
            &json!({"action": "undo", "receipt": "rc-41", "idempotency_key": "rev-0000-0007"}),
            &r.cookie,
        ),
    )
    .await;
    assert_eq!(resp.status, StatusCode::OK, "{}", resp.body);
    assert_eq!(resp.json()["action"], "undo");
    let seen = r.rec.seen.lock().unwrap();
    assert_eq!(seen[0].3, vec![json!({"op": "undo", "receipt": "rc-41"})]);
    assert_eq!(seen[0].0, "flynn");
}

#[tokio::test]
async fn a_stale_version_is_a_409_conflict_and_the_apply_never_runs() {
    let r = rigged().await;
    *r.rec.plan_answer.lock().unwrap() = Some((
        StatusCode::CONFLICT,
        json!({"error": "conflict", "message": "it changed since you read it; nothing was written"}),
    ));
    let resp = send(
        &r.app,
        act(
            &json!({"id": "AS-1", "action": "confirm", "expected_version": "v:2",
                    "idempotency_key": "rev-0000-0008"}),
            &r.cookie,
        ),
    )
    .await;
    assert_eq!(resp.status, StatusCode::CONFLICT);
    assert!(resp.body.contains("nothing was written"), "{}", resp.body);
    let seen = r.rec.seen.lock().unwrap();
    assert_eq!(seen.len(), 1, "only the plan ran");
    assert_eq!(seen[0].2, Mode::Plan);
}

#[tokio::test]
async fn a_refusal_from_the_ledger_is_passed_on_as_it_is() {
    let r = rigged().await;
    *r.rec.plan_answer.lock().unwrap() = Some((
        StatusCode::UNPROCESSABLE_ENTITY,
        json!({"error": "not_permitted", "problems": [{"code": "not_permitted"}]}),
    ));
    let resp = send(
        &r.app,
        act(
            &json!({"id": "AS-1", "action": "confirm", "expected_version": "v:3",
                    "idempotency_key": "rev-0000-0009"}),
            &r.cookie,
        ),
    )
    .await;
    assert_eq!(resp.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(resp.json()["error"], "not_permitted");
    // no action or id is added to a refusal
    assert!(resp.json().get("action").is_none());
}

#[tokio::test]
async fn a_bad_act_is_400_and_nothing_runs() {
    let r = rigged().await;
    let key = "rev-0000-0010";
    let bads = [
        // no version for a confirm or a reject
        json!({"id": "AS-1", "action": "confirm", "idempotency_key": key}),
        json!({"id": "AS-1", "action": "reject", "idempotency_key": key}),
        // not a version, not an id, not a receipt, not an action
        json!({"id": "AS-1", "action": "confirm", "expected_version": "3", "idempotency_key": key}),
        json!({"id": "as-1", "action": "ask", "idempotency_key": key}),
        json!({"id": "AS-1; drop", "action": "ask", "idempotency_key": key}),
        json!({"action": "undo", "receipt": "12", "idempotency_key": key}),
        json!({"id": "AS-1", "action": "delete", "idempotency_key": key}),
        // a field the action does not use
        json!({"id": "AS-1", "action": "confirm", "expected_version": "v:3",
               "reason": "x", "idempotency_key": key}),
        json!({"id": "AS-1", "action": "ask", "expected_version": "v:3", "idempotency_key": key}),
        // fields that could name a writer or a kind: refused whole
        json!({"id": "AS-1", "action": "ask", "agent": "claude", "idempotency_key": key}),
        json!({"id": "AS-1", "action": "ask", "kind": "decision", "idempotency_key": key}),
        // a key that is too short
        json!({"id": "AS-1", "action": "ask", "idempotency_key": "x"}),
        // too long
        json!({"id": "AS-1", "action": "reject", "expected_version": "v:3",
               "reason": "r".repeat(301), "idempotency_key": key}),
        json!({"id": "AS-1", "action": "ask", "question": "q".repeat(1001), "idempotency_key": key}),
    ];
    for b in bads {
        let resp = send(&r.app, act(&b, &r.cookie)).await;
        assert_eq!(resp.status, StatusCode::BAD_REQUEST, "{b} -> {}", resp.body);
    }
    // the key's own check comes after the shape check; either way: nothing ran
    assert!(r.rec.seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_cross_site_act_is_403_even_with_a_good_session() {
    let r = rigged().await;
    let body =
        json!({"id": "AS-1", "action": "ask", "idempotency_key": "rev-0000-0011"}).to_string();
    let mk = |extra: &[(&str, &str)]| {
        let mut b = Request::builder()
            .method("POST")
            .uri("/api/v1/review/act")
            .header("host", HOST)
            .header("cookie", &r.cookie)
            .header("content-type", "application/json")
            .extension(PeerAddr(IpAddr::V4(Ipv4Addr::LOCALHOST)));
        for (k, v) in extra {
            b = b.header(*k, *v);
        }
        b.body(Body::from(body.clone())).unwrap()
    };
    for (extra, code) in [
        (vec![], "no_origin"),
        (vec![("sec-fetch-site", "cross-site")], "cross_site"),
        (vec![("sec-fetch-site", "same-site")], "cross_site"),
        (
            vec![
                ("sec-fetch-site", "same-origin"),
                ("origin", "https://evil.example"),
            ],
            "bad_origin",
        ),
    ] {
        let resp = send(&r.app, mk(&extra)).await;
        assert_eq!(resp.status, StatusCode::FORBIDDEN, "{extra:?}");
        assert!(resp.body.contains(code), "{extra:?} {}", resp.body);
    }
    assert!(r.rec.seen.lock().unwrap().is_empty());
    // the page's own origin gets through
    let ok = send(
        &r.app,
        mk(&[("sec-fetch-site", "same-origin"), ("origin", ORIGIN)]),
    )
    .await;
    assert_eq!(ok.status, StatusCode::OK, "{}", ok.body);
}

#[tokio::test]
async fn an_oversized_act_is_413() {
    let r = rigged().await;
    let req = rq("POST", "/api/v1/review/act")
        .header("cookie", &r.cookie)
        .header("content-type", "application/json")
        .body(Body::from(" ".repeat(4 * 1024 + 1)))
        .unwrap();
    assert_eq!(
        send(&r.app, req).await.status,
        StatusCode::PAYLOAD_TOO_LARGE
    );
    assert!(r.rec.seen.lock().unwrap().is_empty());
}
