//! A rig for the route tests: a real sign-in service over a temp auth dir, a
//! settable clock, the software authenticator, and helpers that drive the
//! whole router the way the Portal page would. Synthetic data only.

use crate::{ApiState, BuildInfo, Hub, PeerAddr, PortalAuth, router};
use axum::Router;
use axum::body::Body;
use flynnos_auth::portal_session::{LinkKind, OwnerPath, PortalConfig};
use flynnos_auth::{AuthDir, CounterRng};
use flynnos_webauthn::synth::{Assertion, Authenticator, Fmt};
use flynnos_webauthn::{RelyingParty, b64};
use http::{HeaderMap, Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use std::net::{IpAddr, Ipv4Addr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

pub(crate) const HOST: &str = "portal.example.test";
pub(crate) const ORIGIN: &str = "https://portal.example.test";
pub(crate) const T0: i64 = 1_800_000_000_000;
pub(crate) const LISTEN_PORT: u16 = 8791;
pub(crate) const COOKIE: &str = "__Host-session";
/// A made-up extension id the rig registers (32 letters a to p).
pub(crate) const EXT_ID: &str = "abcdefghijklmnopabcdefghijklmnop";

pub(crate) struct Rig {
    pub auth: Arc<PortalAuth>,
    pub clock: Arc<AtomicI64>,
    /// The monotonic clock, in milliseconds; stands still unless moved.
    pub mono: Arc<AtomicI64>,
    pub audit: Arc<Mutex<Vec<String>>>,
    pub rp: RelyingParty,
    pub hub: Arc<Hub>,
    pub dir: PathBuf,
    pub auth_dir: AuthDir,
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn tmp() -> PathBuf {
    use std::sync::atomic::AtomicU64;
    static N: AtomicU64 = AtomicU64::new(0);
    let p = std::env::temp_dir().join(format!(
        "portal-api-rig-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&p).unwrap();
    p
}

pub(crate) struct Resp {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: String,
}

impl Resp {
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|e| panic!("{e}: {}", self.body))
    }

    /// `name=value` of the session cookie this response sets, if it sets one
    /// with a value.
    pub fn cookie(&self) -> Option<String> {
        self.headers
            .get_all(http::header::SET_COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .find(|v| v.starts_with(&format!("{COOKIE}=fos_ps_")))
            .map(|v| v.split(';').next().unwrap().to_string())
    }

    pub fn set_cookie_lines(&self) -> Vec<String> {
        self.headers
            .get_all(http::header::SET_COOKIE)
            .iter()
            .map(|v| v.to_str().unwrap().to_string())
            .collect()
    }
}

pub(crate) async fn send(app: &Router, req: Request<Body>) -> Resp {
    let r = app.clone().oneshot(req).await.unwrap();
    let (p, b) = r.into_parts();
    let bytes = b.collect().await.unwrap().to_bytes();
    Resp {
        status: p.status,
        headers: p.headers,
        body: String::from_utf8_lossy(&bytes).into_owned(),
    }
}

/// Send `req` eight times at once: the single-use tests. Every wait is
/// bounded, so a stuck call fails the test and does not hang it.
pub(crate) async fn race(app: &Router, req: impl Fn() -> Request<Body>) -> Vec<Resp> {
    let calls: Vec<_> = (0..8)
        .map(|_| {
            let (app, r) = (app.clone(), req());
            tokio::spawn(async move { send(&app, r).await })
        })
        .collect();
    let mut out = Vec::new();
    for c in calls {
        let r = tokio::time::timeout(std::time::Duration::from_secs(20), c)
            .await
            .expect("no deadlock")
            .unwrap();
        out.push(r);
    }
    out
}

/// The one winner of a [`race`]; every other answer is `lost` and `error`.
pub(crate) fn one_winner(mut all: Vec<Resp>, lost: StatusCode, error: &str) -> Resp {
    let i = all
        .iter()
        .position(|r| r.status == StatusCode::OK)
        .expect("one call wins");
    let won = all.swap_remove(i);
    for r in all {
        assert_eq!(r.status, lost, "{}", r.body);
        assert_eq!(r.json()["error"], error);
    }
    won
}

/// A request as Caddy would pass it from this machine: the public Host, the
/// Portal page's own origin, the loopback peer.
pub(crate) fn rq(method: &str, path: &str) -> http::request::Builder {
    Request::builder()
        .method(method)
        .uri(path)
        .header("host", HOST)
        .header("sec-fetch-site", "same-origin")
        .header("origin", ORIGIN)
        .extension(PeerAddr(IpAddr::V4(Ipv4Addr::LOCALHOST)))
}

pub(crate) fn get(path: &str, cookie: Option<&str>) -> Request<Body> {
    let mut b = rq("GET", path);
    if let Some(c) = cookie {
        b = b.header("cookie", c);
    }
    b.body(Body::empty()).unwrap()
}

pub(crate) fn post(path: &str, body: &Value, cookie: Option<&str>) -> Request<Body> {
    let mut b = rq("POST", path).header("content-type", "application/json");
    if let Some(c) = cookie {
        b = b.header("cookie", c);
    }
    b.body(Body::from(body.to_string())).unwrap()
}

pub(crate) fn phone() -> Authenticator {
    Authenticator::ed25519(1, b"phone-credential-id-0001")
}

pub(crate) fn laptop() -> Authenticator {
    Authenticator::es256(b"laptop-credential-id-0002")
}

pub(crate) fn assertion_json(challenge_id: &str, x: &Assertion) -> Value {
    json!({
        "challenge_id": challenge_id,
        "credential_id": b64::encode(&x.credential_id),
        "authenticator_data": b64::encode(&x.authenticator_data),
        "client_data_json": b64::encode(&x.client_data_json),
        "signature": b64::encode(&x.signature),
    })
}

pub(crate) fn challenge_of(options: &Value) -> Vec<u8> {
    b64::decode(options["publicKey"]["challenge"].as_str().unwrap()).unwrap()
}

impl Rig {
    pub fn new() -> Rig {
        Rig::with_cfg(|_| {})
    }

    pub fn with_cfg(f: impl FnOnce(&mut PortalConfig)) -> Rig {
        let dir = tmp();
        let auth_dir = AuthDir::open(dir.join("auth")).unwrap();
        let rp = RelyingParty::new(HOST, ORIGIN).unwrap();
        let mut cfg = PortalConfig::new(rp.clone());
        // most tests make many calls from one address
        cfg.per_addr_burst = 1000;
        cfg.overall_burst = 1000;
        f(&mut cfg);
        let clock = Arc::new(AtomicI64::new(T0));
        let audit = Arc::new(Mutex::new(Vec::new()));
        let mono = Arc::new(AtomicI64::new(0));
        let (c2, a2, m2) = (Arc::clone(&clock), Arc::clone(&audit), Arc::clone(&mono));
        let auth = Arc::new(
            PortalAuth::new(
                auth_dir.clone(),
                cfg,
                Arc::new(CounterRng::default()),
                Arc::new(move || c2.load(Ordering::SeqCst)),
                Arc::new(move |e: &str, d: &str| a2.lock().unwrap().push(format!("{e} {d}"))),
            )
            .with_monotonic(Arc::new(move || m2.load(Ordering::SeqCst)))
            .with_extensions(vec![EXT_ID.to_string()]),
        );
        Rig {
            auth,
            clock,
            mono,
            audit,
            rp,
            hub: Arc::new(Hub::new(0)),
            dir,
            auth_dir,
        }
    }

    pub fn advance(&self, ms: i64) {
        self.clock.fetch_add(ms, Ordering::SeqCst);
    }

    pub fn state(&self) -> ApiState {
        self.state_with_hub(Arc::clone(&self.hub))
    }

    pub fn state_with_hub(&self, hub: Arc<Hub>) -> ApiState {
        ApiState::new(
            Arc::new(crate::DenyAll),
            hub,
            BuildInfo {
                server: "test-1".into(),
                web_dir: None,
            },
            CancellationToken::new(),
        )
        .with_hosts(&[HOST.to_string()], LISTEN_PORT)
        .with_auth(Arc::clone(&self.auth))
    }

    pub fn app(&self) -> Router {
        router(self.state())
    }

    pub fn audit_has(&self, needle: &str) -> bool {
        self.audit
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.contains(needle))
    }

    /// An enrol link as `sudo flynnosd owner portal-enrol-link` makes one.
    pub fn link(&self, kind: LinkKind, revoke_others: bool) -> String {
        self.auth
            .mint_link(&OwnerPath::from_local_owner_cli(), kind, revoke_others)
            .unwrap()
    }

    /// Enrol `a` with `link`; the finish response.
    pub async fn enrol(&self, app: &Router, link: &str, a: &Authenticator) -> Resp {
        let begin = send(
            app,
            post("/api/v1/auth/enrol/begin", &json!({"link": link}), None),
        )
        .await;
        assert_eq!(begin.status, StatusCode::OK, "{}", begin.body);
        let opts = begin.json();
        let r = a.register(&self.rp, &challenge_of(&opts), Fmt::None);
        send(
            app,
            post(
                "/api/v1/auth/enrol/finish",
                &json!({
                    "link": link,
                    "challenge_id": opts["challenge_id"],
                    "client_data_json": b64::encode(&r.client_data_json),
                    "attestation_object": b64::encode(&r.attestation_object),
                    "label": "test device",
                }),
                None,
            ),
        )
        .await
    }

    /// The first passkey: mint a first link, enrol, return the session cookie.
    pub async fn first_session(&self, app: &Router, a: &Authenticator) -> String {
        let link = self.link(LinkKind::First, true);
        let r = self.enrol(app, &link, a).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        r.cookie().expect("a session cookie")
    }

    pub async fn signin_begin(&self, app: &Router) -> Value {
        let b = send(app, post("/api/v1/auth/signin/begin", &json!({}), None)).await;
        assert_eq!(b.status, StatusCode::OK, "{}", b.body);
        b.json()
    }

    /// A complete sign-in; the finish response.
    pub async fn signin(&self, app: &Router, a: &mut Authenticator, old: Option<&str>) -> Resp {
        let opts = self.signin_begin(app).await;
        let x = a.assert(&self.rp, &challenge_of(&opts));
        send(
            app,
            post(
                "/api/v1/auth/signin/finish",
                &assertion_json(opts["challenge_id"].as_str().unwrap(), &x),
                old,
            ),
        )
        .await
    }

    /// The finish body of a sign-in, kept so a test can replay it.
    pub async fn signin_body(&self, app: &Router, a: &mut Authenticator) -> Value {
        let opts = self.signin_begin(app).await;
        let x = a.assert(&self.rp, &challenge_of(&opts));
        assertion_json(opts["challenge_id"].as_str().unwrap(), &x)
    }

    /// A fresh passkey check for the session: both calls, true when it passed.
    pub async fn reauth(&self, app: &Router, cookie: &str, a: &mut Authenticator) -> Resp {
        let b = send(
            app,
            post("/api/v1/auth/reauth/begin", &json!({}), Some(cookie)),
        )
        .await;
        assert_eq!(b.status, StatusCode::OK, "{}", b.body);
        let opts = b.json();
        let x = a.assert(&self.rp, &challenge_of(&opts));
        send(
            app,
            post(
                "/api/v1/auth/reauth/finish",
                &assertion_json(opts["challenge_id"].as_str().unwrap(), &x),
                Some(cookie),
            ),
        )
        .await
    }

    /// Add `new` as another passkey from a session that has a fresh check.
    pub async fn add_passkey(&self, app: &Router, cookie: &str, new: &Authenticator) -> Resp {
        let b = send(
            app,
            post("/api/v1/auth/passkeys/add/begin", &json!({}), Some(cookie)),
        )
        .await;
        if b.status != StatusCode::OK {
            return b;
        }
        let opts = b.json();
        let r = new.register(&self.rp, &challenge_of(&opts), Fmt::None);
        send(
            app,
            post(
                "/api/v1/auth/passkeys/add/finish",
                &json!({
                    "challenge_id": opts["challenge_id"],
                    "client_data_json": b64::encode(&r.client_data_json),
                    "attestation_object": b64::encode(&r.attestation_object),
                    "label": "second device",
                }),
                Some(cookie),
            ),
        )
        .await
    }
}

/// Read from a streaming body until `want` appears, or fail.
pub(crate) async fn read_until(body: &mut Body, want: &str) -> String {
    let mut got = String::new();
    let t = tokio::time::timeout(std::time::Duration::from_secs(40), async {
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
