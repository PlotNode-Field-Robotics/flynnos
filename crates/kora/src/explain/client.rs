//! The model call: Cloudflare Workers AI over its REST API.
//!
//! The API token is read from the file the config names, at run time, and
//! only ever placed in the `Authorization` header of a request to
//! `api.cloudflare.com` (RL-51). It is never logged, printed or kept in a
//! `Debug` view. The account id is not in any file: it is found with
//! `GET /client/v4/accounts` using the token, kept in memory for the life of
//! the client (RL-49). Redirects are never followed. Error text carries the
//! kind of failure only, never the URL, a header or a body.

use super::shield::Prompt;

/// What a failed call means for the next one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallError {
    /// 401 or 403: the token is wrong, expired or lacks Workers AI.
    Auth,
    /// 429, or Workers AI's daily free allowance is used up.
    Limited,
    /// Any other HTTP status.
    Http(u16),
    /// The answer was JSON but held no reply text in a shape we read.
    Shape,
    /// Anything else (network, timeout, an unreadable answer).
    Other(String),
}

impl CallError {
    /// The reason class for the log: never text from the model or the URL.
    pub fn class(&self) -> String {
        match self {
            CallError::Auth => "http 401/403".into(),
            CallError::Limited => "http 429".into(),
            CallError::Http(c) => format!("http {c}"),
            CallError::Shape => "shape".into(),
            CallError::Other(m) if m.starts_with("network error") => "network".into(),
            CallError::Other(m) => m.clone(),
        }
    }
}

impl std::fmt::Display for CallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CallError::Auth => f.write_str("the token was refused"),
            CallError::Limited => f.write_str("rate limited"),
            CallError::Http(c) => write!(f, "HTTP {c}"),
            CallError::Shape => f.write_str("reply has no text"),
            CallError::Other(m) => f.write_str(m),
        }
    }
}

/// Something that turns a prompt into the model's raw reply.
pub trait Completer {
    fn complete(&mut self, prompt: &Prompt) -> Result<String, CallError>;
}

/// The reply text out of a Workers AI JSON answer. The API answers
/// `{"result":{"response":"..."}}` for older models and an OpenAI-style
/// `{"result":{"choices":[{"message":{"content":"..."}}]}}` for newer ones.
pub fn reply_text(body: &serde_json::Value) -> Option<String> {
    let r = body.get("result")?;
    let text = |v: &serde_json::Value| -> Option<String> {
        v.as_str()
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
    };
    if let Some(s) = r.get("response").and_then(text) {
        return Some(s);
    }
    // a reasoning model may put its thinking in `reasoning_content` or
    // `reasoning`; only `content` (or `text`) is the answer
    let c = r.get("choices")?.get(0)?;
    c.get("message")
        .and_then(|m| m.get("content"))
        .and_then(text)
        .or_else(|| c.get("text").and_then(text))
}

/// The request body for one call.
pub fn request_body(prompt: &Prompt) -> serde_json::Value {
    serde_json::json!({
        "messages": [
            {"role": "system", "content": prompt.system},
            {"role": "user", "content": prompt.user},
        ],
        "max_tokens": 1024,
        "temperature": 0.2,
    })
}

/// An account id as the API gives it: 32 hex characters. Anything else is
/// refused so it can never change the request path.
pub fn valid_account_id(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(feature = "net")]
pub use net::WorkersAi;

#[cfg(feature = "net")]
mod net {
    use std::io::Read;
    use std::path::Path;
    use std::sync::Arc;
    use std::time::Duration;

    use super::{CallError, Completer, reply_text, request_body, valid_account_id};
    use crate::explain::shield::Prompt;

    /// The only host the token is ever sent to.
    pub const API: &str = "https://api.cloudflare.com";
    pub const USER_AGENT: &str = concat!("flynnos-kora/", env!("CARGO_PKG_VERSION"));
    /// The largest answer read.
    const MAX_BODY: u64 = 256 * 1024;

    /// A Workers AI client holding its token in memory for one pass.
    pub struct WorkersAi {
        agent: ureq::Agent,
        token: String,
        base: String,
        model: String,
        account: Option<String>,
    }

    impl std::fmt::Debug for WorkersAi {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "WorkersAi({})", self.model)
        }
    }

    fn why(e: &ureq::Error) -> CallError {
        use ureq::Error as E;
        CallError::Other(match e {
            E::Timeout(_) => "timed out".into(),
            E::HostNotFound => "host not found".into(),
            E::ConnectionFailed => "connection failed".into(),
            E::Io(e) => format!("network error ({:?})", e.kind()),
            E::Tls(_) | E::Rustls(_) => "TLS error".into(),
            E::BodyExceedsLimit(_) => "reply too large".into(),
            _ => "request failed".into(),
        })
    }

    fn read_token(path: &Path) -> Result<String, String> {
        let buf =
            crate::files::read_private(path, 4096, "the explain token file").map_err(|e| {
                if e.kind() == std::io::ErrorKind::PermissionDenied {
                    e.to_string()
                } else {
                    format!("the explain token file cannot be read ({:?})", e.kind())
                }
            })?;
        let s = String::from_utf8(buf).map_err(|_| "the explain token file is not text")?;
        let t = s.trim_end_matches(['\n', '\r']);
        if t.is_empty() || !t.bytes().all(|b| b.is_ascii_graphic()) {
            return Err("the explain token file must hold one token on one line".into());
        }
        Ok(t.to_string())
    }

    impl WorkersAi {
        /// Read the token file and build the client for `api.cloudflare.com`.
        pub fn new(token_file: &Path, model: &str, timeout: Duration) -> Result<WorkersAi, String> {
            Self::build(token_file, model, timeout, API)
        }

        /// The same against another base, only for a loopback `http://` mock
        /// server in tests. Any other base is refused.
        #[doc(hidden)]
        pub fn with_test_base(
            token_file: &Path,
            model: &str,
            timeout: Duration,
            base: &str,
        ) -> Result<WorkersAi, String> {
            let ok = base.starts_with("http://127.0.0.1:") || base.starts_with("http://[::1]:");
            if !ok {
                return Err("a test base must be a loopback http address".into());
            }
            Self::build(token_file, model, timeout, base)
        }

        // rustls marks the ring provider deprecated only because it has no
        // post-quantum key exchange; classical TLS is enough here, and ring
        // is FlynnOS's provider (no aws-lc, no cmake), as in PERISCOPE.
        #[allow(deprecated)]
        fn build(
            token_file: &Path,
            model: &str,
            timeout: Duration,
            base: &str,
        ) -> Result<WorkersAi, String> {
            if !crate::config::valid_model(model) {
                return Err("bad model name".into());
            }
            let token = read_token(token_file)?;
            let agent: ureq::Agent = ureq::Agent::config_builder()
                .timeout_global(Some(timeout))
                .http_status_as_error(false)
                .max_redirects(0)
                .https_only(base == API)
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
            Ok(WorkersAi {
                agent,
                token,
                base: base.to_string(),
                model: model.to_string(),
                account: None,
            })
        }

        fn status_error(status: u16) -> CallError {
            match status {
                401 | 403 => CallError::Auth,
                429 => CallError::Limited,
                s => CallError::Http(s),
            }
        }

        fn read_json(
            mut resp: ureq::http::Response<ureq::Body>,
        ) -> Result<serde_json::Value, CallError> {
            let mut buf = Vec::new();
            resp.body_mut()
                .as_reader()
                .take(MAX_BODY + 1)
                .read_to_end(&mut buf)
                .map_err(|_| CallError::Other("reply unreadable".into()))?;
            if buf.len() as u64 > MAX_BODY {
                return Err(CallError::Other("reply too large".into()));
            }
            serde_json::from_slice(&buf).map_err(|_| CallError::Other("reply is not JSON".into()))
        }

        /// The account id, found with the token (once per client).
        fn account_id(&mut self) -> Result<String, CallError> {
            if let Some(a) = &self.account {
                return Ok(a.clone());
            }
            let resp = self
                .agent
                .get(format!("{}/client/v4/accounts", self.base))
                .header("Authorization", format!("Bearer {}", self.token))
                .call()
                .map_err(|e| why(&e))?;
            let status = resp.status().as_u16();
            if status != 200 {
                return Err(Self::status_error(status));
            }
            let v = Self::read_json(resp)?;
            let id = v
                .get("result")
                .and_then(|r| r.get(0))
                .and_then(|a| a.get("id"))
                .and_then(|i| i.as_str())
                .filter(|i| valid_account_id(i))
                .ok_or_else(|| CallError::Other("no account for this token".into()))?
                .to_string();
            self.account = Some(id.clone());
            Ok(id)
        }
    }

    impl Completer for WorkersAi {
        fn complete(&mut self, prompt: &Prompt) -> Result<String, CallError> {
            let account = self.account_id()?;
            let body = serde_json::to_vec(&request_body(prompt))
                .map_err(|_| CallError::Other("request not built".into()))?;
            let resp = self
                .agent
                .post(format!(
                    "{}/client/v4/accounts/{account}/ai/run/{}",
                    self.base, self.model
                ))
                .header("Authorization", format!("Bearer {}", self.token))
                .header("Content-Type", "application/json")
                .send(&body[..])
                .map_err(|e| why(&e))?;
            let status = resp.status().as_u16();
            if status != 200 {
                return Err(Self::status_error(status));
            }
            let v = Self::read_json(resp)?;
            reply_text(&v).ok_or(CallError::Shape)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn both_reply_shapes_are_read() {
        let a = json!({"result": {"response": "hi"}, "success": true});
        assert_eq!(reply_text(&a).as_deref(), Some("hi"));
        let b = json!({"result": {"choices": [{"message": {"content": "yo"}}]}});
        assert_eq!(reply_text(&b).as_deref(), Some("yo"));
        assert_eq!(reply_text(&json!({"result": {}})), None);
        assert_eq!(reply_text(&json!({"errors": []})), None);
        // thinking only, no answer: not a reply
        let t = json!({"result": {"choices": [{"message": {"content": null, "reasoning_content": "hm"}}]}});
        assert_eq!(reply_text(&t), None);
    }

    #[test]
    fn a_network_error_is_the_network_class() {
        let e = CallError::Other("network error (Uncategorized)".into());
        assert_eq!(e.class(), "network");
        assert_eq!(CallError::Http(500).class(), "http 500");
        assert_eq!(CallError::Shape.class(), "shape");
    }

    #[test]
    fn account_ids_are_32_hex() {
        assert!(valid_account_id("0123456789abcdef0123456789abcdef"));
        assert!(!valid_account_id("../0123456789abcdef0123456789abc"));
        assert!(!valid_account_id("abc"));
    }
}
