//! The HTTPS layer: `ureq` with rustls (ring provider, webpki-roots). Everything
//! above this file talks to the [`Transport`] trait, which tests replace with a
//! fake. The token is only ever placed in the `Cookie` header here and is never
//! logged; error text carries no URL, header or body.

use crate::secret::Secret;
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct Request {
    pub method: &'static str,
    /// Absolute path on the API host, for example `/2.2/account`.
    pub path: String,
    /// JSON body for POST.
    pub body: Option<String>,
    /// Sent as `Cookie: s=<token>`.
    pub session: Option<Secret>,
}

#[derive(Clone, Debug)]
pub struct Response {
    pub status: u16,
    pub body: String,
}

pub trait Transport {
    /// Err carries a short reason with no secret in it.
    fn send(&self, req: &Request) -> Result<Response, String>;
}

pub const USER_AGENT: &str = "flynnos-eero-reader/0.1";
/// A reply bigger than this is refused (a mesh with hundreds of clients is far below).
pub const MAX_BODY: u64 = 8 * 1024 * 1024;

/// TEST ONLY: a plain `http://` base is accepted only in a build with the
/// `testbench` feature AND with `EERO_TESTBENCH_ALLOW_HTTP=1` in the
/// environment. Without the feature this is the constant `false`.
pub fn testbench_http(base: &str) -> bool {
    cfg!(feature = "testbench")
        && base.starts_with("http://")
        && std::env::var("EERO_TESTBENCH_ALLOW_HTTP").as_deref() == Ok("1")
}

pub struct Https {
    base: String,
    agent: ureq::Agent,
}

impl Https {
    // rustls marks the ring provider deprecated only because it has no
    // post-quantum key exchange; classical TLS 1.2/1.3 to eero is all we need,
    // and ring is the provider Flynn chose (no aws-lc, no cmake).
    #[allow(deprecated)]
    /// `base` must be `https://host` with no trailing slash.
    pub fn new(base: &str, timeout_s: u64) -> Result<Https, String> {
        let base = base.trim_end_matches('/');
        let plain = testbench_http(base);
        if !base.starts_with("https://") && !plain {
            return Err("the eero base URL must start with https://".into());
        }
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(timeout_s)))
            // 4xx and 5xx come back as responses: the API layer reads eero's own error text.
            .http_status_as_error(false)
            // never follow a redirect: the cookie must go to eero's host only
            .max_redirects(0)
            .https_only(!plain)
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
        Ok(Https {
            base: base.to_string(),
            agent,
        })
    }
}

/// The reason text for a ureq error: the kind only, never the URL.
fn why(e: &ureq::Error) -> String {
    use ureq::Error as E;
    match e {
        E::Timeout(_) => "timed out".into(),
        E::HostNotFound => "host not found".into(),
        E::ConnectionFailed => "connection failed".into(),
        E::Io(e) => format!("network error ({:?})", e.kind()),
        E::Tls(_) | E::Rustls(_) => "TLS error".into(),
        E::BodyExceedsLimit(_) => "reply too large".into(),
        _ => "request failed".into(),
    }
}

impl Transport for Https {
    fn send(&self, req: &Request) -> Result<Response, String> {
        if !req.path.starts_with('/') {
            return Err("bad request path".into());
        }
        let url = format!("{}{}", self.base, req.path);
        let cookie = req.session.as_ref().map(|s| format!("s={}", s.expose()));
        let mut resp = match req.method {
            "GET" => {
                let mut r = self.agent.get(&url).header("Accept", "application/json");
                if let Some(c) = &cookie {
                    r = r.header("Cookie", c);
                }
                r.call()
            }
            "POST" => {
                let mut r = self
                    .agent
                    .post(&url)
                    .header("Accept", "application/json")
                    .header("Content-Type", "application/json");
                if let Some(c) = &cookie {
                    r = r.header("Cookie", c);
                }
                r.send(req.body.clone().unwrap_or_default().as_bytes())
            }
            _ => return Err("unsupported method".into()),
        }
        .map_err(|e| why(&e))?;
        let status = resp.status().as_u16();
        let body = resp
            .body_mut()
            .with_config()
            .limit(MAX_BODY)
            .read_to_string()
            .map_err(|e| why(&e))?;
        Ok(Response { status, body })
    }
}

#[cfg(test)]
pub mod fake {
    //! A scripted transport for tests: replies by `METHOD path`.
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    #[derive(Default)]
    pub struct Fake {
        pub routes: Mutex<HashMap<String, Vec<Response>>>,
        pub seen: Mutex<Vec<Request>>,
    }

    impl Fake {
        pub fn on(&self, method: &str, path: &str, status: u16, body: &str) {
            self.routes
                .lock()
                .unwrap()
                .entry(format!("{method} {path}"))
                .or_default()
                .push(Response {
                    status,
                    body: body.to_string(),
                });
        }
        pub fn count(&self, method: &str, path: &str) -> usize {
            self.seen
                .lock()
                .unwrap()
                .iter()
                .filter(|r| r.method == method && r.path == path)
                .count()
        }
    }

    impl Transport for Fake {
        fn send(&self, req: &Request) -> Result<Response, String> {
            self.seen.lock().unwrap().push(req.clone());
            let key = format!("{} {}", req.method, req.path);
            let mut routes = self.routes.lock().unwrap();
            match routes.get_mut(&key) {
                Some(v) if v.len() > 1 => Ok(v.remove(0)),
                Some(v) if v.len() == 1 => Ok(v[0].clone()),
                _ => Err(format!("no fake route for {key}")),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_https_bases() {
        assert!(Https::new("http://x.test", 5).is_err());
        assert!(Https::new("https://x.test/", 5).is_ok());
    }

    /// The plain-http escape hatch is closed unless the test-only feature is
    /// built in AND the environment asks for it (it never is in unit tests).
    #[test]
    fn plain_http_stays_closed_by_default() {
        assert!(!testbench_http("http://127.0.0.1:1"));
        assert!(Https::new("http://127.0.0.1:1", 5).is_err());
        assert!(crate::config::Config::parse("api_base = \"http://x.test\"").is_err());
    }

    #[test]
    fn a_request_never_shows_its_token() {
        let req = Request {
            method: "GET",
            path: "/2.2/account".into(),
            body: None,
            session: Some(Secret::new("tok-SYNTHETIC")),
        };
        assert!(!format!("{req:?}").contains("SYNTHETIC"));
    }

    #[test]
    fn bad_paths_and_methods_are_refused_before_any_network() {
        let h = Https::new("https://127.0.0.1:9", 2).unwrap();
        let mut req = Request {
            method: "GET",
            path: "no-slash".into(),
            body: None,
            session: Some(Secret::new("tok-SYNTHETIC")),
        };
        assert!(h.send(&req).is_err());
        req.path = "/x".into();
        req.method = "DELETE";
        assert_eq!(h.send(&req).unwrap_err(), "unsupported method");
    }

    /// A refused local connection: the error text names no URL and no token.
    #[test]
    fn connection_errors_carry_no_secret() {
        let h = Https::new("https://127.0.0.1:9", 3).unwrap();
        let req = Request {
            method: "POST",
            path: "/2.2/login".into(),
            body: Some("{}".into()),
            session: Some(Secret::new("tok-SYNTHETIC")),
        };
        let e = h.send(&req).unwrap_err();
        assert!(!e.contains("SYNTHETIC") && !e.contains("127.0.0.1"), "{e}");
    }
}
