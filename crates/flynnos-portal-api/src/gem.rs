//! The help pages' read routes (GEM in the Portal).
//!
//! * `GET /api/v1/gem`: every help page's kind, name, one-line summary.
//! * `GET /api/v1/gem/{kind}/{name}`: one page's markdown.
//! * `GET /api/v1/gem/search?q=...`: the pages with every word of `q`, and the
//!   line where each was found.
//!
//! Same gate as every other `/api/v1` read (a signed-in person), `no-store`,
//! GET only, no query but the search's `q`. The pages are compiled into the daemon, so the data
//! comes from a [`GemSource`] the daemon supplies and nothing is read from
//! disk at request time. The client never supplies a path: `kind` and `name`
//! are only looked up in the compiled list, and anything that is not in it
//! (or is not shaped like a page name) is the same 404 `not_found`.

use crate::routes::{ApiState, admit, reply};
use axum::extract::{Request, State};
use axum::response::Response;
use http::{Method, StatusCode};
use serde_json::{Value, json};

/// Where the help pages come from. Blocking is allowed but not needed.
pub trait GemSource: Send + Sync + 'static {
    /// `{count, kinds, pages: [{kind, slug, id, summary, stub}]}`.
    fn list(&self) -> Value;
    /// One page `{kind, slug, id, summary, body, ...}`, or `None`.
    fn page(&self, kind: &str, slug: &str) -> Option<Value>;
    /// `{count, pages: [{kind, slug, rank, line?}]}`, the best match first.
    fn search(&self, q: &str) -> Value;
}

/// The longest search text, in characters.
const MAX_QUERY: usize = 100;

/// The text of `q=...`, the only parameter there may be.
fn search_text(query: Option<&str>) -> Option<String> {
    let v = query?.strip_prefix("q=")?;
    let text = crate::upload::percent_decode(v)?;
    let ok = !v.contains(['&', '=', '+'])
        && !text.trim().is_empty()
        && text.chars().count() <= MAX_QUERY
        && !text.chars().any(char::is_control);
    ok.then_some(text)
}

/// A page kind or name: letters, digits, `.`, `_`, `-`, at most 100 long.
pub(crate) fn name_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        && s != "."
        && s != ".."
}

async fn guarded(
    s: ApiState,
    req: Request,
    run: impl FnOnce(&dyn GemSource, &str) -> Response,
    prefix: &'static str,
) -> Response {
    if req.method() != Method::GET {
        return crate::routes::gated_unknown(State(s), req).await;
    }
    let access = match admit(&s, req.headers()).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    let r = match (s.gem.clone(), req.uri().query()) {
        (_, Some(q)) if !q.is_empty() => reply(
            StatusCode::BAD_REQUEST,
            json!({"error": "bad_query", "message": "this route takes no parameters"}),
        ),
        (None, _) => reply(
            StatusCode::NOT_IMPLEMENTED,
            json!({"error": "not_implemented"}),
        ),
        (Some(src), _) => {
            let rest = req.uri().path().strip_prefix(prefix).unwrap_or("");
            run(&*src, rest)
        }
    };
    crate::gate::with_cookie(r, &access)
}

fn not_found() -> Response {
    reply(StatusCode::NOT_FOUND, json!({"error": "not_found"}))
}

/// `GET /api/v1/gem`.
pub(crate) async fn list(State(s): State<ApiState>, req: Request) -> Response {
    guarded(
        s,
        req,
        |src, _| reply(StatusCode::OK, src.list()),
        "/api/v1/gem",
    )
    .await
}

/// `GET /api/v1/gem/{kind}/{name}`.
pub(crate) async fn page(State(s): State<ApiState>, req: Request) -> Response {
    guarded(
        s,
        req,
        |src, rest| {
            let found = rest
                .strip_prefix('/')
                .and_then(|r| r.split_once('/'))
                .filter(|(k, n)| name_ok(k) && name_ok(n))
                .and_then(|(k, n)| src.page(k, n));
            match found {
                Some(v) => reply(StatusCode::OK, v),
                None => not_found(),
            }
        },
        "/api/v1/gem",
    )
    .await
}

/// `GET /api/v1/gem/search?q=...`.
pub(crate) async fn search(State(s): State<ApiState>, req: Request) -> Response {
    if req.method() != Method::GET {
        return crate::routes::gated_unknown(State(s), req).await;
    }
    let access = match admit(&s, req.headers()).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    let r = match (s.gem.clone(), search_text(req.uri().query())) {
        (None, _) => reply(
            StatusCode::NOT_IMPLEMENTED,
            json!({"error": "not_implemented"}),
        ),
        (_, None) => reply(
            StatusCode::BAD_REQUEST,
            json!({"error": "bad_query", "message": "send q, the text to find, at most 100 characters"}),
        ),
        (Some(src), Some(q)) => reply(StatusCode::OK, src.search(&q)),
    };
    crate::gate::with_cookie(r, &access)
}
