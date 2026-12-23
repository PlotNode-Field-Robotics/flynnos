//! The remote router (`flynnos_mcp::remote`), driven in process (no network, no Cloudflare): the
//! whole OAuth flow, the consent gate, tokens, `/mcp` with grant identity
//! and scopes, and the HTTP-side guards.

use axum::body::Body;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use disc_store_file::MemStore;
use flynnos_auth::ClientConfig;
use flynnos_auth::{AuthDir, Engine, OsRng, ScopeSet, pin, secret};
use flynnos_items::TestSchema;
use flynnos_items::store::{CounterRng, ManualClock};
use flynnos_mcp::remote::{
    AUDIT_SOURCE, AUTHORIZE_FAIL_PER_MIN, MAX_MCP_BODY, MCP_FAIL_PER_MIN, NOISE_PER_MIN,
    NOISE_SOURCE, Remote, TOKEN_FAIL_PER_MIN, bucket, cookie_name, parse_form, router, source_of,
};
use flynnos_mcp::{Config, Core, FlynnServer};
use flynnos_platform::HomeZone;
use flynnos_tron::{Plugins, Tron, TronConfig};
use serde_json::Value;
use serde_json::json;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use tower::ServiceExt;

const ISS: &str = "https://mcp.example";
const HOST: &str = "mcp.example";
const PIN: &str = "correct horse 9";
const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
const CLAUDE: &str = "https://client.example/oauth/metadata.json";
const CB: &str = "https://app.example/api/mcp/auth_callback";

struct H {
    app: axum::Router,
    remote: Arc<Remote>,
    logs: Arc<iotower::LogBus>,
    clock: Arc<AtomicI64>,
    base: std::path::PathBuf,
    kept: Arc<Kept>,
}

/// Stands in for the service's durable log: what the bus hands it to keep.
#[derive(Default)]
struct Kept(std::sync::Mutex<Vec<iotower::Entry>>);

impl iotower::Persist for Kept {
    fn persist(&self, e: &iotower::Entry) {
        self.0.lock().unwrap().push(e.clone());
    }
}

impl Drop for H {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

fn clients() -> Vec<ClientConfig> {
    vec![
        ClientConfig {
            client_id: CLAUDE.into(),
            name: "Claude".into(),
            agent: "claude".into(),
            redirect_uris: vec![CB.into()],
            scopes: ScopeSet::full_agent(),
            preselect: ScopeSet::full_agent(),
            enabled: true,
        },
        ClientConfig {
            client_id: "https://cli.example/oauth/client.json".into(),
            name: "Claude Code".into(),
            agent: "claude-code".into(),
            redirect_uris: vec![
                "http://localhost/callback".into(),
                "http://127.0.0.1/callback".into(),
            ],
            scopes: ScopeSet::full_agent(),
            preselect: ScopeSet::read_only(),
            enabled: true,
        },
    ]
}

fn h() -> H {
    h_with(false)
}

/// `scoped`: the remote door runs the scoped profile (FT-138), over a schema
/// that has the `capture` op.
fn h_with(scoped: bool) -> H {
    let mut b = [0u8; 8];
    flynnos_auth::Rng::fill(&OsRng, &mut b);
    let base = std::env::temp_dir().join(format!("flynnos-remote-{}", secret::hex(&b)));
    std::fs::create_dir_all(&base).unwrap();
    let dir = AuthDir::open(base.join("auth")).unwrap();
    let ph = pin::hash(PIN, &OsRng, pin::TEST_COST).unwrap();
    dir.set_pin(&ph, |_| ()).unwrap();
    let schema = if scoped {
        TestSchema::default().with_capture()
    } else {
        TestSchema::default()
    };
    let tron = Tron::boot(
        MemStore::new(),
        Plugins::schema_only(Arc::new(schema)),
        TronConfig::default(),
        Arc::new(ManualClock::new(10_000_000)),
        Arc::new(CounterRng::default()),
    )
    .unwrap();
    let kept = Arc::new(Kept::default());
    let logs = Arc::new(iotower::LogBus::system().with_persist(kept.clone()));
    let core = Core::new(
        Arc::new(tron),
        Config {
            read_only: false,
            human: false,
            default_actor: None,
            time_zone: HomeZone::default(),
        },
    )
    .with_logs(logs.clone())
    .with_remote_scoped(scoped);
    let clock = Arc::new(AtomicI64::new(1_000_000));
    let c2 = clock.clone();
    let remote = Arc::new(Remote::new(
        Engine::new(clients(), ISS, 365).unwrap(),
        dir,
        logs.clone(),
        Arc::new(move || c2.load(Ordering::SeqCst)),
        HomeZone::default(),
    ));
    let app = router(
        FlynnServer {
            core: Arc::new(core),
        },
        remote.clone(),
    );
    H {
        app,
        remote,
        logs,
        clock,
        base,
        kept,
    }
}

struct Resp {
    status: StatusCode,
    headers: HeaderMap,
    body: String,
}

impl Resp {
    fn header(&self, k: &str) -> String {
        self.headers
            .get(k)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string()
    }
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or(Value::Null)
    }
    /// The JSON-RPC message in a JSON or SSE answer.
    fn rpc(&self) -> Value {
        if let Ok(v) = serde_json::from_str::<Value>(&self.body) {
            return v;
        }
        self.body
            .lines()
            .filter_map(|l| l.strip_prefix("data:"))
            .filter_map(|d| serde_json::from_str::<Value>(d.trim()).ok())
            .find(|v| v.get("id").is_some())
            .unwrap_or(Value::Null)
    }
}

impl H {
    async fn send(&self, req: axum::http::Request<Body>) -> Resp {
        let r = self.app.clone().oneshot(req).await.unwrap();
        let status = r.status();
        let headers = r.headers().clone();
        let body = axum::body::to_bytes(r.into_body(), 4 << 20).await.unwrap();
        Resp {
            status,
            headers,
            body: String::from_utf8_lossy(&body).into_owned(),
        }
    }

    async fn get(&self, path: &str) -> Resp {
        self.send(
            axum::http::Request::get(path)
                .header("host", HOST)
                .body(Body::empty())
                .unwrap(),
        )
        .await
    }

    async fn form(&self, path: &str, body: &str, extra: &[(&str, &str)]) -> Resp {
        let mut b = axum::http::Request::post(path)
            .header("host", HOST)
            .header("content-type", "application/x-www-form-urlencoded");
        for (k, v) in extra {
            b = b.header(*k, *v);
        }
        self.send(b.body(Body::from(body.to_string())).unwrap())
            .await
    }

    fn authorize_path(&self, client: &str, redirect: &str) -> String {
        format!(
            "/authorize?response_type=code&client_id={}&redirect_uri={}&code_challenge={}&code_challenge_method=S256&resource={}&scope=flynnos%3Aread%20flynnos%3Awrite&state=st1",
            pct(client),
            pct(redirect),
            secret::s256(VERIFIER),
            pct(&format!("{ISS}/mcp"))
        )
    }

    /// Open the consent page: (id, cookie, page).
    async fn open(&self, client: &str, redirect: &str, source: &str) -> (String, String, Resp) {
        let r = self
            .send(
                axum::http::Request::get(self.authorize_path(client, redirect))
                    .header("host", HOST)
                    .header("cf-connecting-ip", source)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        let cookie = r
            .header("set-cookie")
            .split(';')
            .next()
            .unwrap()
            .split_once('=')
            .unwrap()
            .1
            .to_string();
        let id = r
            .body
            .split("name=\"id\" value=\"")
            .nth(1)
            .unwrap()
            .split('"')
            .next()
            .unwrap()
            .to_string();
        (id, cookie, r)
    }

    async fn confirm(&self, id: &str, cookie: &str, body: &str, source: &str) -> Resp {
        self.form(
            "/authorize/confirm",
            &format!("id={id}&{body}"),
            &[
                ("origin", ISS),
                ("cookie", &format!("{}={cookie}", cookie_name(id))),
                ("cf-connecting-ip", source),
            ],
        )
        .await
    }

    /// The whole consent and code exchange: the token answer.
    async fn connect(&self, scopes: &str, label: &str) -> Value {
        let (id, cookie, _) = self.open(CLAUDE, CB, "203.0.113.5").await;
        let r = self
            .confirm(
                &id,
                &cookie,
                &format!("decision=approve&{scopes}&label={label}&pin={}", pct(PIN)),
                "203.0.113.5",
            )
            .await;
        assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
        let loc = r.header("location");
        assert!(loc.starts_with(CB), "{loc}");
        assert!(loc.contains(&format!("iss={}", pct(ISS))), "{loc}");
        assert!(loc.contains("state=st1"), "{loc}");
        let code = loc
            .split("code=")
            .nth(1)
            .unwrap()
            .split('&')
            .next()
            .unwrap();
        let t = self
            .form(
                "/token",
                &format!(
                    "grant_type=authorization_code&code={code}&redirect_uri={}&code_verifier={VERIFIER}&client_id={}&resource={}",
                    pct(CB),
                    pct(CLAUDE),
                    pct(&format!("{ISS}/mcp"))
                ),
                &[],
            )
            .await;
        assert_eq!(t.status, StatusCode::OK, "{}", t.body);
        assert_eq!(t.header("cache-control"), "no-store");
        t.json()
    }

    async fn mcp(
        &self,
        token: &str,
        session: Option<&str>,
        msg: Value,
        extra: &[(&str, &str)],
    ) -> Resp {
        let mut b = axum::http::Request::post("/mcp")
            .header("host", HOST)
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream")
            .header("authorization", format!("Bearer {token}"));
        if let Some(s) = session.filter(|s| !s.is_empty()) {
            b = b.header("mcp-session-id", s);
        }
        for (k, v) in extra {
            b = b.header(*k, *v);
        }
        self.send(b.body(Body::from(msg.to_string())).unwrap())
            .await
    }

    /// initialize + initialized: the session id.
    async fn session(&self, token: &str) -> String {
        let r = self
            .mcp(
                token,
                None,
                json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}),
                &[],
            )
            .await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        // stateless (no Mcp-Session-Id): every request stands on its token
        let sid = r.header("mcp-session-id");
        assert!(sid.is_empty(), "{sid}");
        let n = self
            .mcp(
                token,
                Some(&sid),
                json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
                &[],
            )
            .await;
        assert!(n.status.is_success(), "{}", n.body);
        sid
    }

    async fn tool_names(&self, token: &str, sid: &str) -> Vec<String> {
        let r = self
            .mcp(
                token,
                Some(sid),
                json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
                &[],
            )
            .await;
        r.rpc()["result"]["tools"]
            .as_array()
            .unwrap_or(&vec![])
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect()
    }

    async fn call(
        &self,
        token: &str,
        sid: &str,
        name: &str,
        args: Value,
        extra: &[(&str, &str)],
    ) -> Value {
        let r = self
            .mcp(
                token,
                Some(sid),
                json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":name,"arguments":args}}),
                extra,
            )
            .await;
        r.rpc()["result"].clone()
    }

    /// `GET /authorize` for a client nobody configured, from `source`.
    async fn bad_authorize(&self, n: usize, source: &str) -> Resp {
        self.send(
            axum::http::Request::get(
                self.authorize_path(&format!("https://junk{n}.example/c.json"), CB),
            )
            .header("host", HOST)
            .header("cf-connecting-ip", source)
            .body(Body::empty())
            .unwrap(),
        )
        .await
    }

    /// The entries of exactly this log source.
    fn entries(&self, source: &str) -> Vec<iotower::Entry> {
        let t = self.logs.tail(&iotower::Filter::default(), None, 10_000);
        t.entries
            .into_iter()
            .filter(|e| e.source.as_str() == source)
            .collect()
    }

    fn log_text(&self) -> String {
        let t = self.logs.tail(&iotower::Filter::default(), None, 10_000);
        t.entries
            .iter()
            .map(|e| format!("{} {} {:?}", e.source, e.message, e.fields))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

fn pct(s: &str) -> String {
    flynnos_auth::engine::pct(s)
}

#[tokio::test]
async fn metadata_and_the_401() {
    let h = h();
    let m = h
        .get("/.well-known/oauth-protected-resource/mcp")
        .await
        .json();
    assert_eq!(m["resource"], format!("{ISS}/mcp"));
    assert_eq!(m["authorization_servers"], json!([ISS]));
    assert_eq!(
        h.get("/.well-known/oauth-protected-resource").await.json(),
        m
    );
    let a = h
        .get("/.well-known/oauth-authorization-server")
        .await
        .json();
    assert_eq!(a["issuer"], ISS);
    assert_eq!(a["token_endpoint"], format!("{ISS}/token"));
    assert_eq!(a["code_challenge_methods_supported"], json!(["S256"]));
    assert_eq!(a["token_endpoint_auth_methods_supported"], json!(["none"]));
    assert_eq!(a["client_id_metadata_document_supported"], true);
    assert_eq!(a["authorization_response_iss_parameter_supported"], true);
    assert!(a.get("registration_endpoint").is_none(), "DCR is off");
    let r = h.mcp("fos_at_nope", None, json!({}), &[]).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    let w = r.header("www-authenticate");
    assert!(
        w.contains(&format!(
            "resource_metadata=\"{ISS}/.well-known/oauth-protected-resource/mcp\""
        )),
        "{w}"
    );
    assert!(w.contains("error=\"invalid_token\""), "{w}");
    let r = h
        .send(
            axum::http::Request::post("/mcp")
                .header("host", HOST)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    assert!(!r.header("www-authenticate").contains("error="));
    // another host gets nothing
    let r = h
        .send(
            axum::http::Request::get("/.well-known/oauth-authorization-server")
                .header("host", "evil.example")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(r.status, StatusCode::MISDIRECTED_REQUEST);
}

// multi-thread, as in GRID: grant-store I/O runs in block_in_place
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_whole_flow_as_a_full_agent() {
    let h = h();
    let (_, _, page) = h.open(CLAUDE, CB, "203.0.113.5").await;
    assert!(
        page.body
            .contains("Approve only if you just clicked Connect")
    );
    assert_eq!(page.header("x-frame-options"), "DENY");
    assert!(
        !page
            .header("content-security-policy")
            .contains("form-action")
    );
    assert!(
        page.header("content-security-policy")
            .contains("frame-ancestors 'none'")
    );
    assert_eq!(page.header("referrer-policy"), "same-origin");
    assert!(
        page.header("set-cookie").contains("HttpOnly")
            && page.header("set-cookie").contains("SameSite=Strict")
    );
    let t = h
        .connect("scope=flynnos%3Aread&scope=flynnos%3Awrite", "main")
        .await;
    let at = t["access_token"].as_str().unwrap();
    assert_eq!(t["token_type"], "Bearer");
    assert_eq!(t["scope"], "flynnos:read flynnos:write");
    let sid = h.session(at).await;
    let names = h.tool_names(at, &sid).await;
    assert!(names.contains(&"apply".to_string()), "{names:?}");
    // a write, with a header that tries to be someone else: the grant wins
    let p = h
        .call(
            at,
            &sid,
            "plan",
            json!({"ops":[{"op":"create","kind":"epic","as":"$e","fields":{"title":"From afar"}}]}),
            &[],
        )
        .await;
    let plan_id = p["structuredContent"]["plan_id"].clone();
    assert!(plan_id.is_string(), "{p}");
    let a = h
        .call(
            at,
            &sid,
            "apply",
            json!({"plan_id": plan_id, "idempotency_key": "key-remote-0001"}),
            &[("x-flynnos-agent", "flynn")],
        )
        .await;
    assert_eq!(a["isError"], json!(false), "{a}");
    let hist = h
        .call(at, &sid, "history", json!({"id": "FT-1"}), &[])
        .await;
    assert!(hist.to_string().contains("remote-claude"), "{hist}");
    assert!(!hist.to_string().contains("\"flynn\""), "{hist}");
    let logs = h.log_text();
    assert!(
        logs.contains("grant.approved") && logs.contains("flynnosd grants revoke"),
        "{logs}"
    );
    assert!(logs.contains("identity.header_ignored"), "{logs}");
}

#[tokio::test]
async fn a_read_only_grant_sees_and_does_only_reads() {
    let h = h();
    let t = h.connect("scope=flynnos%3Aread", "main").await;
    let at = t["access_token"].as_str().unwrap();
    let sid = h.session(at).await;
    let names = h.tool_names(at, &sid).await;
    assert_eq!(names, ["brief", "find", "get", "history", "recall", "plan"]);
    let r = h
        .call(
            at,
            &sid,
            "apply",
            json!({"plan_id": "pl-1", "idempotency_key": "key-remote-0002"}),
            &[],
        )
        .await;
    assert_eq!(r["isError"], json!(true), "{r}");
    assert_eq!(
        r["structuredContent"]["error"]["code"], "not_permitted",
        "{r}"
    );
}

#[tokio::test]
async fn refresh_revoke_and_sessions() {
    let h = h();
    let t = h
        .connect("scope=flynnos%3Aread&scope=flynnos%3Awrite", "main")
        .await;
    let at = t["access_token"].as_str().unwrap().to_string();
    let rt = t["refresh_token"].as_str().unwrap().to_string();
    let sid = h.session(&at).await;
    // a second grant of the same app, told apart by label
    let t2 = h.connect("scope=flynnos%3Aread", "work").await;
    let at2 = t2["access_token"].as_str().unwrap().to_string();
    // refresh rotates
    let n = h
        .form(
            "/token",
            &format!(
                "grant_type=refresh_token&refresh_token={rt}&client_id={}",
                pct(CLAUDE)
            ),
            &[],
        )
        .await;
    assert_eq!(n.status, StatusCode::OK, "{}", n.body);
    let rt2 = n.json()["refresh_token"].as_str().unwrap().to_string();
    assert_ne!(rt, rt2);
    // revoking the refresh token revokes the grant: /mcp answers 401
    let r = h
        .form(
            "/revoke",
            &format!("token={rt2}&client_id={}", pct(CLAUDE)),
            &[],
        )
        .await;
    assert_eq!(r.status, StatusCode::OK);
    let r = h
        .mcp(
            &at,
            Some(&sid),
            json!({"jsonrpc":"2.0","id":9,"method":"tools/list"}),
            &[],
        )
        .await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    // unknown tokens are not an error
    assert_eq!(
        h.form("/revoke", "token=fos_rt_x", &[]).await.status,
        StatusCode::OK
    );
    // and the other grant still works
    let r = h.mcp(&at2, None, json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}), &[]).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
}

#[tokio::test]
async fn token_endpoint_rules() {
    let h = h();
    // not a form
    let r = h
        .send(
            axum::http::Request::post("/token")
                .header("host", HOST)
                .header("content-type", "application/json")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert_eq!(r.json()["error"], "invalid_request");
    // repeated parameter
    let r = h
        .form(
            "/token",
            "grant_type=refresh_token&grant_type=refresh_token",
            &[],
        )
        .await;
    assert_eq!(r.json()["error"], "invalid_request");
    // unknown client
    let r = h
        .form(
            "/token",
            "grant_type=refresh_token&refresh_token=fos_rt_x&client_id=https%3A%2F%2Fx.example%2F",
            &[],
        )
        .await;
    assert_eq!(r.json()["error"], "invalid_grant");
    // failures from one source are limited; a valid request is never counted
    let mut limited = false;
    for _ in 0..(TOKEN_FAIL_PER_MIN + 5) {
        let r = h
            .form(
                "/token",
                "grant_type=password",
                &[("cf-connecting-ip", "198.51.100.9")],
            )
            .await;
        if r.status == StatusCode::TOO_MANY_REQUESTS {
            assert!(!r.header("retry-after").is_empty());
            limited = true;
            break;
        }
    }
    assert!(limited);
    // another source is not affected
    let r = h
        .form(
            "/token",
            "grant_type=password",
            &[("cf-connecting-ip", "198.51.100.10")],
        )
        .await;
    assert_eq!(r.json()["error"], "unsupported_grant_type");
}

#[tokio::test]
async fn the_consent_gate() {
    let h = h();
    // no Origin, wrong Origin
    let (id, cookie, _) = h.open(CLAUDE, CB, "203.0.113.7").await;
    let body = format!(
        "id={id}&decision=approve&scope=flynnos%3Aread&label=main&pin={}",
        pct(PIN)
    );
    for origin in [None, Some("https://evil.example")] {
        let mut extra = vec![(
            "cookie".to_string(),
            format!("{}={cookie}", cookie_name(&id)),
        )];
        if let Some(o) = origin {
            extra.push(("origin".into(), o.into()));
        }
        let ex: Vec<(&str, &str)> = extra
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect();
        assert_eq!(
            h.form("/authorize/confirm", &body, &ex).await.status,
            StatusCode::FORBIDDEN
        );
    }
    // another browser's cookie
    let r = h
        .confirm(
            &id,
            "fos_ck_other",
            "decision=approve&scope=flynnos%3Aread",
            "203.0.113.7",
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    // wrong PIN: the page again, with the message and fewer tries
    let r = h
        .confirm(
            &id,
            &cookie,
            "decision=approve&scope=flynnos%3Aread&label=main&pin=nope",
            "203.0.113.7",
        )
        .await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(
        r.body.contains("wrong PIN") && r.body.contains("4 tries left"),
        "{}",
        r.body
    );
    // deny
    let r = h
        .confirm(&id, &cookie, "decision=deny", "203.0.113.7")
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert!(r.header("location").contains("error=access_denied"));
    // unknown client: an error page, never a redirect
    let r = h
        .get(&h.authorize_path("https://nobody.example/c", CB))
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert!(r.header("location").is_empty());
    // a bad parameter with a good client: an error redirect with iss
    let r = h
        .get(&h.authorize_path(CLAUDE, CB).replace("S256", "plain"))
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    assert!(r.header("location").contains("error=invalid_request"));
}

#[tokio::test]
async fn five_wrong_pins_lock_until_the_shell_unlocks() {
    let h = h();
    for i in 0..5 {
        let src = format!("203.0.113.{}", 20 + i);
        let (id, cookie, _) = h.open(CLAUDE, CB, &src).await;
        let r = h
            .confirm(
                &id,
                &cookie,
                "decision=approve&scope=flynnos%3Aread&label=main&pin=nope",
                &src,
            )
            .await;
        if i == 4 {
            assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.body);
            assert!(r.body.contains("grants unlock"));
        }
        h.clock
            .fetch_add(flynnos_auth::CONSENT_TTL_MS, Ordering::SeqCst);
    }
    // the right PIN is refused now
    let (id, cookie, page) = h.open(CLAUDE, CB, "203.0.113.99").await;
    assert!(page.body.contains("locked"));
    let r = h
        .confirm(
            &id,
            &cookie,
            &format!(
                "decision=approve&scope=flynnos%3Aread&label=main&pin={}",
                pct(PIN)
            ),
            "203.0.113.99",
        )
        .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    // the shell unlocks
    h.remote
        .dir
        .update(|s| h.remote.engine().unlock(s))
        .unwrap();
    let r = h
        .confirm(
            &id,
            &cookie,
            &format!(
                "decision=approve&scope=flynnos%3Aread&label=main&pin={}",
                pct(PIN)
            ),
            "203.0.113.99",
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
    assert!(h.log_text().contains("pin.locked"));
}

/// FT-1511: strangers flooding `/authorize`, each from its own address,
/// cannot push the owner's alert out of the feed or the durable log.
#[tokio::test]
async fn a_flood_of_refusals_cannot_hide_a_grant_or_a_wrong_pin() {
    let h = h();
    for i in 0..1000 {
        let r = h
            .bad_authorize(i, &format!("198.18.{}.{}", i / 250, i % 250))
            .await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST);
    }
    let (id, cookie, _) = h.open(CLAUDE, CB, "203.0.113.5").await;
    h.confirm(
        &id,
        &cookie,
        "decision=approve&scope=flynnos%3Aread&label=main&pin=nope",
        "203.0.113.5",
    )
    .await;
    h.connect("scope=flynnos%3Aread", "main").await;
    let grant = h.remote.dir.read().unwrap().grants[0].id.clone();
    let has = |v: &[iotower::Entry]| {
        v.iter().any(|e| {
            e.source.as_str() == AUDIT_SOURCE
                && e.message == "grant.approved"
                && e.fields.get("grant") == Some(&grant)
        }) && v
            .iter()
            .any(|e| e.source.as_str() == AUDIT_SOURCE && e.message == "pin.wrong")
    };
    assert!(has(&h.entries(AUDIT_SOURCE)));
    assert!(has(&h.kept.0.lock().unwrap()));
    // the flood itself is all under the other source
    assert!(!h.entries(NOISE_SOURCE).is_empty());
    assert!(
        h.entries(AUDIT_SOURCE)
            .iter()
            .all(|e| e.message != "authorize.rejected")
    );
}

/// FT-1511: one address is refused after its limit, and its log lines stop.
#[tokio::test]
async fn refused_authorize_requests_are_limited_per_source() {
    let h = h();
    let n = (NOISE_PER_MIN + AUTHORIZE_FAIL_PER_MIN) as usize * 2;
    let mut limited = 0;
    for i in 0..n {
        let r = h.bad_authorize(i, "198.51.100.30").await;
        limited += usize::from(r.status == StatusCode::TOO_MANY_REQUESTS);
    }
    assert!(limited >= n / 2, "{limited} of {n}");
    // requests with no token are answered as before, but not logged forever
    for _ in 0..n {
        let r = h
            .send(
                axum::http::Request::post("/mcp")
                    .header("host", HOST)
                    .header("cf-connecting-ip", "198.51.100.30")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    }
    let lines: u64 = h.entries(NOISE_SOURCE).iter().map(|e| e.count).sum();
    assert!(lines < n as u64, "{lines} lines for {} requests", n * 2);
    // another address, and a good request from the limited one, still work
    let r = h.bad_authorize(0, "198.51.100.31").await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    h.open(CLAUDE, CB, "198.51.100.30").await;
}

/// FT-1511: the lock is on record once; tries against a locked PIN, which
/// anyone with a consent page can repeat, are request noise.
#[tokio::test]
async fn tries_against_a_locked_pin_do_not_fill_the_record() {
    let h = h();
    let body = "decision=approve&scope=flynnos%3Aread&label=main&pin=nope";
    for i in 0..5 {
        let src = format!("203.0.113.{}", 20 + i);
        let (id, cookie, _) = h.open(CLAUDE, CB, &src).await;
        h.confirm(&id, &cookie, body, &src).await;
        h.clock
            .fetch_add(flynnos_auth::CONSENT_TTL_MS, Ordering::SeqCst);
    }
    let (id, cookie, _) = h.open(CLAUDE, CB, "203.0.113.40").await;
    for i in 0..20 {
        // two addresses in turn, so no line repeats the one before it
        let src = format!("203.0.113.{}", 40 + i % 2);
        let r = h.confirm(&id, &cookie, body, &src).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.body);
    }
    let kept = h.kept.0.lock().unwrap();
    let count = |m: &str| {
        kept.iter()
            .filter(|e| e.source.as_str() == AUDIT_SOURCE && e.message == m)
            .count()
    };
    assert_eq!((count("pin.wrong"), count("pin.locked")), (5, 1));
}

#[tokio::test]
async fn mcp_body_guards() {
    let h = h();
    let t = h.connect("scope=flynnos%3Aread", "main").await;
    let at = t["access_token"].as_str().unwrap();
    let r = h
        .mcp(
            at,
            None,
            json!([{"jsonrpc":"2.0","id":1,"method":"tools/list"}]),
            &[],
        )
        .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    let big = "x".repeat(MAX_MCP_BODY + 10);
    let r = h
        .send(
            axum::http::Request::post("/mcp")
                .header("host", HOST)
                .header("authorization", format!("Bearer {at}"))
                .header("content-type", "application/json")
                .body(Body::from(big))
                .unwrap(),
        )
        .await;
    assert_eq!(r.status, StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn the_loopback_client_flow() {
    let h = h();
    let cid = "https://cli.example/oauth/client.json";
    let cb = "http://127.0.0.1:53999/callback";
    let (id, cookie, page) = h.open(cid, cb, "direct").await;
    assert!(page.body.contains("Claude Code"));
    let r = h
        .confirm(
            &id,
            &cookie,
            &format!(
                "decision=approve&scope=flynnos%3Aread&label=main&pin={}",
                pct(PIN)
            ),
            "direct",
        )
        .await;
    let loc = r.header("location");
    assert!(loc.starts_with(cb), "{loc}");
    let code = loc
        .split("code=")
        .nth(1)
        .unwrap()
        .split('&')
        .next()
        .unwrap();
    let t = h
        .form(
            "/token",
            &format!(
                "grant_type=authorization_code&code={code}&redirect_uri={}&code_verifier={VERIFIER}&client_id={}&resource={}",
                pct(cb),
                pct(cid),
                pct(&format!("{ISS}/mcp"))
            ),
            &[],
        )
        .await;
    assert_eq!(t.status, StatusCode::OK, "{}", t.body);
}

#[tokio::test]
async fn no_secret_ever_reaches_the_logs() {
    let h = h();
    let (id, cookie, _) = h.open(CLAUDE, CB, "203.0.113.5").await;
    let _ = h
        .confirm(
            &id,
            &cookie,
            "decision=approve&scope=flynnos%3Aread&label=main&pin=wrong-pin-123",
            "203.0.113.5",
        )
        .await;
    let t = h
        .connect("scope=flynnos%3Aread&scope=flynnos%3Awrite", "main")
        .await;
    let at = t["access_token"].as_str().unwrap();
    let rt = t["refresh_token"].as_str().unwrap();
    let sid = h.session(at).await;
    let _ = h.call(at, &sid, "brief", json!({}), &[]).await;
    let n = h
        .form(
            "/token",
            &format!(
                "grant_type=refresh_token&refresh_token={rt}&client_id={}",
                pct(CLAUDE)
            ),
            &[],
        )
        .await
        .json();
    h.clock
        .fetch_add(flynnos_auth::REFRESH_GRACE_MS + 1, Ordering::SeqCst);
    let _ = h
        .form(
            "/token",
            &format!("grant_type=refresh_token&refresh_token={rt}&client_id=x"),
            &[],
        )
        .await;
    let _ = h
        .mcp("fos_at_definitelynotvalid", None, json!({}), &[])
        .await;
    let logs = h.log_text();
    for s in [
        at,
        rt,
        n["access_token"].as_str().unwrap_or("-"),
        n["refresh_token"].as_str().unwrap_or("-"),
        PIN,
        "wrong-pin-123",
        &cookie,
        VERIFIER,
        "fos_at_definitelynotvalid",
    ] {
        assert!(!logs.contains(s), "secret {s} in logs:\n{logs}");
    }
    assert!(logs.contains("refresh.reuse"), "{logs}");
}

#[test]
fn form_parsing() {
    assert_eq!(
        parse_form("a=1&b=x+y&c=%2F%3a&d&e=%zz"),
        vec![
            ("a".into(), "1".into()),
            ("b".into(), "x y".into()),
            ("c".into(), "/:".into()),
            ("d".into(), String::new()),
            ("e".into(), "%zz".into())
        ]
    );
    let mut h = HeaderMap::new();
    h.insert("cf-connecting-ip", HeaderValue::from_static("not an ip"));
    assert_eq!(source_of(&h, None), "unknown");
    let peer: std::net::IpAddr = "192.0.2.4".parse().unwrap();
    assert_eq!(
        source_of(&h, Some(peer)),
        "192.0.2.4",
        "the peer when the header is bad"
    );
    h.insert(
        "cf-connecting-ip",
        HeaderValue::from_static(" 2001:db8::1 "),
    );
    let local: std::net::IpAddr = "127.0.0.1".parse().unwrap();
    assert_eq!(
        source_of(&h, Some(local)),
        "2001:db8::/64",
        "IPv6 is counted per /64"
    );
    assert_eq!(
        source_of(&h, Some(peer)),
        "192.0.2.4",
        "the header is believed only from a loopback peer"
    );
    assert_eq!(
        bucket("2001:db8:0:1:aaaa::1".parse().unwrap()),
        "2001:db8:0:1::/64"
    );
    assert_eq!(bucket("::ffff:192.0.2.9".parse().unwrap()), "192.0.2.9");
}

#[tokio::test]
async fn a_second_consent_tab_does_not_break_the_first() {
    let h = h();
    let (id1, c1, _) = h.open(CLAUDE, CB, "203.0.113.5").await;
    let (_id2, _c2, page2) = h.open(CLAUDE, CB, "203.0.113.5").await;
    assert_ne!(
        page2.header("set-cookie").split('=').next(),
        Some(cookie_name(&id1).as_str()),
        "each request has its own cookie name"
    );
    // the browser holds both cookies; the first page still works
    let r = h
        .confirm(
            &id1,
            &c1,
            &format!(
                "decision=approve&scope=flynnos%3Aread&label=main&pin={}",
                pct(PIN)
            ),
            "203.0.113.5",
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
}

#[tokio::test]
async fn the_origin_may_carry_the_default_port() {
    let h = h();
    let (id, cookie, _) = h.open(CLAUDE, CB, "203.0.113.5").await;
    let r = h
        .form(
            "/authorize/confirm",
            &format!("id={id}&decision=deny"),
            &[
                ("origin", "https://mcp.example:443"),
                ("cookie", &format!("{}={cookie}", cookie_name(&id))),
            ],
        )
        .await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.body);
}

/// FT-1519: over the limit a bad token still gets 401 with
/// `WWW-Authenticate`, so the client refreshes; only the logging stops.
#[tokio::test]
async fn bad_tokens_at_mcp_are_limited_per_source() {
    let h = h();
    let n = MCP_FAIL_PER_MIN + 5;
    for _ in 0..n {
        let r = h
            .mcp(
                "fos_at_nope",
                None,
                json!({}),
                &[("cf-connecting-ip", "198.51.100.20")],
            )
            .await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED);
        let w = r.header("www-authenticate");
        assert!(w.contains("error=\"invalid_token\""), "{w}");
    }
    let logged = |what: &str| -> u64 {
        h.entries(NOISE_SOURCE)
            .iter()
            .filter(|e| e.message == what)
            .map(|e| e.count)
            .sum()
    };
    assert!(logged("rs.unauthorized") <= u64::from(MCP_FAIL_PER_MIN));
    assert!(logged("rs.rate_limited") >= 1);
}

#[tokio::test]
async fn others_on_a_shared_address_cannot_lock_the_owner_out() {
    // Claude's requests all come from Anthropic's shared egress addresses:
    // someone else's connector sending junk from there must not stop ours
    let h = h();
    let shared = [("cf-connecting-ip", "198.51.100.50")];
    let t = h.connect("scope=flynnos%3Aread", "main").await;
    let at = t["access_token"].as_str().unwrap();
    let rt = t["refresh_token"].as_str().unwrap();
    for i in 0..100 {
        let _ = h
            .mcp(&format!("fos_at_junk{i}"), None, json!({}), &shared)
            .await;
        let _ = h
            .form(
                "/token",
                &format!(
                    "grant_type=refresh_token&refresh_token=fos_rt_junk{i}&client_id={}",
                    pct(CLAUDE)
                ),
                &shared,
            )
            .await;
    }
    // the junk is limited by now; at /mcp it still hears 401 (FT-1519)
    let r = h.mcp("fos_at_more", None, json!({}), &shared).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    // a valid token from the same address still works on /mcp and /token
    let r = h
        .mcp(
            at,
            None,
            json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
            &shared,
        )
        .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let n = h
        .form(
            "/token",
            &format!(
                "grant_type=refresh_token&refresh_token={rt}&client_id={}",
                pct(CLAUDE)
            ),
            &shared,
        )
        .await;
    assert_eq!(n.status, StatusCode::OK, "{}", n.body);
}

// ---- the scoped profile of the remote door (FT-138, F-061.2)

/// A refusal on the scoped door: `not_on_this_door`, saying so, pointing at SSH.
fn assert_not_on_this_door(r: &Value) {
    assert_eq!(r["isError"], json!(true), "{r}");
    let e = &r["structuredContent"]["error"];
    assert_eq!(e["code"], "not_on_this_door", "{r}");
    assert!(
        e["message"].as_str().unwrap().contains("not on this door"),
        "{r}"
    );
    assert_eq!(e["legal_next"][0]["door"], "ssh", "{r}");
    assert!(
        e["message"].as_str().unwrap().contains("nothing was done"),
        "{r}"
    );
}

#[tokio::test]
async fn the_default_profile_is_full() {
    let h = h();
    let t = h
        .connect("scope=flynnos%3Aread&scope=flynnos%3Awrite", "main")
        .await;
    let at = t["access_token"].as_str().unwrap();
    let sid = h.session(at).await;
    let names = h.tool_names(at, &sid).await;
    for want in ["plan", "apply", "claim", "release", "comment", "upload"] {
        assert!(names.contains(&want.to_string()), "{want} in {names:?}");
    }
}

#[tokio::test]
async fn the_scoped_profile_lists_only_its_tools() {
    let h = h_with(true);
    let t = h
        .connect("scope=flynnos%3Aread&scope=flynnos%3Awrite", "main")
        .await;
    let at = t["access_token"].as_str().unwrap();
    let sid = h.session(at).await;
    assert_eq!(
        h.tool_names(at, &sid).await,
        ["brief", "find", "get", "history", "apply", "comment"]
    );
    // a read-only grant (bots, Grok) keeps only the reads of that list
    let t = h.connect("scope=flynnos%3Aread", "bot").await;
    let at = t["access_token"].as_str().unwrap();
    let sid = h.session(at).await;
    assert_eq!(
        h.tool_names(at, &sid).await,
        ["brief", "find", "get", "history"]
    );
}

#[tokio::test]
async fn the_scoped_profile_allows_reads_capture_and_comment() {
    let h = h_with(true);
    let t = h
        .connect("scope=flynnos%3Aread&scope=flynnos%3Awrite", "main")
        .await;
    let at = t["access_token"].as_str().unwrap();
    let sid = h.session(at).await;
    let ok = |r: &Value, what: &str| assert_eq!(r["isError"], json!(false), "{what}: {r}");
    ok(&h.call(at, &sid, "brief", json!({}), &[]).await, "brief");
    ok(
        &h.call(at, &sid, "find", json!({"queries":[{}]}), &[]).await,
        "find",
    );
    // a capture op through apply
    let a = h
        .call(
            at,
            &sid,
            "apply",
            json!({"ops":[{"op":"capture","title":"From the phone"}],"idempotency_key":"key-scoped-0001"}),
            &[],
        )
        .await;
    ok(&a, "capture");
    ok(
        &h.call(at, &sid, "get", json!({"ids":["FT-1"]}), &[]).await,
        "get",
    );
    ok(
        &h.call(at, &sid, "history", json!({"id":"FT-1"}), &[]).await,
        "history",
    );
    let c = h
        .call(
            at,
            &sid,
            "comment",
            json!({"id":"FT-1","body":"a note","idempotency_key":"key-scoped-0002"}),
            &[],
        )
        .await;
    ok(&c, "comment");
}

#[tokio::test]
async fn the_scoped_profile_refuses_the_rest_even_when_sent() {
    let h = h_with(true);
    let t = h
        .connect("scope=flynnos%3Aread&scope=flynnos%3Awrite", "main")
        .await;
    let at = t["access_token"].as_str().unwrap();
    let sid = h.session(at).await;
    let call = |name: &'static str, args: Value| {
        let (h, sid) = (&h, &sid);
        async move { h.call(at, sid, name, args, &[]).await }
    };
    // seed FT-1 through the door's own capture, and remember how it stands
    let seed = call(
        "apply",
        json!({"ops":[{"op":"capture","title":"seed"}],"idempotency_key":"key-scoped-0009"}),
    )
    .await;
    assert_eq!(seed["isError"], json!(false), "{seed}");
    let before = call("get", json!({"ids":["FT-1"],"view":"full"})).await;
    assert!(before.to_string().contains("FT-1"), "{before}");
    // tools off the list
    assert_not_on_this_door(&call("plan", json!({"ops":[{"op":"capture","title":"x"}]})).await);
    assert_not_on_this_door(
        &call(
            "claim",
            json!({"ids":["FT-1"],"idempotency_key":"key-scoped-0010"}),
        )
        .await,
    );
    assert_not_on_this_door(
        &call(
            "release",
            json!({"disposition":"done","claim":"cl-1","token":"t","idempotency_key":"key-scoped-0011"}),
        )
        .await,
    );
    assert_not_on_this_door(
        &call(
            "upload",
            json!({"files":[{"base64":"aGk=","filename":"a.txt"}],"idempotency_key":"key-scoped-0012"}),
        )
        .await,
    );
    // apply with anything but capture ops: other ops, a device op, a
    // for_each that wraps one, a plan id, and capture mixed with another op
    for (n, ops) in [
        json!([{"op":"close","id":"FT-1"}]),
        json!([{"op":"update","id":"FT-1","expected_version":"v:1","set":{"title":"y"}}]),
        json!([{"op":"device","device":"d","action":"a","args":{},"why":"w"}]),
        json!([{"op":"for_each","values":["FT-1"],"template":{"op":"close","id":"{value}"}}]),
        json!([{"op":"capture","title":"x"},{"op":"close","id":"FT-1"}]),
        // a for_each inside a for_each, with a close at the bottom
        json!([{"op":"for_each","values":["FT-1"],"template":{"op":"for_each","values":["FT-1"],"template":{"op":"close","id":"{value}"}}}]),
        // ops that is not a list
        json!({"op":"close","id":"FT-1"}),
        json!("close"),
    ]
    .into_iter()
    .enumerate()
    {
        let r = call(
            "apply",
            json!({"ops": ops, "idempotency_key": format!("key-scoped-002{n}")}),
        )
        .await;
        assert_not_on_this_door(&r);
    }
    assert_not_on_this_door(
        &call(
            "apply",
            json!({"plan_id":"pl-1","idempotency_key":"key-scoped-0030"}),
        )
        .await,
    );
    // nothing was written by any of it: FT-1 is exactly as it was (same
    // version, same fields) and no second item appeared
    let after = call("get", json!({"ids":["FT-1"],"view":"full"})).await;
    assert_eq!(before, after, "FT-1 changed");
    let f = call("find", json!({"queries":[{"state":"any"}]})).await;
    assert!(!f.to_string().contains("FT-2"), "{f}");
}

#[tokio::test]
async fn the_scoped_profile_leaves_read_only_grants_read_only() {
    let h = h_with(true);
    let t = h.connect("scope=flynnos%3Aread", "bot").await;
    let at = t["access_token"].as_str().unwrap();
    let sid = h.session(at).await;
    // a capture is on the door's list, but the grant has no write scope
    let r = h
        .call(
            at,
            &sid,
            "apply",
            json!({"ops":[{"op":"capture","title":"x"}],"idempotency_key":"key-scoped-0040"}),
            &[],
        )
        .await;
    assert_eq!(r["isError"], json!(true), "{r}");
    assert_eq!(
        r["structuredContent"]["error"]["code"], "not_permitted",
        "{r}"
    );
    assert_eq!(
        r["structuredContent"]["error"]["needs_scope"],
        "flynnos:write"
    );
    // and reads still work
    let b = h.call(at, &sid, "brief", json!({}), &[]).await;
    assert_eq!(b["isError"], json!(false), "{b}");
}

/// One raw HTTP/1.1 request to `addr`; the whole answer as text.
async fn raw_get(addr: std::net::SocketAddr) -> std::io::Result<String> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut s = tokio::net::TcpStream::connect(addr).await?;
    s.write_all(b"POST /mcp HTTP/1.1\r\nhost: mcp.example\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{}")
        .await?;
    let mut out = String::new();
    s.read_to_string(&mut out).await?;
    Ok(out)
}

/// FT-774: a restart keeps the port open while calls drain and answers new
/// requests with a retryable 503 (never a closed port, which the tunnel turns
/// into a bare 502); the port closes only once `closed` is cancelled.
#[tokio::test]
async fn a_stopping_service_answers_retry_until_closed() {
    use tokio_util::sync::CancellationToken;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = axum::Router::new().route("/mcp", axum::routing::post(|| async { "served" }));
    let (stop, closed) = (CancellationToken::new(), CancellationToken::new());
    let server = tokio::spawn(flynnos_mcp::remote::serve(
        listener,
        app,
        stop.clone(),
        closed.clone(),
    ));

    let up = raw_get(addr).await.unwrap();
    assert!(up.starts_with("HTTP/1.1 200"), "{up}");
    assert!(up.ends_with("served"), "{up}");

    stop.cancel();
    let stopping = raw_get(addr).await.unwrap();
    assert!(stopping.starts_with("HTTP/1.1 503"), "{stopping}");
    let head = stopping.to_ascii_lowercase();
    assert!(head.contains("retry-after: 3"), "{stopping}");
    assert!(head.contains("connection: close"), "{stopping}");
    let body: Value = serde_json::from_str(stopping.split("\r\n\r\n").nth(1).unwrap()).unwrap();
    assert_eq!(body["error"]["data"]["retry"], true, "{body}");
    assert!(
        body["error"]["data"]["why"]
            .as_str()
            .unwrap()
            .contains("restarting"),
        "{body}"
    );

    closed.cancel();
    server.await.unwrap().unwrap();
    assert!(
        raw_get(addr).await.is_err(),
        "the port closes after `closed`"
    );
}
