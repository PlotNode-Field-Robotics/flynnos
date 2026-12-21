//! The HTTPS transport: `ureq` with rustls (ring provider, webpki-roots)
//! against `https://api.github.com` only, read-only GETs. [`Authed`] picks
//! each request's token by the owner in its path (see
//! [`Tokens::for_path`]); [`Net`] places it in the `Authorization` header
//! and nowhere else; error text carries
//! the kind of failure only, never the URL, a header, the token or a body.
//! Redirects are never followed (a 3xx comes back as a status the core
//! reports), so the token never leaves the API host.

use crate::config::{Secret, TokenId, Tokens};
use crate::{Http, Resp};
use std::sync::Arc;
use std::time::Duration;

pub const API: &str = "https://api.github.com";
pub const USER_AGENT: &str = concat!("flynnos-periscope/", env!("CARGO_PKG_VERSION"));
/// A reply bigger than this is refused (100 pull requests are far below).
pub const MAX_BODY: u64 = 8 * 1024 * 1024;
/// The longest ETag kept from a reply.
pub const MAX_ETAG: usize = 256;
/// The whole request, connect to last byte.
pub const TIMEOUT_S: u64 = 30;

/// A request path the transport will send: a `/repos/…` API path of plain
/// URL characters, nothing that could change the host or smuggle a header.
pub fn path_ok(path: &str) -> bool {
    path.starts_with("/repos/")
        && path.len() <= 512
        && !path.contains("..")
        && !path.contains("//")
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/-_.?=&".contains(&b))
}

/// An ETag fit to send back or keep: visible ASCII, short.
pub fn etag_ok(e: &str) -> bool {
    !e.is_empty() && e.len() <= MAX_ETAG && e.bytes().all(|b| b.is_ascii_graphic() || b == b' ')
}

/// The headers of one GET, in order. The only place the token is exposed.
pub fn headers(token: &Secret, etag: Option<&str>) -> Vec<(&'static str, String)> {
    let mut h = vec![
        ("Accept", "application/vnd.github+json".to_string()),
        ("X-GitHub-Api-Version", "2022-11-28".to_string()),
        ("User-Agent", USER_AGENT.to_string()),
        ("Authorization", format!("Bearer {}", token.expose())),
    ];
    if let Some(e) = etag.filter(|e| etag_ok(e)) {
        h.push(("If-None-Match", e.to_string()));
    }
    h
}

/// A `Retry-After` header as whole seconds. The HTTP-date form is not read
/// (GitHub sends seconds); anything else is `None`.
pub fn retry_after_seconds(v: &str) -> Option<u64> {
    let v = v.trim();
    (!v.is_empty() && v.len() <= 10 && v.bytes().all(|b| b.is_ascii_digit()))
        .then(|| v.parse().ok())
        .flatten()
}

/// The wait a 403 or 429 asks for, as `Retry-After` seconds. GitHub's
/// primary limit answers with `X-RateLimit-Remaining: 0` and the reset time
/// (`X-RateLimit-Reset`, epoch seconds) instead of `Retry-After`: that
/// becomes the seconds until the reset (at least 1; 60 when the reset is
/// missing), so the loop treats it as a rate limit too.
pub fn rate_limit_wait(
    status: u16,
    retry_after_s: Option<u64>,
    remaining: Option<&str>,
    reset: Option<&str>,
    now_s: u64,
) -> Option<u64> {
    if !matches!(status, 403 | 429) {
        return retry_after_s;
    }
    if retry_after_s.is_some() || remaining.map(str::trim) != Some("0") {
        return retry_after_s;
    }
    Some(
        reset
            .and_then(retry_after_seconds)
            .map_or(60, |r| r.saturating_sub(now_s).max(1)),
    )
}

/// The reason text for a ureq error: the kind only, never the URL, a header
/// or a body.
pub fn why(e: &ureq::Error) -> String {
    use ureq::Error as E;
    match e {
        E::Timeout(_) => "timed out".into(),
        E::HostNotFound => "host not found".into(),
        E::ConnectionFailed => "connection failed".into(),
        E::Io(e) => format!("network error ({:?})", e.kind()),
        E::Tls(_) | E::Rustls(_) => "TLS error".into(),
        E::BodyExceedsLimit(_) => "reply too large".into(),
        E::StatusCode(s) => format!("HTTP {s}"),
        _ => "request failed".into(),
    }
}

/// What sends one GET with a given token: [`Net`] on ARCADE, a fake in
/// tests (so the token routing above it is the code that runs for real).
pub trait Transport {
    fn send(&mut self, path: &str, etag: Option<&str>, token: &Secret) -> Result<Resp, String>;
}

/// The network: one ureq agent for every token.
pub struct Net {
    agent: ureq::Agent,
}

impl std::fmt::Debug for Net {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Net(api.github.com)")
    }
}

impl Net {
    // rustls marks the ring provider deprecated only because it has no
    // post-quantum key exchange; classical TLS 1.2/1.3 is all we need, and
    // ring is the provider chosen for FlynnOS (no aws-lc, no cmake).
    #[allow(deprecated)]
    pub fn new() -> Net {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(TIMEOUT_S)))
            // 304, 401, 403, 429 come back as statuses for the loop to read
            .http_status_as_error(false)
            // never follow a redirect: the token goes to api.github.com only
            .max_redirects(0)
            .https_only(true)
            // ignore HTTP(S)_PROXY and ALL_PROXY: the token goes straight to
            // api.github.com, never through a proxy picked up from the env
            .proxy(None)
            .tls_config(
                ureq::tls::TlsConfig::builder()
                    .provider(ureq::tls::TlsProvider::Rustls)
                    .unversioned_rustls_crypto_provider(Arc::new(
                        rustls::crypto::ring::default_provider(),
                    ))
                    .build(),
            )
            .user_agent(USER_AGENT)
            .build()
            .into();
        Net { agent }
    }
}

impl Default for Net {
    fn default() -> Net {
        Net::new()
    }
}

impl Transport for Net {
    fn send(&mut self, path: &str, etag: Option<&str>, token: &Secret) -> Result<Resp, String> {
        if !path_ok(path) {
            return Err("bad request path".into());
        }
        let url = format!("{API}{path}");
        let mut req = self.agent.get(&url);
        for (k, v) in headers(token, etag) {
            req = req.header(k, v);
        }
        let mut resp = req.call().map_err(|e| why(&e))?;
        let status = resp.status().as_u16();
        let etag = resp
            .headers()
            .get("etag")
            .and_then(|v| v.to_str().ok())
            .filter(|e| etag_ok(e))
            .map(str::to_string);
        let retry_after_s = resp
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .and_then(retry_after_seconds);
        let header = |k: &str| resp.headers().get(k).and_then(|v| v.to_str().ok());
        let now_s = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let retry_after_s = rate_limit_wait(
            status,
            retry_after_s,
            header("x-ratelimit-remaining"),
            header("x-ratelimit-reset"),
            now_s,
        );
        let body = if status == 200 {
            resp.body_mut()
                .with_config()
                .limit(MAX_BODY)
                .read_to_string()
                .map_err(|e| why(&e))?
        } else {
            // a non-200 body is never read: the core needs the status only
            String::new()
        };
        Ok(Resp {
            status,
            etag,
            body,
            retry_after_s,
        })
    }
}

/// The core's [`Http`]: each request goes out with its owner's token. A
/// path that is not a plain `/repos/…` path, or whose owner has no token
/// (and there is no default), is refused before the transport sees it; the
/// error names neither the path nor a token. `Debug` names the token ids
/// only.
pub struct Authed<T: Transport> {
    tokens: Tokens,
    inner: T,
}

impl<T: Transport> std::fmt::Debug for Authed<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Authed(api.github.com, tokens: {:?})", self.tokens)
    }
}

impl<T: Transport> Authed<T> {
    pub fn new(tokens: Tokens, inner: T) -> Authed<T> {
        Authed { tokens, inner }
    }

    /// Use a new token for one owner (after its file changed, on a 401).
    pub fn set_token(&mut self, id: TokenId, token: Secret) {
        self.tokens.set(id, token);
    }

    pub fn inner(&self) -> &T {
        &self.inner
    }

    pub fn inner_mut(&mut self) -> &mut T {
        &mut self.inner
    }
}

impl<T: Transport> Http for Authed<T> {
    fn get(&mut self, path: &str, etag: Option<&str>) -> Result<Resp, String> {
        if !path_ok(path) {
            return Err("bad request path".into());
        }
        let (_, token) = self
            .tokens
            .for_path(path)
            .ok_or("no token for this repository's owner")?;
        self.inner.send(path, etag, token)
    }
}

/// The transport on ARCADE.
pub type Https = Authed<Net>;

/// The HTTPS transport holding `tokens`.
pub fn https(tokens: Tokens) -> Https {
    Authed::new(tokens, Net::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_after_reads_seconds_only() {
        assert_eq!(retry_after_seconds("120"), Some(120));
        assert_eq!(retry_after_seconds(" 7 "), Some(7));
        for bad in [
            "",
            "-1",
            "1.5",
            "Wed, 21 Oct 2026 07:28:00 GMT",
            "99999999999",
        ] {
            assert_eq!(retry_after_seconds(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_spent_primary_limit_reads_as_a_wait() {
        // Retry-After wins
        assert_eq!(
            rate_limit_wait(429, Some(30), Some("0"), Some("999"), 0),
            Some(30)
        );
        // remaining 0: until the reset, at least 1, 60 without one
        assert_eq!(
            rate_limit_wait(403, None, Some("0"), Some("1300"), 1000),
            Some(300)
        );
        assert_eq!(
            rate_limit_wait(403, None, Some("0"), Some("900"), 1000),
            Some(1)
        );
        assert_eq!(rate_limit_wait(429, None, Some("0"), None, 1000), Some(60));
        // a 403 with requests left is a permission problem, not a limit
        assert_eq!(
            rate_limit_wait(403, None, Some("12"), Some("1300"), 1000),
            None
        );
        assert_eq!(rate_limit_wait(403, None, None, None, 1000), None);
        // other statuses are left alone
        assert_eq!(
            rate_limit_wait(200, None, Some("0"), Some("1300"), 1000),
            None
        );
    }

    #[test]
    fn environment_proxies_are_ignored() {
        // ureq's default config reads the proxy from the environment; ours
        // must not, so the token never travels through one
        // SAFETY: this is the only test in the crate that touches the
        // environment, and it restores it.
        unsafe { std::env::set_var("HTTPS_PROXY", "http://proxy.invalid:3128") };
        let net = Net::new();
        unsafe { std::env::remove_var("HTTPS_PROXY") };
        assert!(net.agent.config().proxy().is_none());
    }

    #[test]
    fn the_headers_github_wants_and_one_place_for_the_token() {
        let t = Secret::new("tok-SYNTHETIC");
        let h = headers(&t, Some("\"abc\""));
        let get = |k: &str| h.iter().find(|(n, _)| *n == k).map(|(_, v)| v.as_str());
        assert_eq!(get("Accept"), Some("application/vnd.github+json"));
        assert_eq!(get("X-GitHub-Api-Version"), Some("2022-11-28"));
        assert!(get("User-Agent").unwrap().starts_with("flynnos-periscope/"));
        assert_eq!(get("Authorization"), Some("Bearer tok-SYNTHETIC"));
        assert_eq!(get("If-None-Match"), Some("\"abc\""));
        assert!(headers(&t, None).iter().all(|(k, _)| *k != "If-None-Match"));
        // a broken ETag is dropped rather than sent
        assert!(
            headers(&t, Some("a\r\nX-Evil: 1"))
                .iter()
                .all(|(k, _)| *k != "If-None-Match")
        );
    }

    #[test]
    fn error_text_never_carries_the_detail() {
        let io = std::io::Error::new(
            std::io::ErrorKind::ConnectionReset,
            "Bearer tok-SYNTHETIC https://api.github.com/repos/example/app",
        );
        for e in [
            ureq::Error::Io(io),
            ureq::Error::HostNotFound,
            ureq::Error::ConnectionFailed,
            ureq::Error::StatusCode(401),
            ureq::Error::BadUri("https://api.github.com/?tok-SYNTHETIC".into()),
        ] {
            let w = why(&e);
            assert!(
                !w.contains("SYNTHETIC") && !w.contains("github") && !w.contains("Bearer"),
                "{w}"
            );
        }
        assert_eq!(why(&ureq::Error::StatusCode(429)), "HTTP 429");
    }

    #[test]
    fn only_plain_repo_paths_are_sent() {
        let ok = crate::RepoCfg::new("example/app", "core");
        for p in ok.paths() {
            assert!(path_ok(&p), "{p}");
        }
        assert!(path_ok(&ok.sched_path()), "{}", ok.sched_path());
        for p in [
            "/user",
            "https://evil.example/repos/x",
            "/repos/../user",
            "/repos/a/b?x=1#f",
            "/repos/a/b\r\nX: 1",
            "/repos//evil.example",
            "/repos/a/b@evil",
        ] {
            assert!(!path_ok(p), "{p}");
        }
    }

    fn one_token() -> Tokens {
        let mut t = Tokens::new([
            TokenId::Owner("example-org".into()),
            TokenId::Owner("example-user".into()),
        ]);
        t.set(
            TokenId::Owner("example-org".into()),
            Secret::new("tok-SYNTHETIC"),
        );
        t
    }

    /// Refused before any network: the error names no path and no token.
    #[test]
    fn a_bad_path_is_refused_before_the_network() {
        let mut h = https(one_token());
        let e = h.get("/user", None).unwrap_err();
        assert_eq!(e, "bad request path");
        assert!(!format!("{h:?}").contains("SYNTHETIC"));
        let e = Net::new()
            .send("/user", None, &Secret::new("tok-SYNTHETIC"))
            .unwrap_err();
        assert_eq!(e, "bad request path");
    }

    /// Records which token each request carried (test tokens are synthetic).
    #[derive(Debug, Default)]
    struct Record(Vec<(String, String)>);
    impl Transport for Record {
        fn send(&mut self, path: &str, _: Option<&str>, token: &Secret) -> Result<Resp, String> {
            self.0.push((path.to_string(), token.expose().to_string()));
            Ok(Resp {
                status: 200,
                etag: None,
                body: "[]".into(),
                retry_after_s: None,
            })
        }
    }

    #[test]
    fn each_request_carries_its_owners_token() {
        let mut t = one_token();
        t.set(
            TokenId::Owner("example-user".into()),
            Secret::new("tok-SYNTHETIC-USER"),
        );
        let mut h = Authed::new(t, Record::default());
        h.get("/repos/example-org/app/releases?per_page=5", None)
            .unwrap();
        h.get("/repos/Example-User/tool/releases?per_page=5", None)
            .unwrap();
        // an owner with no token: refused before the transport, nothing named
        let e = h
            .get("/repos/example-other/x/releases?per_page=5", None)
            .unwrap_err();
        assert_eq!(e, "no token for this repository's owner");
        assert_eq!(
            h.inner().0,
            vec![
                (
                    "/repos/example-org/app/releases?per_page=5".to_string(),
                    "tok-SYNTHETIC".to_string()
                ),
                (
                    "/repos/Example-User/tool/releases?per_page=5".to_string(),
                    "tok-SYNTHETIC-USER".to_string()
                ),
            ]
        );
        // a new token for one owner leaves the other alone
        h.set_token(
            TokenId::Owner("example-user".into()),
            Secret::new("tok-SYNTHETIC-USER-2"),
        );
        h.get("/repos/example-user/tool/pulls", None).unwrap();
        h.get("/repos/example-org/app/pulls", None).unwrap();
        let sent: Vec<&str> = h.inner().0[2..].iter().map(|(_, t)| t.as_str()).collect();
        assert_eq!(sent, ["tok-SYNTHETIC-USER-2", "tok-SYNTHETIC"]);
        let d = format!("{h:?}");
        assert!(!d.contains("tok-"), "{d}");
    }
}
