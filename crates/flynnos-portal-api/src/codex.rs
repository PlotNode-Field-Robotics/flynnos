//! The Codex landing (Codex C3, FT-1030): one read-only, session-gated route.
//!
//! * `GET /api/v1/codex`: every article as a card (title, type, area, tags,
//!   the main picture, how many photos, PDFs and other files, the claims with
//!   their marks, and whether Flynn has read this version), and how many
//!   uploaded files wait for an article. The page builds the area tree,
//!   facets and the "needs a look" strip from the cards.
//! * `GET /api/v1/codex?q=<words>`: the same, plus `search`: the Codex word
//!   search (`@codex/search`) over the same words and filters, as hit ids in
//!   rank order with a short snippet. `q` is at most [`MAX_Q_CHARS`]
//!   characters. Anything else, a repeated name or a bad value is a 400.
//!
//! Writes are not here: they go through `POST /api/v1/command`.
//!
//! The data comes from a [`CodexSource`] the daemon supplies (its
//! `portal_codex`, built from the item page's own allowlist); without one
//! the route answers 501 after the gate.

use crate::routes::{ApiState, admit, reply};
use axum::extract::{Request, State};
use axum::response::Response;
use http::{Method, StatusCode};
use serde_json::{Value, json};

/// The longest search text, in characters (the search reads the first 300).
pub const MAX_Q_CHARS: usize = 300;

/// Where the landing comes from. Blocking.
pub trait CodexSource: Send + Sync + 'static {
    /// `{count, cards: [...], waiting_files}`, plus `search` when `q` is given.
    fn landing(&self, q: Option<&str>) -> Value;
}

fn parse_query(q: Option<&str>) -> Result<Option<String>, String> {
    let mut out: Option<String> = None;
    for pair in q.unwrap_or("").split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        if k != "q" {
            return Err("the only parameter is q".into());
        }
        let t = crate::decisions::decode(v).ok_or_else(|| "q is not valid text".to_string())?;
        if t.chars().any(char::is_control) {
            return Err("q has no control characters".into());
        }
        let t = t.trim();
        if t.chars().count() > MAX_Q_CHARS {
            return Err(format!("q is at most {MAX_Q_CHARS} characters"));
        }
        if out.replace(t.to_string()).is_some() {
            return Err("q is given twice".into());
        }
    }
    // an empty q is no search
    Ok(out.filter(|t| !t.is_empty()))
}

/// `GET /api/v1/codex`.
pub(crate) async fn landing(State(s): State<ApiState>, req: Request) -> Response {
    if req.method() != Method::GET {
        return crate::routes::gated_unknown(State(s), req).await;
    }
    // the gate first: a signed-out caller learns nothing, not even a 400
    let access = match admit(&s, req.headers()).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    let Some(src) = s.codex.clone() else {
        return crate::gate::with_cookie(
            reply(
                StatusCode::NOT_IMPLEMENTED,
                json!({"error": "not_implemented"}),
            ),
            &access,
        );
    };
    let r = match parse_query(req.uri().query()) {
        Err(m) => reply(
            StatusCode::BAD_REQUEST,
            json!({"error": "bad_query", "message": m}),
        ),
        Ok(q) => {
            tokio::task::spawn_blocking(move || reply(StatusCode::OK, src.landing(q.as_deref())))
                .await
                .unwrap_or_else(|_| {
                    reply(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        json!({"error": "internal"}),
                    )
                })
        }
    };
    crate::gate::with_cookie(r, &access)
}

#[cfg(test)]
mod tests {
    use super::parse_query;

    #[test]
    fn the_query_is_q_once_or_nothing() {
        assert_eq!(parse_query(None), Ok(None));
        assert_eq!(parse_query(Some("")), Ok(None));
        assert_eq!(parse_query(Some("q=")), Ok(None));
        assert_eq!(parse_query(Some("q=%20%20")), Ok(None));
        assert_eq!(
            parse_query(Some("q=eg4+firmware%20tag%3Asolar")),
            Ok(Some("eg4 firmware tag:solar".into()))
        );
        assert!(parse_query(Some("q=a&q=b")).is_err());
        assert!(parse_query(Some("tag=solar")).is_err());
        assert!(parse_query(Some("q=%0A")).is_err());
        assert!(parse_query(Some(&format!("q={}", "a".repeat(301)))).is_err());
        assert!(parse_query(Some("q=%FF")).is_err());
    }
}
