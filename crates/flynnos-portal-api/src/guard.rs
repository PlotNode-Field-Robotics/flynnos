//! The page-rules half of the door: which Host names the listener answers to,
//! and which pages may write.
//!
//! * **Host guard.** Every request must carry a `Host` on the allowlist, or it
//!   is refused with 421 before routing. This is the DNS-rebinding guard: a
//!   page on another site that makes a browser reach `127.0.0.1` still sends
//!   its own site's name as `Host`. The loopback names (`localhost`,
//!   `127.0.0.1`, `[::1]`) are always allowed so the box can check itself; the
//!   Portal's public host name comes from `[portal] hosts`. Caddy's
//!   `reverse_proxy` passes the browser's `Host` through unchanged, so the
//!   public name arrives here as it is; do not set `header_up Host`.
//!   `X-Forwarded-Host` is never read (a client can send anything there).
//! * **Origin check.** A request that can change something (any method but
//!   GET, HEAD and OPTIONS) must come from the Portal's own page: its
//!   `Sec-Fetch-Site` must be `same-origin` and, when it sends `Origin`, that
//!   must be exactly `https://<an allowed host>` (port 443 only), or
//!   `http://<a loopback name>:<the listen port>` for the box itself. The
//!   whole origin is compared, port included, so another service on the same
//!   host name cannot write here. A request with neither header is refused:
//!   the command route is for the Portal page, and agents use the MCP door.
//!   The one exception is the browser extension's door (`/api/ext/v1/`):
//!   it takes only a bearer token, never a cookie, and checks that any
//!   `Origin` is a registered extension's (`ext_routes`).

use axum::extract::{Request, State};
use axum::middleware::Next;
use axum::response::Response;
use http::{HeaderMap, Method, StatusCode, header};

/// Names that always count as this machine.
const LOOPBACK: [&str; 3] = ["localhost", "127.0.0.1", "[::1]"];

/// The allowlist of Host names.
#[derive(Clone, Debug, Default)]
pub struct HostPolicy {
    /// Lowercase names with no port, no scheme.
    extra: Vec<String>,
    /// The port the daemon listens on: the only port a loopback `http`
    /// origin may name.
    listen_port: u16,
}

/// Split a `Host` value (or an origin's authority) into a lowercase name and
/// an optional port. `[::1]:8080` keeps its brackets in the name.
fn split_host(v: &str) -> Option<(String, Option<&str>)> {
    let v = v.trim();
    if v.is_empty() || v.len() > 260 || v.contains(['/', '@', ' ', '\\']) {
        return None;
    }
    let (name, port) = if let Some(rest) = v.strip_prefix('[') {
        let end = rest.find(']')?;
        let after = &rest[end + 1..];
        let port = match after {
            "" => None,
            p => Some(p.strip_prefix(':')?),
        };
        (format!("[{}]", &rest[..end]), port)
    } else {
        match v.rsplit_once(':') {
            Some((n, p)) => (n.to_string(), Some(p)),
            None => (v.to_string(), None),
        }
    };
    if let Some(p) = port
        && (p.is_empty() || p.len() > 5 || !p.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    Some((name.to_ascii_lowercase(), port))
}

impl HostPolicy {
    /// Loopback names plus `hosts` (names only; checked by the config), for a
    /// daemon listening on `listen_port`.
    pub fn new(hosts: &[String], listen_port: u16) -> HostPolicy {
        HostPolicy {
            extra: hosts.iter().map(|h| h.to_ascii_lowercase()).collect(),
            listen_port,
        }
    }

    fn name_ok(&self, name: &str) -> bool {
        LOOPBACK.contains(&name) || self.extra.iter().any(|h| h == name)
    }

    /// Is this `Host` header value an allowed name?
    pub fn host_ok(&self, host: &str) -> bool {
        split_host(host).is_some_and(|(n, _)| self.name_ok(&n))
    }

    /// Is this `Origin` header value a page on an allowed host?
    pub fn origin_ok(&self, origin: &str) -> bool {
        let Some((scheme, rest)) = origin.split_once("://") else {
            return false; // "null" and anything else
        };
        let Some((name, port)) = split_host(rest) else {
            return false;
        };
        match scheme {
            // the public name, on the default https port
            "https" => self.extra.contains(&name) && matches!(port, None | Some("443")),
            // the box itself, on the one port the daemon listens on
            "http" => {
                LOOPBACK.contains(&name.as_str())
                    && port.is_some_and(|p| p.parse::<u16>().ok() == Some(self.listen_port))
            }
            _ => false,
        }
    }

    /// May this request change something? `Err` carries the reason.
    pub fn write_ok(&self, headers: &HeaderMap) -> Result<(), &'static str> {
        let site = headers.get("sec-fetch-site").and_then(|v| v.to_str().ok());
        let origin = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok());
        match (site, origin) {
            (None, None) => Err("no_origin"),
            (Some(s), _) if s != "same-origin" => Err("cross_site"),
            (_, Some(o)) if !self.origin_ok(o) => Err("bad_origin"),
            _ => Ok(()),
        }
    }
}

fn refuse(status: StatusCode, code: &str) -> Response {
    crate::routes::reply(status, serde_json::json!({ "error": code }))
}

/// The middleware: Host first (421), then the origin check for writes (403).
pub(crate) async fn guard(
    State(p): State<std::sync::Arc<HostPolicy>>,
    req: Request,
    next: Next,
) -> Response {
    let host = req
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok());
    if !host.is_some_and(|h| p.host_ok(h)) {
        return refuse(StatusCode::MISDIRECTED_REQUEST, "wrong_host");
    }
    let safe = matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS);
    // the extension's door takes a bearer token only, which a browser never
    // sends by itself; it checks its own origin rule (ext_routes). Every path
    // under this prefix goes to an extension handler: never add a route that
    // trusts the Portal cookie under `/api/ext/v1/`, it would skip this check.
    let ext_door = req.uri().path().starts_with("/api/ext/v1/");
    // a new device's setup script has no page and no cookie: the route itself
    // refuses anything a browser sends (setup.rs)
    let setup_door = req.uri().path() == crate::setup::JOIN;
    if !safe
        && !ext_door
        && !setup_door
        && let Err(code) = p.write_ok(req.headers())
    {
        return refuse(StatusCode::FORBIDDEN, code);
    }
    next.run(req).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy() -> HostPolicy {
        HostPolicy::new(&["portal.example.invalid".to_string()], 8791)
    }

    #[test]
    fn hosts() {
        let p = policy();
        for ok in [
            "portal.example.invalid",
            "Portal.Example.Invalid:443",
            "localhost",
            "127.0.0.1:8791",
            "[::1]:8791",
        ] {
            assert!(p.host_ok(ok), "{ok}");
        }
        for bad in [
            "",
            "evil.example",
            "portal.example.invalid.evil.example",
            "evil.example/portal.example.invalid",
            "portal.example.invalid@evil.example",
            "portal.example.invalid:",
            "portal.example.invalid:80a",
            "127.0.0.2",
            "[::1",
        ] {
            assert!(!p.host_ok(bad), "{bad}");
        }
    }

    #[test]
    fn origins() {
        let p = policy();
        assert!(p.origin_ok("https://portal.example.invalid"));
        assert!(p.origin_ok("https://portal.example.invalid:443"));
        assert!(p.origin_ok("http://localhost:8791"));
        assert!(p.origin_ok("http://[::1]:8791"));
        for bad in [
            // another port on the same name is another service
            "https://portal.example.invalid:8443",
            "http://localhost:5173",
            "http://localhost",
            "https://localhost",
            "http://127.0.0.1:99999",
            "null",
            "http://portal.example.invalid",
            "https://evil.example",
            "ftp://localhost",
            "https://portal.example.invalid.evil.example",
            "",
        ] {
            assert!(!p.origin_ok(bad), "{bad}");
        }
    }

    #[test]
    fn writes_need_a_same_origin_page() {
        let p = policy();
        let h = |pairs: &[(&str, &str)]| {
            let mut m = HeaderMap::new();
            for (k, v) in pairs {
                m.insert(
                    http::HeaderName::from_bytes(k.as_bytes()).unwrap(),
                    v.parse().unwrap(),
                );
            }
            m
        };
        assert_eq!(p.write_ok(&h(&[])), Err("no_origin"));
        assert!(
            p.write_ok(&h(&[
                ("sec-fetch-site", "same-origin"),
                ("origin", "https://portal.example.invalid")
            ]))
            .is_ok()
        );
        assert!(p.write_ok(&h(&[("sec-fetch-site", "same-origin")])).is_ok());
        assert!(
            p.write_ok(&h(&[("origin", "https://portal.example.invalid")]))
                .is_ok()
        );
        assert_eq!(
            p.write_ok(&h(&[("sec-fetch-site", "cross-site")])),
            Err("cross_site")
        );
        assert_eq!(
            p.write_ok(&h(&[("sec-fetch-site", "none")])),
            Err("cross_site")
        );
        assert_eq!(
            p.write_ok(&h(&[
                ("sec-fetch-site", "same-origin"),
                ("origin", "https://evil.example")
            ])),
            Err("bad_origin")
        );
        assert_eq!(p.write_ok(&h(&[("origin", "null")])), Err("bad_origin"));
    }
}
