//! The lab pull's GitHub client: read-only GETs to `api.github.com`, the
//! same TLS setup as PERISCOPE (ureq with rustls on ring, webpki roots, no
//! proxy). The token is read from the file the config names at each pull,
//! placed in the `Authorization` header of API requests only, and never
//! logged. An artifact download answers with a redirect to GitHub's blob
//! storage; that one request goes out **without** the token (the link is
//! already signed), so the token never leaves api.github.com, and only to a
//! host on [`super::REDIRECT_HOST_SUFFIXES`].

use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;

use super::{ArtifactInfo, ArtifactSource, MAX_ARTIFACT};

pub const API: &str = "https://api.github.com";
pub const USER_AGENT: &str = concat!("flynnos-kora/", env!("CARGO_PKG_VERSION"));
/// The largest list answer read.
const MAX_LIST: u64 = 4 << 20;

/// A token, never printed.
pub struct Token(String);

impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Token(..)")
    }
}

/// Read the token file: a regular file (a link is refused), owned by the
/// user Kora runs as and closed to group and others, at most 4096 bytes, one line of visible characters.
/// The error never carries the file's content.
pub fn read_token(path: &Path) -> Result<Token, String> {
    let f = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|e| format!("the lab token file cannot be opened ({:?})", e.kind()))?;
    let meta = f
        .metadata()
        .map_err(|_| "the lab token file cannot be read".to_string())?;
    crate::files::check_private(&meta, "the lab token file")?;
    let mut buf = Vec::new();
    f.take(4097)
        .read_to_end(&mut buf)
        .map_err(|_| "the lab token file cannot be read".to_string())?;
    if buf.len() > 4096 {
        return Err("the lab token file is too long".into());
    }
    let s = String::from_utf8(buf).map_err(|_| "the lab token file is not text".to_string())?;
    let t = s.trim_end_matches(['\n', '\r']);
    if t.is_empty() || !t.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("the lab token file must hold one token on one line".into());
    }
    Ok(Token(t.to_string()))
}

/// The kind of a ureq failure, never the URL, a header or a body.
fn why(e: &ureq::Error) -> String {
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

/// GitHub, with a token read from a file at each pull.
pub struct GitHub {
    agent: ureq::Agent,
    token: Token,
}

impl GitHub {
    // rustls marks the ring provider deprecated only because it has no
    // post-quantum key exchange; classical TLS is enough here, and ring is
    // FlynnOS's provider (no aws-lc, no cmake), as in PERISCOPE.
    #[allow(deprecated)]
    pub fn new(token_file: &Path) -> Result<GitHub, String> {
        let token = read_token(token_file)?;
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(120)))
            .http_status_as_error(false)
            .max_redirects(0)
            .https_only(true)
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
        Ok(GitHub { agent, token })
    }

    fn api_get(&self, path: &str) -> Result<ureq::http::Response<ureq::Body>, String> {
        let ok = path.starts_with("/repos/")
            && path.len() <= 300
            && !path.contains("..")
            && path
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"/-_.?=&".contains(&b));
        if !ok {
            return Err("bad request path".into());
        }
        self.agent
            .get(format!("{API}{path}"))
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .header("Authorization", format!("Bearer {}", self.token.0))
            .call()
            .map_err(|e| why(&e))
    }
}

fn created_ms(s: &str) -> i64 {
    super::bundle::parse_iso(s).unwrap_or(0)
}

impl ArtifactSource for GitHub {
    fn list(&mut self, repo: &str) -> Result<Vec<ArtifactInfo>, String> {
        if !crate::config::valid_repo(repo) {
            return Err("bad repository name".into());
        }
        let mut resp = self.api_get(&format!("/repos/{repo}/actions/artifacts?per_page=100"))?;
        let status = resp.status().as_u16();
        if status != 200 {
            return Err(format!("listing artifacts: HTTP {status}"));
        }
        let body = resp
            .body_mut()
            .with_config()
            .limit(MAX_LIST)
            .read_to_string()
            .map_err(|e| why(&e))?;
        let v: Value =
            serde_json::from_str(&body).map_err(|_| "the list is not JSON".to_string())?;
        Ok(v.get("artifacts")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|a| {
                Some(ArtifactInfo {
                    id: a.get("id")?.as_u64()?,
                    name: a.get("name")?.as_str()?.chars().take(200).collect(),
                    size: a.get("size_in_bytes").and_then(Value::as_u64).unwrap_or(0),
                    expired: a.get("expired").and_then(Value::as_bool).unwrap_or(true),
                    created_ms: a
                        .get("created_at")
                        .and_then(Value::as_str)
                        .map_or(0, created_ms),
                })
            })
            .collect())
    }

    fn download(&mut self, repo: &str, id: u64) -> Result<Vec<u8>, String> {
        if !crate::config::valid_repo(repo) {
            return Err("bad repository name".into());
        }
        let resp = self.api_get(&format!("/repos/{repo}/actions/artifacts/{id}/zip"))?;
        let status = resp.status().as_u16();
        if !matches!(status, 301 | 302 | 303 | 307 | 308) {
            return Err(format!("artifact download: HTTP {status}"));
        }
        let loc = resp
            .headers()
            .get("location")
            .and_then(|v| v.to_str().ok())
            .filter(|l| l.len() < 8192)
            .ok_or("artifact download: no redirect")?
            .to_string();
        // pinned to GitHub's artifact hosts (see REDIRECT_HOST_SUFFIXES)
        if !super::redirect_allowed(&loc) {
            return Err("artifact download: redirect to a host that is not GitHub's".into());
        }
        // the signed storage link: no token on this request
        let mut r = self.agent.get(&loc).call().map_err(|e| why(&e))?;
        if r.status().as_u16() != 200 {
            return Err(format!("artifact download: HTTP {}", r.status().as_u16()));
        }
        r.body_mut()
            .with_config()
            .limit(MAX_ARTIFACT)
            .read_to_vec()
            .map_err(|e| why(&e))
    }
}
