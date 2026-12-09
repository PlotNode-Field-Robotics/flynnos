//! The routes. The rule of this file (RL-57): until sign-in exists, every
//! route except `GET /api/v1/health` and `GET /api/v1/build` is refused with
//! 401 before it looks at the request body or any path detail.

use crate::envelope::CommandEnvelope;
use crate::guard::HostPolicy;
use crate::hub::{Entry, Hub, Notice};
use crate::{API_VERSION, EnvelopeError};
use axum::Router;
use axum::extract::{Request, State};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get};
use http::{HeaderMap, HeaderValue, StatusCode, header};
use serde_json::{Value, json};
use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Semaphore, broadcast, mpsc};
use tokio_stream::wrappers::ReceiverStream;
use tokio_util::sync::CancellationToken;

/// The header a client sends with its own build id.
pub const BUILD_HEADER: &str = "x-flynn-build";
/// The largest command body.
pub const MAX_COMMAND_BYTES: usize = 64 * 1024;
/// At most this many `/events` streams at once, in all. Stage 2 must add a
/// per-session cap as well: one signed-in session must not be able to use
/// them all (and so lock the others out).
pub const MAX_STREAMS: usize = 32;
/// An `/events` stream ends after this long; the client reconnects with its
/// last event id and loses nothing.
pub const STREAM_MAX_LIFE: Duration = Duration::from_secs(30 * 60);
/// The SSE heartbeat comment (inside the 15 to 30 s the design asks for).
pub const HEARTBEAT: Duration = Duration::from_secs(20);
/// A client that cannot take an event for this long is dropped.
const SEND_STALL: Duration = Duration::from_secs(10);
/// `build.json` in the web dir is read up to this size.
const BUILD_FILE_MAX: u64 = 4096;

/// Decides whether a request is from a signed-in person. Stage 2 supplies the
/// real one (passkey session); until then only [`DenyAll`] exists.
pub trait Gate: Send + Sync + 'static {
    fn allow(&self, headers: &HeaderMap) -> bool;
}

/// Nobody is signed in: every gated route answers 401.
pub struct DenyAll;

impl Gate for DenyAll {
    fn allow(&self, _headers: &HeaderMap) -> bool {
        false
    }
}

/// What `GET /api/v1/build` reports.
#[derive(Clone, Debug)]
pub struct BuildInfo {
    /// This daemon's own version string.
    pub server: String,
    /// The directory of the web build in use (the updater's `current` link);
    /// its `build.json` holds `{"build_id": "..."}`. Read on every request, so
    /// a flipped link shows at once. `None`: no web build is served from here.
    pub web_dir: Option<PathBuf>,
}

impl BuildInfo {
    /// The build id of the web build now in place.
    pub fn web_build(&self) -> Option<String> {
        use std::io::Read;
        let dir = self.web_dir.as_ref()?;
        let f = std::fs::File::open(dir.join("build.json")).ok()?;
        let mut buf = Vec::new();
        f.take(BUILD_FILE_MAX).read_to_end(&mut buf).ok()?;
        let v: Value = serde_json::from_slice(&buf).ok()?;
        let id = v.get("build_id")?.as_str()?;
        let ok = !id.is_empty()
            && id.len() <= 64
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b'_');
        ok.then(|| id.to_string())
    }
}

/// Everything the routes share.
#[derive(Clone)]
pub struct ApiState {
    gate: Arc<dyn Gate>,
    hub: Arc<Hub>,
    build: BuildInfo,
    streams: Arc<Semaphore>,
    stop: CancellationToken,
    stream_life: Duration,
    heartbeat: Duration,
    hosts: Arc<HostPolicy>,
}

impl ApiState {
    pub fn new(
        gate: Arc<dyn Gate>,
        hub: Arc<Hub>,
        build: BuildInfo,
        stop: CancellationToken,
    ) -> ApiState {
        ApiState {
            gate,
            hub,
            build,
            streams: Arc::new(Semaphore::new(MAX_STREAMS)),
            stop,
            stream_life: STREAM_MAX_LIFE,
            heartbeat: HEARTBEAT,
            hosts: Arc::new(HostPolicy::new(&[], 0)),
        }
    }

    /// The public host names the listener answers to besides the loopback
    /// names (`[portal] hosts`), and the port it listens on. Any other `Host`
    /// is refused with 421; a write must name exactly these origins.
    pub fn with_hosts(mut self, hosts: &[String], listen_port: u16) -> ApiState {
        self.hosts = Arc::new(HostPolicy::new(hosts, listen_port));
        self
    }

    /// Other stream limits (tests use short ones).
    pub fn with_stream_limits(
        mut self,
        max_streams: usize,
        life: Duration,
        heartbeat: Duration,
    ) -> ApiState {
        self.streams = Arc::new(Semaphore::new(max_streams));
        self.stream_life = life;
        self.heartbeat = heartbeat;
        self
    }
}

pub fn router(state: ApiState) -> Router {
    Router::new()
        .route("/api/v1/health", get(health))
        .route("/api/v1/build", get(build))
        // other methods on this route are the same 401 as any unknown route,
        // not a 405 with an `Allow` header that would name it: the handler
        // itself tells the methods apart (a method router adds `Allow`)
        .route("/api/v1/command", any(command))
        .route("/api/v1", any(gated_unknown))
        .route("/api/v1/{*rest}", any(gated_unknown))
        .route("/events", get(events))
        .fallback(not_found)
        .layer(axum::middleware::from_fn_with_state(
            Arc::clone(&state.hosts),
            crate::guard::guard,
        ))
        .with_state(state)
}

pub(crate) fn reply(status: StatusCode, body: Value) -> Response {
    let mut r = (status, body.to_string()).into_response();
    let h = r.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    r
}

fn sign_in_required() -> Response {
    reply(
        StatusCode::UNAUTHORIZED,
        json!({"error": "sign_in_required"}),
    )
}

async fn health() -> Response {
    reply(StatusCode::OK, json!({"ok": true, "api": API_VERSION}))
}

async fn build(State(s): State<ApiState>, headers: HeaderMap) -> Response {
    let web = s.build.web_build();
    let client = headers
        .get(BUILD_HEADER)
        .and_then(|v| v.to_str().ok())
        .filter(|v| v.len() <= 64);
    // stale only when both ids are known and differ
    let stale = match (&web, client) {
        (Some(w), Some(c)) => json!(w != c),
        _ => Value::Null,
    };
    reply(
        StatusCode::OK,
        json!({
            "api": API_VERSION,
            "server": s.build.server,
            "web": web,
            "client_stale": stale,
        }),
    )
}

/// Any other `/api/v1` path or method. Signed out it is 401 whether or not
/// the route exists, so the answer teaches nothing.
async fn gated_unknown(State(s): State<ApiState>, req: Request) -> Response {
    if !s.gate.allow(req.headers()) {
        return sign_in_required();
    }
    reply(StatusCode::NOT_FOUND, json!({"error": "not_found"}))
}

async fn not_found() -> Response {
    reply(StatusCode::NOT_FOUND, json!({"error": "not_found"}))
}

/// `POST /api/v1/command`: the envelope over `plan`/`apply`.
async fn command(State(s): State<ApiState>, req: Request) -> Response {
    if req.method() != http::Method::POST {
        return gated_unknown(State(s), req).await;
    }
    // the gate first: a signed-out caller's body is never read
    if !s.gate.allow(req.headers()) {
        return sign_in_required();
    }
    let body = match axum::body::to_bytes(req.into_body(), MAX_COMMAND_BYTES).await {
        Ok(b) => b,
        Err(_) => {
            return reply(
                StatusCode::PAYLOAD_TOO_LARGE,
                json!({"error": "too_large", "max_bytes": MAX_COMMAND_BYTES}),
            );
        }
    };
    match CommandEnvelope::parse(&body) {
        Err(e) => reply(
            StatusCode::BAD_REQUEST,
            json!({"error": "bad_envelope", "message": e.to_string(), "kind": kind_of(&e)}),
        ),
        // Stage 2 calls plan/apply here, as the signed-in person. No gate
        // lets anyone through before that, so this is not reachable in a
        // running daemon.
        Ok(_) => reply(
            StatusCode::NOT_IMPLEMENTED,
            json!({"error": "not_implemented"}),
        ),
    }
}

fn kind_of(e: &EnvelopeError) -> &'static str {
    match e {
        EnvelopeError::Json(_) => "json",
        EnvelopeError::Version(_) => "version",
        EnvelopeError::Key => "key",
        EnvelopeError::Ops => "ops",
        EnvelopeError::Plan => "plan",
    }
}

fn changed(n: &Notice) -> Event {
    Event::default()
        .id(n.seq.to_string())
        .event("changed")
        .data(json!({"kind": n.kind, "id": n.id, "seq": n.seq}).to_string())
}

fn resync(head: u64) -> Event {
    Event::default()
        .id(head.to_string())
        .event("resync")
        .data(json!({"seq": head}).to_string())
}

/// `GET /events`: the change stream.
async fn events(State(s): State<ApiState>, headers: HeaderMap) -> Response {
    if !s.gate.allow(&headers) {
        return sign_in_required();
    }
    let Ok(permit) = Arc::clone(&s.streams).try_acquire_owned() else {
        return reply(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({"error": "too_many_streams"}),
        );
    };
    // a Last-Event-ID that is not a number (or not even ASCII) is from
    // nowhere we know: resync
    let last = headers.get("last-event-id").map(|v| {
        v.to_str()
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok())
            .unwrap_or(u64::MAX)
    });
    let (backlog, rx, skip) = s.hub.subscribe(last);
    let (tx, out) = mpsc::channel::<Result<Event, Infallible>>(16);
    let hub = Arc::clone(&s.hub);
    let (stop, life) = (s.stop.clone(), s.stream_life);
    tokio::spawn(async move {
        let _permit = permit;
        pump(hub, backlog, rx, skip, tx, stop, life).await;
    });
    let sse = Sse::new(ReceiverStream::new(out))
        .keep_alive(KeepAlive::new().interval(s.heartbeat).text("heartbeat"));
    let mut r = sse.into_response();
    let h = r.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    // belt and braces for any proxy that buffers by default
    h.insert("x-accel-buffering", HeaderValue::from_static("no"));
    r
}

async fn send(tx: &mpsc::Sender<Result<Event, Infallible>>, e: Event) -> bool {
    matches!(
        tokio::time::timeout(SEND_STALL, tx.send(Ok(e))).await,
        Ok(Ok(()))
    )
}

async fn pump(
    hub: Arc<Hub>,
    backlog: crate::hub::Backlog,
    mut rx: broadcast::Receiver<Entry>,
    skip: u64,
    tx: mpsc::Sender<Result<Event, Infallible>>,
    stop: CancellationToken,
    life: Duration,
) {
    if let Some(head) = backlog.resync {
        if !send(&tx, resync(head)).await {
            return;
        }
    } else {
        for n in &backlog.notices {
            if !send(&tx, changed(n)).await {
                return;
            }
        }
    }
    let end = tokio::time::sleep(life);
    tokio::pin!(end);
    loop {
        let ok = tokio::select! {
            _ = stop.cancelled() => return,
            _ = &mut end => return,
            _ = tx.closed() => return,
            r = rx.recv() => match r {
                Ok(e) if e.ord <= skip => true,
                Ok(e) => send(&tx, changed(&e.notice)).await,
                // fell behind the live buffer: the client refetches everything
                Err(broadcast::error::RecvError::Lagged(_)) => send(&tx, resync(hub.head())).await,
                Err(broadcast::error::RecvError::Closed) => return,
            },
        };
        if !ok {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    struct AllowAll;
    impl Gate for AllowAll {
        fn allow(&self, _: &HeaderMap) -> bool {
            true
        }
    }

    fn app(gate: Arc<dyn Gate>, hub: Arc<Hub>, web_dir: Option<PathBuf>) -> Router {
        router(
            ApiState::new(
                gate,
                hub,
                BuildInfo {
                    server: "test-1".into(),
                    web_dir,
                },
                CancellationToken::new(),
            )
            .with_hosts(&[], 8791),
        )
    }

    async fn call(app: &Router, req: http::Request<Body>) -> (StatusCode, HeaderMap, String) {
        let r = app.clone().oneshot(req).await.unwrap();
        let (p, b) = r.into_parts();
        let bytes = b.collect().await.unwrap().to_bytes();
        (
            p.status,
            p.headers,
            String::from_utf8_lossy(&bytes).into_owned(),
        )
    }

    /// A request as the proxy would pass it: the Host header is set.
    fn rq(method: &str, path: &str) -> http::request::Builder {
        http::Request::builder()
            .method(method)
            .uri(path)
            .header("host", "localhost")
    }

    /// A write as the Portal page sends it.
    fn rq_write(method: &str, path: &str) -> http::request::Builder {
        rq(method, path)
            .header("sec-fetch-site", "same-origin")
            .header("origin", "http://localhost:8791")
    }

    fn get_req(path: &str) -> http::Request<Body> {
        rq("GET", path).body(Body::empty()).unwrap()
    }

    #[tokio::test]
    async fn signed_out_everything_but_health_and_build_is_401() {
        let app = app(Arc::new(DenyAll), Arc::new(Hub::new(0)), None);
        for p in ["/api/v1/health", "/api/v1/build"] {
            assert_eq!(call(&app, get_req(p)).await.0, StatusCode::OK, "{p}");
        }
        for p in [
            "/api/v1",
            "/api/v1/items",
            "/api/v1/items/FT-1",
            "/api/v1/brief",
            "/api/v1/no/such/thing",
            "/events",
        ] {
            let (st, h, body) = call(&app, get_req(p)).await;
            assert_eq!(st, StatusCode::UNAUTHORIZED, "{p}");
            assert_eq!(h["cache-control"], "no-store");
            assert!(body.contains("sign_in_required"));
        }
        // any method, and the command route, with or without a body
        for m in ["POST", "PUT", "DELETE", "PATCH"] {
            let req = rq_write(m, "/api/v1/items").body(Body::empty()).unwrap();
            assert_eq!(call(&app, req).await.0, StatusCode::UNAUTHORIZED, "{m}");
        }
        // the command route says nothing about itself to other methods: the
        // same 401 as an unknown route, no 405 and no Allow header
        for m in ["GET", "PUT", "DELETE", "PATCH", "OPTIONS"] {
            let req = rq_write(m, "/api/v1/command").body(Body::empty()).unwrap();
            let (st, h, _) = call(&app, req).await;
            assert_eq!(st, StatusCode::UNAUTHORIZED, "{m}");
            assert!(h.get("allow").is_none(), "{m}");
        }
        let req = rq_write("POST", "/api/v1/command")
            .body(Body::from(
                r#"{"v":1,"mode":"plan","ops":[{}],"idempotency_key":"k-12345678"}"#,
            ))
            .unwrap();
        assert_eq!(call(&app, req).await.0, StatusCode::UNAUTHORIZED);
        // not under /api/v1 and not a route: plain 404
        assert_eq!(call(&app, get_req("/nope")).await.0, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn build_reports_the_web_build_and_whether_the_client_is_stale() {
        let dir = std::env::temp_dir().join(format!("portal-api-build-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("build.json"), r#"{"build_id":"abc123"}"#).unwrap();
        let app = app(Arc::new(DenyAll), Arc::new(Hub::new(0)), Some(dir.clone()));
        let req = rq("GET", "/api/v1/build")
            .header(BUILD_HEADER, "old999")
            .body(Body::empty())
            .unwrap();
        let (_, _, body) = call(&app, req).await;
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["web"], "abc123");
        assert_eq!(v["client_stale"], true);
        let req = rq("GET", "/api/v1/build")
            .header(BUILD_HEADER, "abc123")
            .body(Body::empty())
            .unwrap();
        let (_, _, body) = call(&app, req).await;
        assert_eq!(
            serde_json::from_str::<Value>(&body).unwrap()["client_stale"],
            false
        );
        // no header: unknown, not a guess
        let (_, _, body) = call(&app, get_req("/api/v1/build")).await;
        assert!(serde_json::from_str::<Value>(&body).unwrap()["client_stale"].is_null());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_gate_that_allows_reaches_the_envelope_check() {
        let app = app(Arc::new(AllowAll), Arc::new(Hub::new(0)), None);
        let req = rq_write("POST", "/api/v1/command")
            .body(Body::from("{}"))
            .unwrap();
        assert_eq!(call(&app, req).await.0, StatusCode::BAD_REQUEST);
        let req = rq_write("POST", "/api/v1/command")
            .body(Body::from(vec![b' '; MAX_COMMAND_BYTES + 1]))
            .unwrap();
        assert_eq!(call(&app, req).await.0, StatusCode::PAYLOAD_TOO_LARGE);
        let req = rq_write("POST", "/api/v1/command")
            .body(Body::from(
                r#"{"v":1,"mode":"plan","ops":[{"op":"capture"}],"idempotency_key":"k-12345678"}"#,
            ))
            .unwrap();
        assert_eq!(call(&app, req).await.0, StatusCode::NOT_IMPLEMENTED);
        assert_eq!(
            call(&app, get_req("/api/v1/nothing")).await.0,
            StatusCode::NOT_FOUND
        );
    }

    /// Read from a streaming body until `want` appears or it ends.
    async fn read_until(body: &mut Body, want: &str) -> String {
        let mut got = String::new();
        // longer than the test heartbeat (20 s) and shorter than the test
        // lifetime would matter: under paused time this is virtual, and with
        // real time it only matters when something is wrong
        let t = tokio::time::timeout(Duration::from_secs(40), async {
            while let Some(f) = body.frame().await {
                if let Ok(d) = f.unwrap().into_data() {
                    got.push_str(&String::from_utf8_lossy(&d));
                    if got.contains(want) {
                        return;
                    }
                }
            }
        })
        .await;
        assert!(t.is_ok(), "waited for {want:?}, got {got:?}");
        got
    }

    #[tokio::test]
    async fn the_stream_replays_then_goes_live_with_ledger_seq_ids() {
        let hub = Arc::new(Hub::new(10));
        hub.publish("FT", "FT-1", 11);
        hub.publish("ledger", "", 12);
        let app = app(Arc::new(AllowAll), Arc::clone(&hub), None);
        let req = rq("GET", "/events")
            .header("last-event-id", "11")
            .body(Body::empty())
            .unwrap();
        let r = app.clone().oneshot(req).await.unwrap();
        assert_eq!(r.headers()["content-type"], "text/event-stream");
        assert_eq!(r.headers()["x-accel-buffering"], "no");
        let mut body = r.into_body();
        let got = read_until(&mut body, "id: 12").await;
        assert!(got.contains("event: changed"));
        assert!(
            got.contains(r#"{"id":"","kind":"ledger","seq":12}"#),
            "{got}"
        );
        assert!(!got.contains("id: 11"));
        hub.publish("FT", "FT-2", 13);
        let got = read_until(&mut body, "id: 13").await;
        assert!(got.contains("FT-2"), "{got}");
    }

    #[tokio::test]
    async fn a_client_too_far_behind_gets_resync() {
        let hub = Arc::new(Hub::new(1000));
        let app = app(Arc::new(AllowAll), Arc::clone(&hub), None);
        for bad in [
            http::HeaderValue::from_static("3"),
            http::HeaderValue::from_static("not-a-number"),
            // not ASCII
            http::HeaderValue::from_bytes(&[0xe9, 0x31]).unwrap(),
        ] {
            let req = rq("GET", "/events")
                .header("last-event-id", bad)
                .body(Body::empty())
                .unwrap();
            let r = app.clone().oneshot(req).await.unwrap();
            let mut body = r.into_body();
            let got = read_until(&mut body, "resync").await;
            assert!(got.contains("id: 1000"), "{got}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_stream_sends_a_heartbeat_and_ends_at_its_lifetime() {
        let hub = Arc::new(Hub::new(0));
        let app = router(
            ApiState::new(
                Arc::new(AllowAll),
                hub,
                BuildInfo {
                    server: "t".into(),
                    web_dir: None,
                },
                CancellationToken::new(),
            )
            .with_stream_limits(2, Duration::from_secs(50), Duration::from_secs(20)),
        );
        let r = app.clone().oneshot(get_req("/events")).await.unwrap();
        let mut body = r.into_body();
        let got = read_until(&mut body, "heartbeat").await;
        assert!(got.starts_with(':'), "{got}");
        // the lifetime ends the stream
        let t = tokio::time::timeout(Duration::from_secs(120), async {
            while body.frame().await.is_some() {}
        })
        .await;
        assert!(t.is_ok());
    }

    #[tokio::test]
    async fn streams_are_capped() {
        let app = router(
            ApiState::new(
                Arc::new(AllowAll),
                Arc::new(Hub::new(0)),
                BuildInfo {
                    server: "t".into(),
                    web_dir: None,
                },
                CancellationToken::new(),
            )
            .with_stream_limits(1, Duration::from_secs(60), Duration::from_secs(20)),
        );
        let first = app.clone().oneshot(get_req("/events")).await.unwrap();
        assert_eq!(first.status(), StatusCode::OK);
        let (st, _, _) = call(&app, get_req("/events")).await;
        assert_eq!(st, StatusCode::SERVICE_UNAVAILABLE);
        drop(first);
    }

    #[tokio::test]
    async fn only_allowed_host_names_are_answered() {
        let state = ApiState::new(
            Arc::new(DenyAll),
            Arc::new(Hub::new(0)),
            BuildInfo {
                server: "t".into(),
                web_dir: None,
            },
            CancellationToken::new(),
        )
        .with_hosts(&["portal.example.invalid".to_string()], 8791);
        let app = router(state);
        let with_host = |h: &str, path: &str| {
            http::Request::get(path)
                .header("host", h)
                .body(Body::empty())
                .unwrap()
        };
        for ok in ["portal.example.invalid", "localhost:8791", "127.0.0.1"] {
            let (st, _, _) = call(&app, with_host(ok, "/api/v1/health")).await;
            assert_eq!(st, StatusCode::OK, "{ok}");
        }
        for bad in ["evil.example", "portal.example.invalid.evil.example", ""] {
            for path in ["/api/v1/health", "/api/v1/items", "/events", "/nope"] {
                let (st, _, body) = call(&app, with_host(bad, path)).await;
                assert_eq!(st, StatusCode::MISDIRECTED_REQUEST, "{bad:?} {path}");
                assert!(body.contains("wrong_host"));
            }
        }
        // no Host header at all
        let req = http::Request::get("/api/v1/health")
            .body(Body::empty())
            .unwrap();
        assert_eq!(call(&app, req).await.0, StatusCode::MISDIRECTED_REQUEST);
        // X-Forwarded-Host is never trusted
        let req = http::Request::get("/api/v1/health")
            .header("host", "evil.example")
            .header("x-forwarded-host", "portal.example.invalid")
            .body(Body::empty())
            .unwrap();
        assert_eq!(call(&app, req).await.0, StatusCode::MISDIRECTED_REQUEST);
    }

    #[tokio::test]
    async fn writes_from_other_pages_are_refused_before_sign_in_is_asked() {
        let app = app(Arc::new(DenyAll), Arc::new(Hub::new(0)), None);
        let body = r#"{"v":1,"mode":"plan","ops":[{}],"idempotency_key":"k-12345678"}"#;
        let post = |extra: &[(&str, &str)]| {
            let mut b = rq("POST", "/api/v1/command");
            for (k, v) in extra {
                b = b.header(*k, *v);
            }
            b.body(Body::from(body)).unwrap()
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
            (vec![("origin", "null")], "bad_origin"),
        ] {
            let (st, _, b) = call(&app, post(&extra)).await;
            assert_eq!(st, StatusCode::FORBIDDEN, "{extra:?}");
            assert!(b.contains(code), "{extra:?} {b}");
        }
        // a same-origin page gets the sign-in answer
        let (st, _, _) = call(
            &app,
            post(&[
                ("sec-fetch-site", "same-origin"),
                ("origin", "http://localhost:8791"),
            ]),
        )
        .await;
        assert_eq!(st, StatusCode::UNAUTHORIZED);
        // reads are not subject to the origin check
        assert_eq!(
            call(&app, get_req("/api/v1/health")).await.0,
            StatusCode::OK
        );
    }
}
