//! `GET /api/v1/github`: GitHub status as PERISCOPE saw it (Portal stage 6).
//!
//! A signed-in session gets what the daemon read from PERISCOPE's saved
//! state, the same state the MCP `brief` reads: per repository, main's colour,
//! the open pull requests, the run queue and what is building, with the age
//! of the observation. The route does no network work and holds no token: it
//! reads a [`GithubSource`] snapshot (a small file read in the daemon, so it
//! runs off the async threads). Nothing here writes, and no query parameter
//! is accepted.
//!
//! Every error string the source passes is scrubbed here ([`scrub`]) before it
//! leaves: web addresses and anything that looks like a token or credential
//! are removed, whatever the source did. Titles stay what they are, outside
//! text, and the body says so.
//!
//! The body is whatever the source builds (see the daemon's `portal_github`):
//! `{configured, reported, stale, stale_after_s, now_ms, age_s, source,
//! provenance, repos: [...], errors: [...]}`. Without a source the route
//! answers 501 after the gate, like the other reads.

use crate::routes::{ApiState, admit, reply};
use axum::extract::{Request, State};
use axum::response::Response;
use http::{Method, StatusCode};
use serde_json::{Value, json};

/// Where the GitHub view comes from. Blocking (it may read a file).
pub trait GithubSource: Send + Sync + 'static {
    /// The current answer.
    fn view(&self) -> Value;
}

/// The longest error line passed through, in characters.
const MAX_ERROR: usize = 160;

/// Words that announce a credential in the word after them.
const CREDENTIAL_LEADS: [&str; 7] = [
    "bearer",
    "token",
    "authorization",
    "authorization:",
    "password",
    "secret",
    "key",
];

/// An error string made safe to show: words that are web addresses or look
/// like credentials are removed, and the line is cut short.
pub(crate) fn scrub(text: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    let mut hide_next = false;
    for w in text.split_whitespace() {
        let lower = w.to_ascii_lowercase();
        let bare = lower.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-');
        let credential_word = ["ghp_", "gho_", "ghu_", "ghs_", "ghr_", "github_pat_", "sk-"]
            .iter()
            .any(|p| bare.starts_with(p));
        let url = lower.contains("://") || lower.contains('@') || lower.starts_with("www.");
        let assignment = ["token=", "key=", "password=", "secret="]
            .iter()
            .any(|p| lower.contains(p));
        if hide_next {
            // "Authorization: Bearer abc": the lead's own word hides the next too
            hide_next = CREDENTIAL_LEADS.contains(&bare);
            out.push("[removed]");
        } else if credential_word || url || assignment {
            out.push("[removed]");
        } else {
            if CREDENTIAL_LEADS.contains(&bare) {
                hide_next = true;
            }
            out.push(w);
        }
    }
    let line = out.join(" ");
    if line.chars().count() <= MAX_ERROR {
        return line;
    }
    let mut cut: String = line.chars().take(MAX_ERROR - 1).collect();
    cut.push('…');
    cut
}

/// Scrub every `error` string in the answer: the top-level `errors` list and
/// each repository's own `error`.
fn scrubbed(mut v: Value) -> Value {
    if let Some(list) = v.get_mut("errors").and_then(Value::as_array_mut) {
        for e in list {
            if let Some(s) = e.get("error").and_then(Value::as_str).map(scrub) {
                e["error"] = json!(s);
            }
        }
    }
    if let Some(repos) = v.get_mut("repos").and_then(Value::as_array_mut) {
        for r in repos {
            if let Some(s) = r.get("error").and_then(Value::as_str).map(scrub) {
                r["error"] = json!(s);
            }
        }
    }
    v
}

/// `GET /api/v1/github`.
pub(crate) async fn github(State(s): State<ApiState>, req: Request) -> Response {
    if req.method() != Method::GET {
        return crate::routes::gated_unknown(State(s), req).await;
    }
    // the gate first: a signed-out caller learns nothing, not even a 400
    let access = match admit(&s, req.headers()).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    let r = match (s.github.clone(), req.uri().query()) {
        (_, Some(q)) if !q.is_empty() => reply(
            StatusCode::BAD_REQUEST,
            json!({"error": "bad_query", "message": "this route takes no parameters"}),
        ),
        (None, _) => reply(
            StatusCode::NOT_IMPLEMENTED,
            json!({"error": "not_implemented"}),
        ),
        (Some(src), _) => match tokio::task::spawn_blocking(move || src.view()).await {
            Ok(v) => reply(StatusCode::OK, scrubbed(v)),
            Err(_) => reply(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({"error": "internal"}),
            ),
        },
    };
    crate::gate::with_cookie(r, &access)
}
