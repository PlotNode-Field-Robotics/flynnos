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
    /// 410: Cloudflare retired the model.
    Retired,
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
            CallError::Retired => "model retired by Cloudflare: set kora.explain_model".into(),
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
            CallError::Retired => f.write_str("model retired by Cloudflare"),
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

/// The text of one message `content`: a string, or a list of parts
/// (`"text"` strings or `{"type":"text","text":"..."}` objects). Parts whose
/// type names reasoning or thinking are dropped, so they never reach an
/// incident.
fn content_text(v: &serde_json::Value) -> Option<String> {
    let s = match v {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Array(parts) => {
            let mut out = String::new();
            for p in parts {
                match p {
                    serde_json::Value::String(t) => out.push_str(t),
                    serde_json::Value::Object(o) => {
                        let ty = o.get("type").and_then(|t| t.as_str()).unwrap_or("text");
                        let ty = ty.to_ascii_lowercase();
                        if ty.contains("reason") || ty.contains("think") || ty.contains("thought") {
                            continue;
                        }
                        if let Some(t) = o.get("text").and_then(|t| t.as_str()) {
                            out.push_str(t);
                        }
                    }
                    _ => {}
                }
            }
            out
        }
        _ => return None,
    };
    if s.trim().is_empty() { None } else { Some(s) }
}

/// The reply text out of a Workers AI JSON answer. Documented shapes: the
/// OpenAI-style `{"result":{"choices":[{"message":{"content":...}}]}}` that
/// gemma-4-26b-a4b-it answers (REST wraps the model output in `result`; the
/// bare model output without the wrapper is read too), and
/// `{"result":{"response":"..."}}` for older models. `content` may be a
/// string or a list of parts. Reasoning fields (`reasoning`,
/// `reasoning_content`) are never read, and think blocks inside the text are
/// stripped later by the answer check.
pub fn reply_text(body: &serde_json::Value) -> Option<String> {
    let r = body.get("result").unwrap_or(body);
    if let Some(s) = r.get("response").and_then(content_text) {
        return Some(s);
    }
    let c = r.get("choices")?.get(0)?;
    c.get("message")
        .and_then(|m| m.get("content"))
        .and_then(content_text)
        .or_else(|| c.get("text").and_then(content_text))
}

/// The request body for one call. A gemma-4 model reasons by default and the
/// thinking can use the whole token allowance, leaving no answer (a "shape"
/// failure), so thinking is turned off for it (the documented
/// `chat_template_kwargs.enable_thinking`).
pub fn request_body(prompt: &Prompt, model: &str) -> serde_json::Value {
    let mut b = serde_json::json!({
        "messages": [
            {"role": "system", "content": prompt.system},
            {"role": "user", "content": prompt.user},
        ],
        "max_tokens": 1024,
        "temperature": 0.2,
    });
    if model.contains("gemma-4") {
        b["chat_template_kwargs"] = serde_json::json!({"enable_thinking": false});
    }
    b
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
                410 => CallError::Retired,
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
            let body = serde_json::to_vec(&request_body(prompt, &self.model))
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
        // bare model output without the REST wrapper
        let bare = json!({"id": "x", "choices": [{"message": {"content": "bare"}}]});
        assert_eq!(reply_text(&bare).as_deref(), Some("bare"));
    }

    #[test]
    fn content_parts_are_joined_and_reasoning_parts_are_dropped() {
        let p = json!({"result": {"choices": [{"message": {"content": [
            {"type": "reasoning", "text": "secret thinking"},
            {"type": "text", "text": "WHAT: a. "},
            "CAUSE: b.",
            {"type": "thinking", "text": "more thinking"}
        ], "reasoning": "also thinking"}}]}});
        assert_eq!(reply_text(&p).as_deref(), Some("WHAT: a. CAUSE: b."));
        let only = json!({"result": {"choices": [{"message": {"content": [
            {"type": "reasoning", "text": "x"}
        ]}}]}});
        assert_eq!(reply_text(&only), None);
    }

    #[test]
    fn gemma_4_gets_thinking_off_and_others_do_not() {
        let p = Prompt {
            system: "s".into(),
            user: "u".into(),
        };
        let g = request_body(&p, "@cf/google/gemma-4-26b-a4b-it");
        assert_eq!(g["chat_template_kwargs"]["enable_thinking"], false);
        let o = request_body(&p, "@cf/meta/llama-3.1-8b-instruct");
        assert!(o.get("chat_template_kwargs").is_none());
    }

    #[test]
    fn a_410_is_the_retired_model_reason() {
        assert_eq!(
            CallError::Retired.class(),
            "model retired by Cloudflare: set kora.explain_model"
        );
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
