//! Remote MCP over the internet with OAuth (docs/design/remote-mcp.md):
//! the HTTP side of `flynnos-auth`. GRID serves [`router`] on a loopback
//! address behind the tunnel; every rule lives in `flynnos_auth::Engine`,
//! this module only speaks HTTP, keeps the per-process limits and writes the
//! audit lines.
//!
//! Routes (all on one host, the issuer's):
//! - `GET /.well-known/oauth-protected-resource[/mcp]` (RFC 9728)
//! - `GET /.well-known/oauth-authorization-server` (RFC 8414)
//! - `GET /authorize`, `POST /authorize/confirm` (consent page, owner PIN)
//! - `POST /token`, `POST /revoke` (form-urlencoded)
//! - `/mcp`: bearer token → grant → [`RemoteIdentity`] on the request.
//!
//! Nothing here logs a token, code, PIN, cookie, the `Authorization` header
//! or a form body.

mod page;

use crate::core::RemoteIdentity;
use crate::server::FlynnServer;
use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use flynnos_auth::engine::{
    AuthorizeError, AuthorizeParams, Begin, Confirmed, Decision, TokenRequest,
};
use flynnos_auth::limit::Limiter;
use flynnos_auth::state::State as AuthState;
use flynnos_auth::{AuthDir, Engine, OsRng, ScopeSet, pin, secret};
use iotower::Level;
use serde_json::json;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The largest `/mcp` body accepted (checked before parsing).
pub const MAX_MCP_BODY: usize = 1024 * 1024;
/// The largest form body (`/token`, `/revoke`, `/authorize/confirm`).
pub const MAX_FORM_BODY: usize = 16 * 1024;
/// The consent cookie's name is this plus the first 16 characters of the
/// request id, so a second consent tab does not overwrite the first.
pub const COOKIE: &str = "__Host-fos_c_";
/// `/mcp` per grant: steady rate and burst.
pub const MCP_PER_MIN: u32 = 120;
pub const MCP_BURST: u32 = 30;
/// `/token` failures per source address.
pub const TOKEN_FAIL_PER_MIN: u32 = 20;
/// `/revoke` requests per source address.
pub const REVOKE_PER_MIN: u32 = 30;
/// `/mcp` requests answered 401, per source address.
pub const MCP_FAIL_PER_MIN: u32 = 30;
/// `/authorize` refusals per source address.
pub const AUTHORIZE_FAIL_PER_MIN: u32 = 30;
/// Request-noise log lines per source address ([`Remote::noise`]).
pub const NOISE_PER_MIN: u32 = 60;

/// The I/O TOWER source of the security record: grants, PIN tries, locks.
/// The service also writes its warnings and errors to its own log, so they
/// outlive a restart.
pub const AUDIT_SOURCE: &str = "flynnos.auth";
/// The source of what anyone on the internet can cause (refusals, limits,
/// consent pages). It has its own log budget, so it cannot crowd out
/// [`AUDIT_SOURCE`].
pub const NOISE_SOURCE: &str = "flynnos.auth.requests";

/// The peer address of a connection, put on each request by [`serve`].
#[derive(Clone, Copy, Debug)]
pub struct PeerAddr(pub std::net::SocketAddr);

/// The cookie name for a consent request.
pub fn cookie_name(id: &str) -> String {
    let p: String = id
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(16)
        .collect();
    format!("{COOKIE}{p}")
}

/// Wall-clock milliseconds (injectable for tests).
pub type WallClock = Arc<dyn Fn() -> i64 + Send + Sync>;

pub fn system_wall() -> WallClock {
    Arc::new(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0)
    })
}

struct Limits {
    mcp: Limiter,
    token_fail: Limiter,
    revoke: Limiter,
    mcp_fail: Limiter,
    authorize_fail: Limiter,
    noise: Limiter,
}

/// The remote endpoints' shared state.
pub struct Remote {
    /// Swapped whole when the config is reloaded ([`Remote::set_engine`]).
    engine: std::sync::RwLock<Arc<Engine>>,
    pub dir: AuthDir,
    host: String,
    logs: Arc<iotower::LogBus>,
    /// One Argon2 check at a time.
    pin_slot: tokio::sync::Semaphore,
    limits: Mutex<Limits>,
    started: Instant,
    wall: WallClock,
    /// How times are shown on the consent page (F-013).
    zone: flynnos_platform::HomeZone,
}

impl Remote {
    pub fn new(
        engine: Engine,
        dir: AuthDir,
        logs: Arc<iotower::LogBus>,
        wall: WallClock,
        zone: flynnos_platform::HomeZone,
    ) -> Remote {
        let host = engine
            .issuer
            .split_once("://")
            .map_or(engine.issuer.as_str(), |(_, h)| h)
            .to_string();
        Remote {
            engine: std::sync::RwLock::new(Arc::new(engine)),
            dir,
            host,
            logs,
            pin_slot: tokio::sync::Semaphore::new(1),
            limits: Mutex::new(Limits {
                mcp: Limiter::new(MCP_PER_MIN, MCP_BURST, 4096),
                token_fail: Limiter::new(TOKEN_FAIL_PER_MIN, TOKEN_FAIL_PER_MIN, 4096),
                revoke: Limiter::new(REVOKE_PER_MIN, REVOKE_PER_MIN, 4096),
                mcp_fail: Limiter::new(MCP_FAIL_PER_MIN, MCP_FAIL_PER_MIN, 4096),
                authorize_fail: Limiter::new(AUTHORIZE_FAIL_PER_MIN, AUTHORIZE_FAIL_PER_MIN, 4096),
                noise: Limiter::new(NOISE_PER_MIN, NOISE_PER_MIN, 4096),
            }),
            started: Instant::now(),
            wall,
            zone,
        }
    }

    /// The engine as configured now.
    pub fn engine(&self) -> Arc<Engine> {
        Arc::clone(&self.engine.read().expect("engine lock"))
    }

    /// Use a new client allowlist and grant lifetime at once (a config
    /// reload): narrowing a client narrows its live grants on their next
    /// request. The public URL cannot change without a restart.
    pub fn set_engine(&self, e: Engine) -> Result<(), String> {
        if e.issuer != self.engine().issuer {
            return Err("public_url changed; restart the service to use it".into());
        }
        *self.engine.write().expect("engine lock") = Arc::new(e);
        self.audit(Level::Warn, "clients.reloaded", &[]);
        Ok(())
    }

    fn now(&self) -> i64 {
        (self.wall)()
    }

    fn mono(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    /// A security event. Never for something a stranger can repeat at will:
    /// that is [`Remote::noise`].
    fn audit(&self, level: Level, event: &str, fields: &[(&str, &str)]) {
        self.logs.log(AUDIT_SOURCE, level, event, fields);
    }

    /// An event anyone can cause, logged at most [`NOISE_PER_MIN`] times a
    /// minute for `key` (a source address or a grant id).
    fn noise(&self, key: &str, level: Level, event: &str, fields: &[(&str, &str)]) {
        let mono = self.mono();
        let allowed = self
            .limits
            .lock()
            .expect("limits lock")
            .noise
            .take(key, mono)
            .is_ok();
        if allowed {
            self.logs.log(NOISE_SOURCE, level, event, fields);
        }
    }

    /// Grant-store I/O (file locks, fsync) never blocks a runtime worker:
    /// on a multi-thread runtime it runs in `block_in_place`.
    fn blocking<T>(f: impl FnOnce() -> T) -> T {
        match tokio::runtime::Handle::try_current().map(|h| h.runtime_flavor()) {
            Ok(tokio::runtime::RuntimeFlavor::MultiThread) => tokio::task::block_in_place(f),
            _ => f(),
        }
    }

    fn update<R>(&self, f: impl FnOnce(&mut AuthState) -> R) -> Result<R, Response> {
        Self::blocking(|| self.dir.update(f))
            .map(|(r, _)| r)
            .map_err(|e| {
                self.audit(Level::Error, "store.error", &[("error", &e.to_string())]);
                plain(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "the grant store is unavailable",
                )
            })
    }

    fn read(&self) -> Result<AuthState, Response> {
        Self::blocking(|| self.dir.read()).map_err(|e| {
            self.audit(Level::Error, "store.error", &[("error", &e.to_string())]);
            plain(
                StatusCode::SERVICE_UNAVAILABLE,
                "the grant store is unavailable",
            )
        })
    }

    /// Is this source over `which` limit already? (Checked before any work.)
    fn over(&self, which: fn(&mut Limits) -> &mut Limiter, source: &str) -> Option<Response> {
        let mono = self.mono();
        let mut l = self.limits.lock().expect("limits lock");
        if which(&mut l).would_allow(source, mono) {
            return None;
        }
        drop(l);
        Some(too_many(self, source, 60))
    }

    /// Count one event for `source` against `which`.
    fn count(&self, which: fn(&mut Limits) -> &mut Limiter, source: &str) {
        let mono = self.mono();
        let _ = which(&mut self.limits.lock().expect("limits lock")).take(source, mono);
    }

    fn resource_metadata_url(&self) -> String {
        format!(
            "{}/.well-known/oauth-protected-resource/mcp",
            self.engine().issuer
        )
    }
}

// ---------------------------------------------------------------- helpers

fn too_many(r: &Remote, source: &str, wait: u64) -> Response {
    r.noise(
        source,
        Level::Warn,
        "rs.rate_limited",
        &[("source", source)],
    );
    let mut resp = plain(
        StatusCode::TOO_MANY_REQUESTS,
        "too many requests; slow down",
    );
    if let Ok(v) = HeaderValue::from_str(&wait.to_string()) {
        resp.headers_mut().insert(header::RETRY_AFTER, v);
    }
    resp
}

fn plain(status: StatusCode, msg: &str) -> Response {
    (
        status,
        [(header::CACHE_CONTROL, "no-store")],
        msg.to_string(),
    )
        .into_response()
}

fn json_resp(status: StatusCode, v: serde_json::Value) -> Response {
    (
        status,
        [
            (header::CONTENT_TYPE, "application/json"),
            (header::CACHE_CONTROL, "no-store"),
            (header::PRAGMA, "no-cache"),
        ],
        v.to_string(),
    )
        .into_response()
}

fn redirect(url: &str) -> Response {
    let mut r = StatusCode::SEE_OTHER.into_response();
    if let Ok(v) = HeaderValue::from_str(url) {
        r.headers_mut().insert(header::LOCATION, v);
    }
    r.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

/// Percent-decode a form or query component (`+` is a space).
fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                let h = std::str::from_utf8(&b[i + 1..i + 3]).ok();
                match h.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                    Some(v) => {
                        out.push(v);
                        i += 2;
                    }
                    None => out.push(b'%'),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `a=1&b=2` → pairs (all of them, in order; repeated keys kept).
pub fn parse_form(s: &str) -> Vec<(String, String)> {
    s.split('&')
        .filter(|p| !p.is_empty())
        .map(|p| match p.split_once('=') {
            Some((k, v)) => (decode(k), decode(v)),
            None => (decode(p), String::new()),
        })
        .collect()
}

/// The single value of `k`; a repeated parameter is an error (RFC 6749 §3.1).
fn one(f: &[(String, String)], k: &str) -> Result<Option<String>, String> {
    let mut it = f.iter().filter(|(a, _)| a == k);
    let v = it.next().map(|(_, v)| v.clone());
    if it.next().is_some() {
        return Err(format!("{k} is repeated"));
    }
    Ok(v)
}

/// The source address: `CF-Connecting-IP` when it parses as an address (only
/// cloudflared reaches the loopback listener), else `direct`. Used for
/// limits and logs, never to grant anything.
pub fn source_of(h: &HeaderMap, peer: Option<std::net::IpAddr>) -> String {
    // the header is believed only from a loopback peer (cloudflared on this
    // machine), or with no peer at all (in-process callers and tests)
    let trusted = peer.is_none_or(|p| p.is_loopback());
    let ip = h
        .get("cf-connecting-ip")
        .filter(|_| trusted)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<std::net::IpAddr>().ok())
        .or(peer);
    match ip {
        Some(ip) => bucket(ip),
        None => "unknown".to_string(),
    }
}

/// The key a source is counted under: an IPv4 address, or an IPv6 /64
/// (one host usually holds a whole /64).
pub fn bucket(ip: std::net::IpAddr) -> String {
    match ip {
        std::net::IpAddr::V4(a) => a.to_string(),
        std::net::IpAddr::V6(a) => match a.to_ipv4_mapped() {
            Some(v4) => v4.to_string(),
            None => {
                let s = a.segments();
                let net = std::net::Ipv6Addr::new(s[0], s[1], s[2], s[3], 0, 0, 0, 0);
                format!("{net}/64")
            }
        },
    }
}

fn source_of_req(req: &Request) -> String {
    source_of(
        req.headers(),
        req.extensions().get::<PeerAddr>().map(|p| p.0.ip()),
    )
}

fn cookie_of(h: &HeaderMap, id: &str) -> Option<String> {
    let name = cookie_name(id);
    h.get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|c| c.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v.to_string())
}

async fn body_text(
    req: Request,
    limit: usize,
) -> Result<(axum::http::request::Parts, String), Response> {
    let (parts, body) = req.into_parts();
    let bytes = axum::body::to_bytes(body, limit)
        .await
        .map_err(|_| plain(StatusCode::PAYLOAD_TOO_LARGE, "body too large"))?;
    let s = String::from_utf8(bytes.to_vec())
        .map_err(|_| plain(StatusCode::BAD_REQUEST, "body is not UTF-8"))?;
    Ok((parts, s))
}

fn is_form(h: &HeaderMap) -> bool {
    h.get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            v.split(';').next().is_some_and(|m| {
                m.trim()
                    .eq_ignore_ascii_case("application/x-www-form-urlencoded")
            })
        })
}

// ---------------------------------------------------------------- router

/// The remote router: metadata, the authorization server and `/mcp`.
pub fn router<S>(server: FlynnServer<S>, remote: Arc<Remote>) -> axum::Router
where
    S: disc::Store + Send + 'static,
    S::Error: std::fmt::Debug,
{
    use axum::routing::{get, post};
    use rmcp::transport::streamable_http_server::{
        StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
    };
    let cfg = StreamableHttpServerConfig::default()
        .with_legacy_session_mode(false)
        .with_allowed_hosts(vec![remote.host.clone()])
        .with_allowed_origins(vec![remote.engine().issuer.clone()])
        .enforce_origin_validation();
    let svc: StreamableHttpService<FlynnServer<S>, LocalSessionManager> =
        StreamableHttpService::new(move || Ok(server.clone()), Default::default(), cfg);
    let mcp =
        axum::Router::new()
            .route_service("/mcp", svc)
            .layer(axum::middleware::from_fn_with_state(
                remote.clone(),
                mcp_guard,
            ));
    axum::Router::new()
        .route("/.well-known/oauth-protected-resource", get(resource_meta))
        .route(
            "/.well-known/oauth-protected-resource/mcp",
            get(resource_meta),
        )
        .route("/.well-known/oauth-authorization-server", get(as_meta))
        .route("/authorize", get(authorize))
        .route("/authorize/confirm", post(confirm))
        .route("/token", post(token))
        .route("/revoke", post(revoke))
        .with_state(remote.clone())
        .merge(mcp)
        .layer(axum::middleware::from_fn_with_state(remote, host_guard))
}

/// The time a client has to send a request's headers (also between
/// requests on a kept-alive connection).
pub const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(10);
/// The time a request has to get its response started.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
/// The longest a connection may live; then it is closed gracefully.
pub const CONNECTION_MAX: Duration = Duration::from_secs(10 * 60);
/// At most this many connections at once; more wait in the backlog.
pub const MAX_CONNECTIONS: usize = 256;

/// How long a caller is told to wait before sending a call again while the
/// service restarts ([`restarting`]).
pub const RESTART_RETRY_AFTER_S: u64 = 3;

/// The answer to every new request once the service is stopping: 503 with
/// `Retry-After` and a JSON-RPC error whose data says `{retry: true, why}`,
/// so the caller sees a clear retryable answer instead of the tunnel's bare
/// 502 for a closed port (FT-774). It closes the connection, so the next try
/// opens a fresh one, to the new process once it is up.
pub fn restarting() -> Response {
    let why = "FlynnOS is restarting (a new build is going in); send the same call again in a few seconds";
    let mut resp = json_resp(
        StatusCode::SERVICE_UNAVAILABLE,
        json!({
            "jsonrpc": "2.0",
            "id": null,
            "error": {
                "code": -32000,
                "message": why,
                "data": {"retry": true, "why": why, "retry_after_s": RESTART_RETRY_AFTER_S},
            },
        }),
    );
    let h = resp.headers_mut();
    h.insert(
        header::RETRY_AFTER,
        HeaderValue::from(RESTART_RETRY_AFTER_S),
    );
    h.insert(header::CONNECTION, HeaderValue::from_static("close"));
    resp
}

/// Serve `app` on `listener`: HTTP/1.1 with a header-read timeout, a
/// per-request timeout, a connection lifetime cap, a connection cap, and the
/// peer address ([`PeerAddr`]) on every request.
///
/// Stopping has two steps. Once `stop` is cancelled no new request reaches
/// `app`: the port stays open and every new request is answered with
/// [`restarting`], while requests already running finish. Once `closed` is
/// cancelled (the caller does that after draining the calls in flight) the
/// listener closes, open connections are shut down gracefully and this
/// returns. Keeping the port open while draining is what turns a restart's
/// "connection refused" (a 502 at the tunnel) into a retryable answer.
pub async fn serve(
    listener: tokio::net::TcpListener,
    app: axum::Router,
    stop: tokio_util::sync::CancellationToken,
    closed: tokio_util::sync::CancellationToken,
) -> std::io::Result<()> {
    use hyper::server::conn::http1;
    use hyper_util::rt::{TokioIo, TokioTimer};
    use tower::ServiceExt;
    let slots = Arc::new(tokio::sync::Semaphore::new(MAX_CONNECTIONS));
    let mut conns = tokio::task::JoinSet::new();
    loop {
        let permit = tokio::select! {
            _ = closed.cancelled() => break,
            p = slots.clone().acquire_owned() => p.expect("never closed"),
        };
        let (stream, peer) = tokio::select! {
            _ = closed.cancelled() => break,
            r = listener.accept() => match r {
                Ok(x) => x,
                // out of file descriptors and the like: back off, keep going
                Err(_) => {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    continue;
                }
            },
        };
        let app = app.clone();
        let stop = stop.clone();
        let closed = closed.clone();
        conns.spawn(async move {
            let _permit = permit;
            let svc = hyper::service::service_fn(
                move |mut req: hyper::Request<hyper::body::Incoming>| {
                    req.extensions_mut().insert(PeerAddr(peer));
                    let app = app.clone();
                    let stopping = stop.is_cancelled();
                    async move {
                        if stopping {
                            return Ok::<_, std::convert::Infallible>(restarting());
                        }
                        let req = req.map(Body::new);
                        let resp =
                            match tokio::time::timeout(REQUEST_TIMEOUT, app.oneshot(req)).await {
                                Ok(r) => r.unwrap_or_else(|never| match never {}),
                                Err(_) => {
                                    plain(StatusCode::REQUEST_TIMEOUT, "the request took too long")
                                }
                            };
                        Ok::<_, std::convert::Infallible>(resp)
                    }
                },
            );
            let conn = http1::Builder::new()
                .timer(TokioTimer::new())
                .header_read_timeout(HEADER_READ_TIMEOUT)
                .serve_connection(TokioIo::new(stream), svc);
            tokio::pin!(conn);
            tokio::select! {
                _ = conn.as_mut() => {}
                _ = closed.cancelled() => {
                    conn.as_mut().graceful_shutdown();
                    let _ = tokio::time::timeout(Duration::from_secs(5), conn.as_mut()).await;
                }
                _ = tokio::time::sleep(CONNECTION_MAX) => {
                    conn.as_mut().graceful_shutdown();
                    let _ = tokio::time::timeout(Duration::from_secs(5), conn.as_mut()).await;
                }
            }
        });
        // reap finished connections so the set stays small
        while conns.try_join_next().is_some() {}
    }
    // let open connections finish (each has its own 5 s cap)
    let _ = tokio::time::timeout(Duration::from_secs(6), async {
        while conns.join_next().await.is_some() {}
    })
    .await;
    Ok(())
}

/// Every route answers only for the issuer's host (DNS-rebinding guard).
async fn host_guard(State(r): State<Arc<Remote>>, req: Request, next: Next) -> Response {
    let ok = req
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|h| h.eq_ignore_ascii_case(&r.host));
    if !ok {
        return plain(StatusCode::MISDIRECTED_REQUEST, "wrong host");
    }
    next.run(req).await
}

async fn resource_meta(State(r): State<Arc<Remote>>) -> Response {
    json_resp(
        StatusCode::OK,
        json!({
            "resource": r.engine().resource,
            "authorization_servers": [r.engine().issuer],
            "scopes_supported": [flynnos_auth::scope::READ, flynnos_auth::scope::WRITE],
            "bearer_methods_supported": ["header"],
            "resource_name": "FlynnOS",
        }),
    )
}

async fn as_meta(State(r): State<Arc<Remote>>) -> Response {
    let i = &r.engine().issuer;
    json_resp(
        StatusCode::OK,
        json!({
            "issuer": i,
            "authorization_endpoint": format!("{i}/authorize"),
            "token_endpoint": format!("{i}/token"),
            "revocation_endpoint": format!("{i}/revoke"),
            "response_types_supported": ["code"],
            "grant_types_supported": ["authorization_code", "refresh_token"],
            "code_challenge_methods_supported": ["S256"],
            "token_endpoint_auth_methods_supported": ["none"],
            "revocation_endpoint_auth_methods_supported": ["none"],
            "scopes_supported": [flynnos_auth::scope::READ, flynnos_auth::scope::WRITE],
            "client_id_metadata_document_supported": true,
            "authorization_response_iss_parameter_supported": true,
        }),
    )
}

// ---------------------------------------------------------------- consent

async fn authorize(State(r): State<Arc<Remote>>, req: Request) -> Response {
    let source = source_of_req(&req);
    let q = parse_form(req.uri().query().unwrap_or(""));
    let get = |k: &str| one(&q, k);
    let p = match (|| -> Result<AuthorizeParams, String> {
        Ok(AuthorizeParams {
            response_type: get("response_type")?,
            client_id: get("client_id")?,
            redirect_uri: get("redirect_uri")?,
            code_challenge: get("code_challenge")?,
            code_challenge_method: get("code_challenge_method")?,
            resource: get("resource")?,
            scope: get("scope")?,
            state: get("state")?,
        })
    })() {
        Ok(p) => p,
        Err(m) => return page::error(StatusCode::BAD_REQUEST, &m),
    };
    let checked = match r.engine().check_authorize(&p) {
        Ok(c) => c,
        Err(e) => return authorize_error(&r, e, &source, p.client_id.as_deref()),
    };
    let now = r.now();
    let opened = match r.update(|st| {
        let o = r
            .engine()
            .open_consent(st, &checked, &source, now, &OsRng)?;
        let view = r.engine().consent_view(st, &o.id, &o.cookie, now);
        Ok::<_, AuthorizeError>((o, view))
    }) {
        Ok(Ok(x)) => x,
        Ok(Err(e)) => return authorize_error(&r, e, &source, p.client_id.as_deref()),
        Err(resp) => return resp,
    };
    let (o, Some(view)) = opened else {
        return page::error(StatusCode::BAD_REQUEST, "this request could not be opened");
    };
    r.noise(
        &source,
        Level::Info,
        "consent.created",
        &[
            ("client", &checked.client.client_id),
            ("display", &o.display),
            ("source", &source),
        ],
    );
    let mut resp = page::consent(&view, None, &r.zone);
    let c = format!(
        "{}={}; Path=/; Secure; HttpOnly; SameSite=Strict; Max-Age={}",
        cookie_name(&o.id),
        o.cookie,
        flynnos_auth::CONSENT_TTL_MS / 1000
    );
    if let Ok(v) = HeaderValue::from_str(&c) {
        resp.headers_mut().insert(header::SET_COOKIE, v);
    }
    resp
}

fn authorize_error(r: &Remote, e: AuthorizeError, source: &str, client: Option<&str>) -> Response {
    if let Some(resp) = r.over(|l| &mut l.authorize_fail, source) {
        return resp;
    }
    r.count(|l| &mut l.authorize_fail, source);
    let client = client
        .map(|c| c.chars().take(200).collect::<String>())
        .unwrap_or_default();
    match e {
        AuthorizeError::Page(m) => {
            r.noise(
                source,
                Level::Warn,
                "authorize.rejected",
                &[("client", &client), ("source", source), ("why", &m)],
            );
            page::error(StatusCode::BAD_REQUEST, &m)
        }
        AuthorizeError::Redirect { url, error, .. } => {
            r.noise(
                source,
                Level::Info,
                "authorize.rejected",
                &[("client", &client), ("source", source), ("why", error)],
            );
            redirect(&url)
        }
        AuthorizeError::SourceBlocked => {
            r.noise(source, Level::Warn, "source.blocked", &[("source", source)]);
            page::error(
                StatusCode::TOO_MANY_REQUESTS,
                "too many requests from here; the owner can clear this on ARCADE with `flynnosd grants unlock`",
            )
        }
    }
}

async fn confirm(State(r): State<Arc<Remote>>, req: Request) -> Response {
    let source = source_of_req(&req);
    let origin_ok = req
        .headers()
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|o| {
            let iss = r.engine().issuer.clone();
            o == iss || o == format!("{iss}:443")
        });
    if !origin_ok {
        return page::error(
            StatusCode::FORBIDDEN,
            "this form must be sent from its own page",
        );
    }
    if !is_form(req.headers()) {
        return page::error(StatusCode::UNSUPPORTED_MEDIA_TYPE, "expected a form");
    }
    let (parts, body) = match body_text(req, MAX_FORM_BODY).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    let f = parse_form(&body);
    let field = |k: &str| one(&f, k).ok().flatten().unwrap_or_default();
    let id = field("id");
    let cookie = cookie_of(&parts.headers, &id).unwrap_or_default();
    let decision = if field("decision") == "deny" {
        Decision::Deny
    } else {
        let scopes = ScopeSet::from_iter_checked(
            f.iter()
                .filter(|(k, _)| k == "scope")
                .map(|(_, v)| v.as_str()),
        )
        .unwrap_or_default();
        let label = match field("label") {
            l if l.is_empty() => flynnos_auth::DEFAULT_LABEL.to_string(),
            l => l,
        };
        Decision::Approve {
            pin: field("pin"),
            scopes,
            label,
        }
    };
    // the single Argon2 slot is taken before the try is counted; a Deny or
    // a request already approved on ARCADE needs no PIN check, so no slot
    let needs_pin = matches!(decision, Decision::Approve { .. })
        && !r
            .read()
            .ok()
            .and_then(|st| {
                st.consents
                    .iter()
                    .find(|c| c.id == id)
                    .map(|c| c.local_approval.is_some())
            })
            .unwrap_or(false);
    let _slot = if needs_pin {
        match r.pin_slot.try_acquire() {
            Ok(s) => Some(s),
            Err(_) => {
                return page::error(
                    StatusCode::TOO_MANY_REQUESTS,
                    "another approval is being checked; try again",
                );
            }
        }
    } else {
        None
    };
    let pin_hash = match Remote::blocking(|| r.dir.pin()) {
        Ok(p) => p,
        Err(e) => {
            r.audit(Level::Error, "store.error", &[("error", &e.to_string())]);
            return plain(
                StatusCode::SERVICE_UNAVAILABLE,
                "the grant store is unavailable",
            );
        }
    };
    let now = r.now();
    let (begun, locked_now) = match r.update(|st| {
        let was = st.pin_lock.locked;
        let b = r.engine().begin_confirm(
            st,
            pin_hash.is_some(),
            &id,
            &cookie,
            &decision,
            &source,
            now,
            &OsRng,
        );
        (b, !was && st.pin_lock.locked)
    }) {
        Ok(b) => b,
        Err(resp) => return resp,
    };
    if locked_now {
        r.audit(Level::Error, "pin.locked", &[("source", &source)]);
    } else if matches!(begun, Begin::Done(Confirmed::Locked)) {
        // the lock itself is on record; a try against it can be repeated
        r.noise(
            &source,
            Level::Warn,
            "pin.still_locked",
            &[("source", &source)],
        );
    }
    let result = match begun {
        Begin::Done(c) => c,
        Begin::VerifyPin { scopes, label } => {
            let pin = match &decision {
                Decision::Approve { pin, .. } => pin.clone(),
                Decision::Deny => String::new(),
            };
            let stored = pin_hash.clone().unwrap_or_default();
            let ok = tokio::task::spawn_blocking(move || pin::verify(&stored, &pin))
                .await
                .unwrap_or(false);
            let now = r.now();
            match r.update(|st| {
                let was = st.pin_lock.locked;
                let c = r
                    .engine()
                    .finish_confirm(st, &id, scopes, label, ok, &source, now, &OsRng);
                (c, st.pin_lock.failures, !was && st.pin_lock.locked)
            }) {
                Ok((c, failures, locked_now)) => {
                    if !ok {
                        // the count also keeps two tries in a row two lines
                        r.audit(
                            Level::Warn,
                            "pin.wrong",
                            &[("source", &source), ("failures", &failures.to_string())],
                        );
                    }
                    if locked_now {
                        r.audit(Level::Error, "pin.locked", &[("source", &source)]);
                    }
                    c
                }
                Err(resp) => return resp,
            }
        }
    };
    confirm_response(&r, result, &id, &cookie, &source)
}

fn confirm_response(r: &Remote, c: Confirmed, id: &str, cookie: &str, source: &str) -> Response {
    match c {
        Confirmed::Redirect { url, approved } => {
            if approved {
                r.audit(Level::Info, "consent.approved", &[("source", source)]);
            } else {
                r.noise(source, Level::Info, "consent.denied", &[("source", source)]);
            }
            redirect(&url)
        }
        Confirmed::Retry { message, .. } => {
            let now = r.now();
            match r
                .read()
                .map(|st| r.engine().consent_view(&st, id, cookie, now))
            {
                Ok(Some(v)) => page::consent(&v, Some(&message), &r.zone),
                Ok(None) => page::error(
                    StatusCode::BAD_REQUEST,
                    "this request has expired; start again from the app",
                ),
                Err(resp) => resp,
            }
        }
        Confirmed::Locked => page::error(
            StatusCode::FORBIDDEN,
            "the owner PIN is locked after too many wrong tries; unlock it on ARCADE with `flynnosd grants unlock`",
        ),
        Confirmed::SourceBlocked => {
            r.noise(source, Level::Warn, "source.blocked", &[("source", source)]);
            page::error(
                StatusCode::TOO_MANY_REQUESTS,
                "too many wrong PINs from here; the owner can clear this on ARCADE with `flynnosd grants unlock`",
            )
        }
        Confirmed::Gone => page::error(
            StatusCode::BAD_REQUEST,
            "this request has expired or belongs to another browser; start again from the app",
        ),
    }
}

// ---------------------------------------------------------------- token

fn oauth_error(error: &str, description: &str) -> Response {
    let status = if error == "invalid_client" {
        StatusCode::UNAUTHORIZED
    } else {
        StatusCode::BAD_REQUEST
    };
    json_resp(
        status,
        json!({"error": error, "error_description": description}),
    )
}

/// Count a failure for `source`; `Some(response)` when it is over the limit.
fn note_failure(r: &Remote, source: &str) -> Option<Response> {
    let mono = r.mono();
    let mut l = r.limits.lock().expect("limits lock");
    match l.token_fail.take(source, mono) {
        Ok(()) => None,
        Err(wait) => {
            drop(l);
            r.noise(
                source,
                Level::Warn,
                "rs.rate_limited",
                &[("source", source), ("endpoint", "token")],
            );
            let mut resp = json_resp(
                StatusCode::TOO_MANY_REQUESTS,
                json!({"error": "slow_down", "error_description": "too many failed requests"}),
            );
            if let Ok(v) = HeaderValue::from_str(&wait.to_string()) {
                resp.headers_mut().insert(header::RETRY_AFTER, v);
            }
            Some(resp)
        }
    }
}

async fn token(State(r): State<Arc<Remote>>, req: Request) -> Response {
    let source = source_of_req(&req);
    if !is_form(req.headers()) {
        return oauth_error(
            "invalid_request",
            "the body must be application/x-www-form-urlencoded",
        );
    }
    let (_, body) = match body_text(req, MAX_FORM_BODY).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    let f = parse_form(&body);
    let tr = match (|| -> Result<TokenRequest, String> {
        Ok(TokenRequest {
            grant_type: one(&f, "grant_type")?,
            code: one(&f, "code")?,
            redirect_uri: one(&f, "redirect_uri")?,
            code_verifier: one(&f, "code_verifier")?,
            client_id: one(&f, "client_id")?,
            refresh_token: one(&f, "refresh_token")?,
            resource: one(&f, "resource")?,
            scope: one(&f, "scope")?,
        })
    })() {
        Ok(t) => t,
        Err(m) => {
            return note_failure(&r, &source).unwrap_or_else(|| oauth_error("invalid_request", &m));
        }
    };
    // Claude's traffic shares Anthropic's egress addresses, so a source limit
    // must never stop a real client: a code or refresh token the store knows
    // (live, used, or retired, so reuse is still caught) is always
    // processed; only unknown ones count against the source.
    let known = tr
        .code
        .as_deref()
        .or(tr.refresh_token.as_deref())
        .map(secret::hash)
        .is_some_and(|h| {
            r.read().is_ok_and(|st| {
                st.codes.iter().any(|c| c.hash == h)
                    || st.grants.iter().any(|g| {
                        g.refresh.hash == h
                            || g.refresh.prev_hash.as_deref() == Some(h.as_str())
                            || g.refresh.retired.contains(&h)
                    })
            })
        });
    if !known && let Some(resp) = r.over(|l| &mut l.token_fail, &source) {
        return resp;
    }
    let now = r.now();
    let out = match r.update(|st| r.engine().token(st, &tr, now, &OsRng)) {
        Ok(o) => o,
        Err(resp) => return resp,
    };
    match out {
        Ok(t) => {
            let st = r.read().ok();
            let g = st
                .as_ref()
                .and_then(|s| s.grants.iter().find(|g| g.id == t.grant_id));
            let (client, label) = g.map_or((String::new(), String::new()), |g| {
                (g.client_id.clone(), g.label.clone())
            });
            if t.event == "token.issued" {
                // the alert the owner sees: pinned until acked
                let revoke = format!("flynnosd grants revoke {}", t.grant_id);
                r.audit(
                    Level::Error,
                    "grant.approved",
                    &[
                        ("grant", &t.grant_id),
                        ("client", &client),
                        ("label", &label),
                        ("scopes", &t.scope),
                        ("source", &source),
                        ("revoke_with", &revoke),
                    ],
                );
                if let Some(old) = &t.replaced {
                    r.audit(
                        Level::Warn,
                        "grant.replaced",
                        &[("grant", old), ("by", &t.grant_id)],
                    );
                }
            } else {
                r.audit(
                    Level::Info,
                    t.event,
                    &[("grant", &t.grant_id), ("source", &source)],
                );
            }
            json_resp(
                StatusCode::OK,
                json!({
                    "access_token": t.access_token,
                    "token_type": "Bearer",
                    "expires_in": t.expires_in,
                    "refresh_token": t.refresh_token,
                    "scope": t.scope,
                }),
            )
        }
        Err(e) => {
            if let Some(g) = &e.revoked_grant {
                r.audit(
                    Level::Error,
                    "refresh.reuse",
                    &[("grant", g), ("source", &source)],
                );
            } else {
                r.noise(
                    &source,
                    Level::Info,
                    "token.refused",
                    &[("error", e.error), ("source", &source)],
                );
            }
            let counted = if known {
                None
            } else {
                note_failure(&r, &source)
            };
            counted.unwrap_or_else(|| oauth_error(e.error, &e.description))
        }
    }
}

async fn revoke(State(r): State<Arc<Remote>>, req: Request) -> Response {
    let source = source_of_req(&req);
    if let Some(resp) = r.over(|l| &mut l.revoke, &source) {
        return resp;
    }
    r.count(|l| &mut l.revoke, &source);
    if !is_form(req.headers()) {
        return oauth_error(
            "invalid_request",
            "the body must be application/x-www-form-urlencoded",
        );
    }
    let (_, body) = match body_text(req, MAX_FORM_BODY).await {
        Ok(x) => x,
        Err(e) => return e,
    };
    let f = parse_form(&body);
    let Ok(Some(tok)) = one(&f, "token") else {
        return note_failure(&r, &source)
            .unwrap_or_else(|| oauth_error("invalid_request", "token is missing"));
    };
    let now = r.now();
    match r.update(|st| r.engine().revoke_token(st, &tok, now)) {
        Ok(Some(g)) => {
            r.audit(
                Level::Warn,
                "grant.revoked",
                &[("grant", &g), ("by", "client"), ("source", &source)],
            );
        }
        Ok(None) => {}
        Err(resp) => return resp,
    }
    plain(StatusCode::OK, "")
}

// ---------------------------------------------------------------- /mcp

impl Remote {
    fn unauthorized(&self, invalid: bool) -> Response {
        let mut v = format!(
            "Bearer resource_metadata=\"{}\", scope=\"{}\"",
            self.resource_metadata_url(),
            flynnos_auth::scope::READ
        );
        if invalid {
            v.push_str(", error=\"invalid_token\"");
        }
        let mut resp = plain(StatusCode::UNAUTHORIZED, "");
        if let Ok(h) = HeaderValue::from_str(&v) {
            resp.headers_mut().insert(header::WWW_AUTHENTICATE, h);
        }
        resp
    }
}

fn bearer(h: &HeaderMap) -> Option<&str> {
    let v = h.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, tok) = v.split_once(' ')?;
    scheme.eq_ignore_ascii_case("bearer").then_some(tok.trim())
}

async fn mcp_guard(State(r): State<Arc<Remote>>, req: Request, next: Next) -> Response {
    let source = source_of_req(&req);
    // who is calling
    let Some(tok) = bearer(req.headers()).map(str::to_owned) else {
        // never refused for its rate (discovery comes from shared
        // addresses), only its log lines are limited
        r.noise(
            &source,
            Level::Info,
            "rs.unauthorized",
            &[("why", "no token"), ("source", &source)],
        );
        return r.unauthorized(false);
    };
    let st = match r.read() {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    let Some(who) = r.engine().check_access(&st, &tok, r.now()) else {
        // only failures count against a source: Claude's traffic shares
        // Anthropic's egress addresses, so a valid token is never refused
        // for what others sent from the same address
        // over the limit only the log line is skipped: the answer stays 401
        // with `WWW-Authenticate`, or the client would not refresh (FT-1519)
        if r.over(|l| &mut l.mcp_fail, &source).is_none() {
            r.noise(
                &source,
                Level::Info,
                "rs.unauthorized",
                &[
                    ("why", "invalid token"),
                    ("token", secret::short(&secret::hash(&tok))),
                    ("source", &source),
                ],
            );
            r.count(|l| &mut l.mcp_fail, &source);
        }
        return r.unauthorized(true);
    };
    if who.scopes.is_empty() {
        let mut resp = plain(StatusCode::FORBIDDEN, "");
        let v = format!(
            "Bearer error=\"insufficient_scope\", scope=\"{}\", resource_metadata=\"{}\"",
            flynnos_auth::scope::READ,
            r.resource_metadata_url()
        );
        if let Ok(h) = HeaderValue::from_str(&v) {
            resp.headers_mut().insert(header::WWW_AUTHENTICATE, h);
        }
        return resp;
    }
    // per-grant rate limit
    {
        let mono = r.mono();
        let mut l = r.limits.lock().expect("limits lock");
        if let Err(wait) = l.mcp.take(&who.grant_id, mono) {
            drop(l);
            r.noise(
                &who.grant_id,
                Level::Warn,
                "rs.rate_limited",
                &[("grant", &who.grant_id), ("endpoint", "mcp")],
            );
            let mut resp = plain(StatusCode::TOO_MANY_REQUESTS, "slow down");
            if let Ok(v) = HeaderValue::from_str(&wait.to_string()) {
                resp.headers_mut().insert(header::RETRY_AFTER, v);
            }
            return resp;
        }
    }
    if req.headers().contains_key("x-flynnos-agent")
        || req.headers().contains_key("x-flynnos-session")
    {
        r.audit(
            Level::Info,
            "identity.header_ignored",
            &[("grant", &who.grant_id)],
        );
    }
    // the body: capped before parsing; JSON-RPC batches are refused
    let (mut parts, body) = req.into_parts();
    let bytes: Bytes = if parts.method == Method::POST {
        match axum::body::to_bytes(body, MAX_MCP_BODY).await {
            Ok(b) => b,
            Err(_) => return plain(StatusCode::PAYLOAD_TOO_LARGE, "body too large"),
        }
    } else {
        Bytes::new()
    };
    if bytes.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'[') {
        return plain(StatusCode::BAD_REQUEST, "JSON-RPC batches are not accepted");
    }
    // the server runs stateless (MCP 2026-07-28 has no sessions): every
    // request carries its own token, so the grant is the session
    parts.extensions.insert(RemoteIdentity {
        agent: who.agent.clone(),
        session: who.grant_id.clone(),
        scopes: who.scopes.clone(),
    });
    let req = Request::from_parts(parts, Body::from(bytes));
    next.run(req).await
}
