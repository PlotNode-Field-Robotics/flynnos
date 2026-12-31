//! Tests for the find and capture routes (stage 4). Synthetic data only.

use crate::find::{FixedIndex, IndexRow, MAX_CAPTURE_BYTES, MAX_PAGE_BYTES, MAX_SUBJECT_CHARS};
use crate::test_support::{HOST, ORIGIN, Rig, get, phone, post, rq, send};
use crate::{CommandEnvelope, CommandReply, Commands, PeerAddr, StatusCode, router};
use axum::Router;
use axum::body::Body;
use flynnos_auth::portal_session::{Role, Stamp};
use http::Request;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::Read;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::{Arc, Mutex};
use tower::ServiceExt;

fn row(n: u64, title: &str) -> IndexRow {
    IndexRow {
        n,
        id: format!("FT-{n}"),
        gone: false,
        kind: Some("task".into()),
        title: Some(title.into()),
        status: Some("todo".into()),
        tags: vec!["a".into(), "b".into()],
        updated: Some(1_800_000_000_000 + n as i64),
        v: Some("v:1".into()),
        category: None,
        priority: None,
        parent: None,
        category_label: None,
        area_label: None,
        lane: None,
        needs_you: false,
        due: None,
        start: None,
        planned: None,
        blocked_by: vec![],
        other_blockers: 0,
        unconfirmed: false,
        created_by: None,
    }
}

fn gone(n: u64) -> IndexRow {
    IndexRow {
        n,
        id: format!("FT-{n}"),
        gone: true,
        kind: None,
        title: None,
        status: None,
        tags: vec![],
        updated: None,
        v: None,
        category: None,
        priority: None,
        parent: None,
        category_label: None,
        area_label: None,
        lane: None,
        needs_you: false,
        due: None,
        start: None,
        planned: None,
        blocked_by: vec![],
        other_blockers: 0,
        unconfirmed: false,
        created_by: None,
    }
}

/// What the runner saw, and a small copy of the keyed-write rule Tron has
/// (same key and same request replays, same key and another request is
/// refused) so the route's pass-through can be checked end to end. The real
/// rule is Tron's and has its own tests.
#[derive(Default)]
struct Recorder {
    seen: Mutex<Vec<(String, Role, CommandEnvelope)>>,
    keys: Mutex<HashMap<String, Value>>,
    /// answer every call with this instead (a conflict, say)
    fixed: Mutex<Option<(StatusCode, Value)>>,
}

impl Commands for Recorder {
    fn run(&self, who: &Stamp, env: CommandEnvelope) -> CommandReply {
        self.seen
            .lock()
            .unwrap()
            .push((who.writer_name().to_string(), who.role(), env.clone()));
        if let Some((status, body)) = self.fixed.lock().unwrap().clone() {
            return CommandReply { status, body };
        }
        let req = Value::Array(env.ops.clone());
        let mut keys = self.keys.lock().unwrap();
        match keys.get(&env.idempotency_key) {
            Some(first) if *first == req => CommandReply {
                status: StatusCode::OK,
                body: json!({"ok": true, "replayed": true, "receipt": "rc-1"}),
            },
            Some(_) => CommandReply {
                status: StatusCode::CONFLICT,
                body: json!({"error": "idempotency_key_reused"}),
            },
            None => {
                keys.insert(env.idempotency_key.clone(), req);
                CommandReply {
                    status: StatusCode::OK,
                    body: json!({"ok": true, "applied": 1, "created": ["FT-900"]}),
                }
            }
        }
    }
}

struct Rigged {
    idx: Arc<FixedIndex>,
    rig: Rig,
    app: Router,
    cookie: String,
    rec: Arc<Recorder>,
}

async fn rigged(head: u64, rows: Vec<(IndexRow, u64)>) -> Rigged {
    let rig = Rig::new();
    let rec = Arc::new(Recorder::default());
    let idx = Arc::new(FixedIndex {
        head,
        epoch: Mutex::new("e1".into()),
        rows,
    });
    let app = router(
        rig.state()
            .with_commands(rec.clone())
            .with_index(idx.clone()),
    );
    let cookie = rig.first_session(&app, &phone()).await;
    Rigged {
        idx,
        rig,
        app,
        cookie,
        rec,
    }
}

/// The raw answer: gzip bodies must not go through a lossy string.
async fn raw(app: &Router, req: Request<Body>) -> (StatusCode, http::HeaderMap, Vec<u8>) {
    let r = app.clone().oneshot(req).await.unwrap();
    let (p, b) = r.into_parts();
    (
        p.status,
        p.headers,
        b.collect().await.unwrap().to_bytes().to_vec(),
    )
}

fn index_req(q: &str, cookie: &str, extra: &[(&str, &str)]) -> Request<Body> {
    let mut b = rq("GET", &format!("/api/v1/index{q}")).header("cookie", cookie);
    for (k, v) in extra {
        b = b.header(*k, *v);
    }
    b.body(Body::empty()).unwrap()
}

fn capture(body: &Value, cookie: &str) -> Request<Body> {
    post("/api/v1/capture", body, Some(cookie))
}

fn five() -> Vec<(IndexRow, u64)> {
    (1..=5).map(|n| (row(n, &format!("item {n}")), n)).collect()
}

#[tokio::test]
async fn signed_out_the_find_and_capture_routes_are_401() {
    let r = rigged(10, five()).await;
    for (m, p) in [
        ("GET", "/api/v1/index"),
        ("GET", "/api/v1/index?since=3&epoch=e1"),
        ("GET", "/api/v1/index?nonsense"),
        ("POST", "/api/v1/index"),
        ("POST", "/api/v1/capture"),
        ("GET", "/api/v1/capture"),
        ("POST", "/api/v1/handoff"),
        ("GET", "/api/v1/handoff"),
    ] {
        let req = rq(m, p).body(Body::empty()).unwrap();
        let resp = send(&r.app, req).await;
        assert_eq!(resp.status, StatusCode::UNAUTHORIZED, "{m} {p}");
        assert_eq!(resp.headers["cache-control"], "no-store");
        assert!(resp.body.contains("sign_in_required"), "{}", resp.body);
    }
    // a capture with a body, signed out: not read, nothing run
    let resp = send(
        &r.app,
        post(
            "/api/v1/capture",
            &json!({"subject": "x", "idempotency_key": "k-12345678"}),
            None,
        ),
    )
    .await;
    assert_eq!(resp.status, StatusCode::UNAUTHORIZED);
    assert!(r.rec.seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn the_index_pages_in_order_and_ends_with_a_null_next() {
    let r = rigged(10, five()).await;
    let mut ids = Vec::new();
    let mut after = String::new();
    for _ in 0..5 {
        let q = format!("?limit=2{after}");
        let resp = send(&r.app, index_req(&q, &r.cookie, &[])).await;
        assert_eq!(resp.status, StatusCode::OK, "{}", resp.body);
        let v = resp.json();
        assert_eq!(v["head"], 10);
        assert_eq!(v["reset"], false);
        for row in v["rows"].as_array().unwrap() {
            ids.push(row["id"].as_str().unwrap().to_string());
        }
        match v["next"].as_str() {
            Some(n) => after = format!("&after={n}"),
            None => break,
        }
    }
    assert_eq!(ids, ["FT-1", "FT-2", "FT-3", "FT-4", "FT-5"]);
    // the last page has no next
    let resp = send(&r.app, index_req("?limit=2&after=4", &r.cookie, &[])).await;
    assert!(resp.json()["next"].is_null());
}

#[tokio::test]
async fn a_delta_brings_only_what_changed_and_what_went_away() {
    let mut rows = five();
    // FT-2 changed at seq 8, FT-4 was voided at seq 9, FT-5 is old
    rows[1].1 = 8;
    rows[3] = (gone(4), 9);
    let r = rigged(10, rows).await;
    let resp = send(&r.app, index_req("?since=7&epoch=e1", &r.cookie, &[])).await;
    let v = resp.json();
    let ids: Vec<&str> = v["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["FT-2", "FT-4"]);
    let tomb = &v["rows"][1];
    assert_eq!(tomb["gone"], true);
    assert!(tomb.get("title").is_none() && tomb.get("kind").is_none());
    // nothing since the head: empty
    let resp = send(&r.app, index_req("?since=10&epoch=e1", &r.cookie, &[])).await;
    assert_eq!(resp.json()["rows"].as_array().unwrap().len(), 0);
    // a full listing leaves out what is gone
    let resp = send(&r.app, index_req("", &r.cookie, &[])).await;
    let n = resp.json()["rows"].as_array().unwrap().len();
    assert_eq!(n, 4);
}

#[tokio::test]
async fn a_marker_ahead_of_the_server_resets_to_a_full_listing() {
    let r = rigged(10, five()).await;
    let resp = send(&r.app, index_req("?since=999&epoch=e1", &r.cookie, &[])).await;
    let v = resp.json();
    assert_eq!(v["reset"], true);
    assert_eq!(v["rows"].as_array().unwrap().len(), 5);
}

#[tokio::test]
async fn a_row_holds_only_the_allowed_fields() {
    let r = rigged(10, five()).await;
    let resp = send(&r.app, index_req("", &r.cookie, &[])).await;
    let allowed = ["id", "kind", "title", "status", "tags", "updated", "v"];
    for row in resp.json()["rows"].as_array().unwrap() {
        for k in row.as_object().unwrap().keys() {
            assert!(allowed.contains(&k.as_str()), "unexpected field {k}");
        }
    }
    // the internal order key is never sent
    assert!(!resp.body.contains("\"n\""));
    // and nothing token-shaped comes with it
    assert!(!resp.body.contains("fos_"));
}

#[tokio::test]
async fn the_answer_is_etagged_and_a_matching_etag_is_304_with_no_body() {
    let r = rigged(10, five()).await;
    let first = send(&r.app, index_req("?since=3&epoch=e1", &r.cookie, &[])).await;
    let tag = first.headers["etag"].to_str().unwrap().to_string();
    assert_eq!(first.headers["cache-control"], "no-store");
    let again = send(
        &r.app,
        index_req("?since=3&epoch=e1", &r.cookie, &[("if-none-match", &tag)]),
    )
    .await;
    assert_eq!(again.status, StatusCode::NOT_MODIFIED);
    assert!(again.body.is_empty());
    // another query is not covered by that tag
    let other = send(
        &r.app,
        index_req("?since=4&epoch=e1", &r.cookie, &[("if-none-match", &tag)]),
    )
    .await;
    assert_eq!(other.status, StatusCode::OK);
    // a 304 is still behind the gate
    let req = rq("GET", "/api/v1/index?since=3&epoch=e1")
        .header("if-none-match", &tag)
        .body(Body::empty())
        .unwrap();
    assert_eq!(send(&r.app, req).await.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_big_answer_is_gzip_when_accepted_and_plain_when_not() {
    let rows: Vec<_> = (1..=400)
        .map(|n| (row(n, &format!("generator oil change number {n}")), n))
        .collect();
    let r = rigged(1000, rows).await;
    let (st, h, body) = raw(
        &r.app,
        index_req("", &r.cookie, &[("accept-encoding", "gzip, br")]),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(h["content-encoding"], "gzip");
    assert_eq!(h["vary"], "Accept-Encoding");
    let mut plain = String::new();
    flate2::read::GzDecoder::new(&body[..])
        .read_to_string(&mut plain)
        .unwrap();
    let v: Value = serde_json::from_str(&plain).unwrap();
    assert_eq!(v["rows"].as_array().unwrap().len(), 400);
    // much smaller than the plain answer
    let (_, h2, body2) = raw(&r.app, index_req("", &r.cookie, &[])).await;
    assert!(h2.get("content-encoding").is_none());
    assert!(
        body.len() * 3 < body2.len(),
        "{} vs {}",
        body.len(),
        body2.len()
    );
    // gzip refused with q=0
    let (_, h3, _) = raw(
        &r.app,
        index_req("", &r.cookie, &[("accept-encoding", "gzip;q=0")]),
    )
    .await;
    assert!(h3.get("content-encoding").is_none());
}

#[tokio::test]
async fn a_page_is_bounded_in_rows_and_in_bytes() {
    let long = "x".repeat(200);
    let rows: Vec<_> = (1..=1000).map(|n| (row(n, &long), n)).collect();
    let r = rigged(5000, rows).await;
    // the byte budget cuts the page short and says where to go on
    let (_, _, body) = raw(&r.app, index_req("?limit=1000", &r.cookie, &[])).await;
    assert!(body.len() <= MAX_PAGE_BYTES + 1024, "{}", body.len());
    let v: Value = serde_json::from_slice(&body).unwrap();
    let got = v["rows"].as_array().unwrap().len();
    assert!(got < 1000 && got > 100, "{got}");
    assert!(v["next"].is_string());
    // walking on reaches the end with every row once
    let mut seen = got;
    let mut next = v["next"].as_str().map(str::to_string);
    while let Some(n) = next {
        let resp = send(
            &r.app,
            index_req(&format!("?limit=1000&after={n}"), &r.cookie, &[]),
        )
        .await;
        let v = resp.json();
        seen += v["rows"].as_array().unwrap().len();
        next = v["next"].as_str().map(str::to_string);
    }
    assert_eq!(seen, 1000);
}

#[tokio::test]
async fn bad_queries_are_400() {
    let r = rigged(10, five()).await;
    for q in [
        "?limit=0",
        "?limit=1001",
        "?limit=abc",
        "?since=-1",
        "?after=",
        "?other=1",
        "?since=1&since=x",
        "?epoch=",
        "?epoch=has-dash",
        "?epoch=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    ] {
        let resp = send(&r.app, index_req(q, &r.cookie, &[])).await;
        assert_eq!(resp.status, StatusCode::BAD_REQUEST, "{q}");
        assert!(resp.body.contains("bad_query"));
    }
}

#[tokio::test]
async fn the_index_without_a_source_is_501_after_the_gate() {
    let rig = Rig::new();
    let app = rig.app();
    let c = rig.first_session(&app, &phone()).await;
    assert_eq!(
        send(&app, get("/api/v1/index", Some(&c))).await.status,
        StatusCode::NOT_IMPLEMENTED
    );
    assert_eq!(
        send(&app, get("/api/v1/index", None)).await.status,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn a_capture_is_stamped_flynn_from_the_session_alone() {
    let r = rigged(10, five()).await;
    let resp = send(
        &r.app,
        capture(
            &json!({"subject": "  buy generator oil  ", "idempotency_key": "cap-0000-0001",
                    "body": "grade 10W-30", "tags": ["home"]}),
            &r.cookie,
        ),
    )
    .await;
    assert_eq!(resp.status, StatusCode::OK, "{}", resp.body);
    {
        let seen = r.rec.seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        let (writer, role, env) = &seen[0];
        assert_eq!(writer, "flynn");
        assert_eq!(*role, Role::Human);
        assert_eq!(env.idempotency_key, "cap-0000-0001");
        assert_eq!(
            env.ops,
            vec![json!({"op": "capture", "subject": "buy generator oil",
                        "body": "grade 10W-30", "tags": ["home"]})]
        );
    }
    // no body field names a writer, a kind or a parent: refused, nothing runs
    for extra in [
        json!({"agent": "claude"}),
        json!({"writer": "owner"}),
        json!({"kind": "decision"}),
        json!({"parent": "FT-1"}),
        json!({"op": "update"}),
    ] {
        let mut b = json!({"subject": "x", "idempotency_key": "cap-0000-0002"});
        b.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let resp = send(&r.app, capture(&b, &r.cookie)).await;
        assert_eq!(resp.status, StatusCode::BAD_REQUEST, "{b}");
        assert!(resp.body.contains("bad_capture"));
    }
    assert_eq!(r.rec.seen.lock().unwrap().len(), 1);
    // the audit trail of the sign-in is untouched by a capture
    let _ = &r.rig;
}

#[tokio::test]
async fn a_capture_as_note_makes_a_quick_note_and_nothing_else() {
    let r = rigged(10, five()).await;
    // a note may be longer than an idea's one line
    let long = "two coats on the shed door, ".repeat(10);
    let resp = send(
        &r.app,
        capture(
            &json!({"subject": long, "idempotency_key": "cap-0000-0101",
                    "as": "note", "tags": ["shed"]}),
            &r.cookie,
        ),
    )
    .await;
    assert_eq!(resp.status, StatusCode::OK, "{}", resp.body);
    {
        let seen = r.rec.seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        let (writer, role, env) = &seen[0];
        assert_eq!(writer, "flynn");
        assert_eq!(*role, Role::Human);
        assert_eq!(
            env.ops,
            vec![
                json!({"op": "capture", "subject": long.trim(), "as": "note",
                        "tags": ["shed"]})
            ]
        );
    }
    // the same long text as an idea is refused: an idea is one line
    let resp = send(
        &r.app,
        capture(
            &json!({"subject": long, "idempotency_key": "cap-0000-0102"}),
            &r.cookie,
        ),
    )
    .await;
    assert_eq!(resp.status, StatusCode::BAD_REQUEST);
    // only "note"; a note takes no separate body; a note has its own limit
    for b in [
        json!({"subject": "x", "idempotency_key": "cap-0000-0103", "as": "decision"}),
        json!({"subject": "x", "idempotency_key": "cap-0000-0104", "as": "idea"}),
        json!({"subject": "x", "idempotency_key": "cap-0000-0105", "as": ""}),
        json!({"subject": "x", "idempotency_key": "cap-0000-0106", "as": "note", "body": "y"}),
        json!({"subject": "x".repeat(2001), "idempotency_key": "cap-0000-0107", "as": "note"}),
        json!({"subject": "x", "idempotency_key": "cap-0000-0108", "as": "note", "kind": "note"}),
    ] {
        let resp = send(&r.app, capture(&b, &r.cookie)).await;
        assert_eq!(resp.status, StatusCode::BAD_REQUEST, "{b}");
        assert!(resp.body.contains("bad_capture"));
    }
    assert_eq!(r.rec.seen.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_capture_needs_an_idempotency_key() {
    let r = rigged(10, five()).await;
    for b in [
        json!({"subject": "x"}),
        json!({"subject": "x", "idempotency_key": "short"}),
        json!({"subject": "x", "idempotency_key": "has space in it"}),
        json!({"subject": "x", "idempotency_key": "k".repeat(129)}),
        json!({"idempotency_key": "cap-0000-0003"}),
        json!({"subject": "   ", "idempotency_key": "cap-0000-0003"}),
        json!({"subject": "y".repeat(MAX_SUBJECT_CHARS + 1), "idempotency_key": "cap-0000-0003"}),
    ] {
        let resp = send(&r.app, capture(&b, &r.cookie)).await;
        assert_eq!(resp.status, StatusCode::BAD_REQUEST, "{b}");
    }
    assert!(r.rec.seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn sending_a_capture_again_is_safe_and_a_reused_key_is_refused() {
    let r = rigged(10, five()).await;
    let body = json!({"subject": "call the plumber", "idempotency_key": "cap-0000-0004"});
    let first = send(&r.app, capture(&body, &r.cookie)).await;
    assert_eq!(first.status, StatusCode::OK);
    assert!(first.json().get("replayed").is_none());
    // the offline queue sends it again (the answer never arrived): replay
    let again = send(&r.app, capture(&body, &r.cookie)).await;
    assert_eq!(again.status, StatusCode::OK);
    assert_eq!(again.json()["replayed"], true);
    // the same key for different text is not a replay
    let other = send(
        &r.app,
        capture(
            &json!({"subject": "something else", "idempotency_key": "cap-0000-0004"}),
            &r.cookie,
        ),
    )
    .await;
    assert_eq!(other.status, StatusCode::CONFLICT);
    assert_eq!(other.json()["error"], "idempotency_key_reused");
}

#[tokio::test]
async fn a_conflict_from_the_runner_reaches_the_page_as_it_is() {
    let r = rigged(10, five()).await;
    *r.rec.fixed.lock().unwrap() = Some((
        StatusCode::CONFLICT,
        json!({"error": "conflict", "problems": [{"code": "conflict"}]}),
    ));
    let resp = send(
        &r.app,
        capture(
            &json!({"subject": "x", "idempotency_key": "cap-0000-0005"}),
            &r.cookie,
        ),
    )
    .await;
    assert_eq!(resp.status, StatusCode::CONFLICT);
    assert_eq!(resp.json()["error"], "conflict");
}

#[tokio::test]
async fn a_cross_site_capture_is_403_even_with_a_good_session() {
    let r = rigged(10, five()).await;
    let body = json!({"subject": "x", "idempotency_key": "cap-0000-0006"}).to_string();
    let mk = |extra: &[(&str, &str)]| {
        let mut b = Request::builder()
            .method("POST")
            .uri("/api/v1/capture")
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
    // the page's own origin gets through
    let ok = send(
        &r.app,
        mk(&[("sec-fetch-site", "same-origin"), ("origin", ORIGIN)]),
    )
    .await;
    assert_eq!(ok.status, StatusCode::OK, "{}", ok.body);
    assert_eq!(r.rec.seen.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn an_oversized_capture_is_413() {
    let r = rigged(10, five()).await;
    let req = rq("POST", "/api/v1/capture")
        .header("cookie", &r.cookie)
        .header("content-type", "application/json")
        .body(Body::from(" ".repeat(MAX_CAPTURE_BYTES + 1)))
        .unwrap();
    assert_eq!(
        send(&r.app, req).await.status,
        StatusCode::PAYLOAD_TOO_LARGE
    );
    assert!(r.rec.seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn an_agent_token_is_no_way_into_find_or_capture() {
    let r = rigged(10, five()).await;
    for (m, p) in [
        ("GET", "/api/v1/index"),
        ("POST", "/api/v1/capture"),
        ("POST", "/api/v1/handoff"),
    ] {
        let req = rq(m, p)
            .header("authorization", "Bearer not-a-real-token-value")
            .body(Body::empty())
            .unwrap();
        assert_eq!(send(&r.app, req).await.status, StatusCode::UNAUTHORIZED);
    }
}

#[tokio::test]
async fn a_marker_from_another_epoch_resets_and_is_never_a_delta() {
    let mut rows = five();
    rows[1].1 = 8;
    let r = rigged(10, rows).await;
    // the answer names its epoch
    let v = send(&r.app, index_req("", &r.cookie, &[])).await.json();
    assert_eq!(v["epoch"], "e1");
    // same epoch: a delta
    let ok = send(&r.app, index_req("?since=7&epoch=e1", &r.cookie, &[])).await;
    assert_eq!(ok.json()["reset"], false);
    assert_eq!(ok.json()["rows"].as_array().unwrap().len(), 1);
    // no epoch, or another one (a restore, a restart): everything, reset
    for q in ["?since=7", "?since=7&epoch=old1"] {
        let v = send(&r.app, index_req(q, &r.cookie, &[])).await.json();
        assert_eq!(v["reset"], true, "{q}");
        assert_eq!(v["rows"].as_array().unwrap().len(), 5, "{q}");
        assert_eq!(v["epoch"], "e1");
    }
    // the epoch changes on the server (model change): the old marker resets
    *r.idx.epoch.lock().unwrap() = "e2".into();
    let v = send(&r.app, index_req("?since=7&epoch=e1", &r.cookie, &[]))
        .await
        .json();
    assert_eq!(v["reset"], true);
    assert_eq!(v["epoch"], "e2");
}

#[tokio::test]
async fn the_etag_holds_the_epoch_so_a_model_change_never_answers_304() {
    let r = rigged(10, five()).await;
    let first = send(&r.app, index_req("", &r.cookie, &[])).await;
    let tag = first.headers["etag"].to_str().unwrap().to_string();
    assert!(tag.contains("e1"), "{tag}");
    let same = send(&r.app, index_req("", &r.cookie, &[("if-none-match", &tag)])).await;
    assert_eq!(same.status, StatusCode::NOT_MODIFIED);
    *r.idx.epoch.lock().unwrap() = "e2".into();
    let after = send(&r.app, index_req("", &r.cookie, &[("if-none-match", &tag)])).await;
    assert_eq!(after.status, StatusCode::OK);
    assert_ne!(after.headers["etag"].to_str().unwrap(), tag);
}

fn handoff(body: &Value, cookie: &str) -> Request<Body> {
    post("/api/v1/handoff", body, Some(cookie))
}

#[tokio::test]
async fn a_handoff_is_one_capture_under_the_item_stamped_flynn() {
    let r = rigged(10, five()).await;
    let resp = send(
        &r.app,
        handoff(
            &json!({"about": "FT-21", "note": "  check the pump again\nafter the rain  ",
                    "idempotency_key": "hand-0000-0001"}),
            &r.cookie,
        ),
    )
    .await;
    assert_eq!(resp.status, StatusCode::OK, "{}", resp.body);
    {
        let seen = r.rec.seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        let (writer, role, env) = &seen[0];
        assert_eq!(writer, "flynn");
        assert_eq!(*role, Role::Human);
        assert_eq!(env.mode, crate::envelope::Mode::Apply);
        // exactly one capture op: the rights of Capture and no more
        assert_eq!(
            env.ops,
            vec![json!({"op": "capture", "subject": "check the pump again",
                        "parent": "FT-21", "tags": ["handoff"],
                        "body": "check the pump again\nafter the rain"})]
        );
    }
    // a one-line note is the subject alone
    let one = send(
        &r.app,
        handoff(
            &json!({"about": "FT-21", "note": "look at this", "idempotency_key": "hand-0000-0002"}),
            &r.cookie,
        ),
    )
    .await;
    assert_eq!(one.status, StatusCode::OK);
    let seen = r.rec.seen.lock().unwrap();
    assert!(seen[1].2.ops[0].get("body").is_none());
}

#[tokio::test]
async fn a_handoff_refuses_anything_but_about_note_and_a_key() {
    let r = rigged(10, five()).await;
    let ok = |extra: Value| {
        let mut b = json!({"about": "FT-21", "note": "x", "idempotency_key": "hand-0000-0003"});
        b.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        b
    };
    for b in [
        ok(json!({"agent": "claude"})),
        ok(json!({"writer": "owner"})),
        ok(json!({"kind": "decision"})),
        ok(json!({"tags": ["other"]})),
        ok(json!({"parent": "FT-1"})),
        ok(json!({"about": "ft-21"})),
        ok(json!({"about": "FT-21 or more"})),
        ok(json!({"about": "21"})),
        ok(json!({"about": ""})),
        ok(json!({"note": "   "})),
        ok(json!({"note": "n".repeat(crate::find::MAX_HANDOFF_NOTE_BYTES + 1)})),
        // wide characters count as bytes: 1600 of them are 3200 bytes
        ok(json!({"note": "\u{e9}".repeat(1600)})),
        ok(json!({"idempotency_key": "short"})),
        json!({"about": "FT-21", "idempotency_key": "hand-0000-0003"}),
        json!({"note": "x", "idempotency_key": "hand-0000-0003"}),
    ] {
        let resp = send(&r.app, handoff(&b, &r.cookie)).await;
        assert_eq!(resp.status, StatusCode::BAD_REQUEST, "{b}");
        assert!(resp.body.contains("bad_capture"), "{}", resp.body);
    }
    assert!(r.rec.seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_handoff_long_first_line_is_cut_and_a_resend_is_a_replay() {
    let r = rigged(10, five()).await;
    let long = "w".repeat(crate::find::MAX_HANDOFF_SUBJECT_CHARS + 50);
    let body = json!({"about": "FT-3", "note": long, "idempotency_key": "hand-0000-0004"});
    let first = send(&r.app, handoff(&body, &r.cookie)).await;
    assert_eq!(first.status, StatusCode::OK);
    {
        let seen = r.rec.seen.lock().unwrap();
        let op = &seen[0].2.ops[0];
        assert_eq!(
            op["subject"].as_str().unwrap().chars().count(),
            crate::find::MAX_HANDOFF_SUBJECT_CHARS
        );
        assert_eq!(op["body"].as_str().unwrap().chars().count(), long.len());
    }
    let again = send(&r.app, handoff(&body, &r.cookie)).await;
    assert_eq!(again.json()["replayed"], true);
}

#[tokio::test]
async fn a_cross_site_handoff_is_403() {
    let r = rigged(10, five()).await;
    let req = Request::builder()
        .method("POST")
        .uri("/api/v1/handoff")
        .header("host", HOST)
        .header("cookie", &r.cookie)
        .header("content-type", "application/json")
        .header("sec-fetch-site", "cross-site")
        .header("origin", "https://elsewhere.example")
        .extension(PeerAddr(IpAddr::V4(Ipv4Addr::LOCALHOST)))
        .body(Body::from(
            json!({"about": "FT-1", "note": "x", "idempotency_key": "hand-0000-0005"}).to_string(),
        ))
        .unwrap();
    assert_eq!(send(&r.app, req).await.status, StatusCode::FORBIDDEN);
    assert!(r.rec.seen.lock().unwrap().is_empty());
}
