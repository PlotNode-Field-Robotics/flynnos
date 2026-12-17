//! `GET /api/v1/marks`: Flynn's marks on GEM pages (FT-715, F-082).
//!
//! A mark is a highlight, a note or a favourite he made on a page. The page is
//! never changed; the web app fetches the marks and draws them on top, on his
//! Mac and on his iPhone alike. All live marks come in one answer, newest
//! first (a deleted one is voided and gone from it), at most
//! [`MAX_MARKS`]; `truncated` says there were more. One optional parameter,
//! `target` (`gem:item-kind/bug`, percent-encoding allowed), keeps only the
//! marks on that page. Anything else, a repeated name or a bad value is a 400.
//!
//! Read only. Writing goes through `POST /api/v1/command` as for every other
//! write, and only Flynn's own session may (the ledger refuses an agent). The
//! data comes from a [`MarkSource`] the daemon supplies (its `portal_marks`);
//! without one the route answers 501 after the gate. A change to a mark moves
//! the ledger, so the `/events` stream's `changed` notice reaches the other
//! device, which fetches this route again; there is no event of its own.

use crate::routes::{ApiState, admit, reply};
use axum::extract::{Request, State};
use axum::response::Response;
use http::{Method, StatusCode};
use serde_json::{Value, json};

/// The most marks in one answer.
pub const MAX_MARKS: usize = 2000;
/// The longest `target` filter, in characters (the longest target a mark has).
pub const MAX_TARGET: usize = 210;

/// What the route asks for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MarkQuery {
    /// Only the marks on this target.
    pub target: Option<String>,
}

/// Where the marks come from. Blocking.
pub trait MarkSource: Send + Sync + 'static {
    /// `{count, marks: [...], truncated}`, newest first, at most [`MAX_MARKS`].
    fn list(&self, q: &MarkQuery) -> Value;
}

fn parse_query(q: Option<&str>) -> Result<MarkQuery, String> {
    let mut target = None;
    for pair in q.unwrap_or("").split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        if k != "target" {
            return Err("the only parameter is target".into());
        }
        let t = crate::upload::percent_decode(v)
            .filter(|t| !t.is_empty() && t.chars().count() <= MAX_TARGET)
            .filter(|t| !t.chars().any(char::is_control))
            .ok_or("target is a page like gem:item-kind/bug, percent-encoded if need be")?;
        if target.replace(t).is_some() {
            return Err("target is given twice".into());
        }
    }
    Ok(MarkQuery { target })
}

/// `GET /api/v1/marks`.
pub(crate) async fn list(State(s): State<ApiState>, req: Request) -> Response {
    if req.method() != Method::GET {
        return crate::routes::gated_unknown(State(s), req).await;
    }
    // the gate first: a signed-out caller learns nothing, not even a 400
    let access = match admit(&s, req.headers()).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    let r = match (s.marks.clone(), parse_query(req.uri().query())) {
        (None, _) => reply(
            StatusCode::NOT_IMPLEMENTED,
            json!({"error": "not_implemented"}),
        ),
        (_, Err(m)) => reply(
            StatusCode::BAD_REQUEST,
            json!({"error": "bad_query", "message": m}),
        ),
        (Some(src), Ok(q)) => {
            tokio::task::spawn_blocking(move || reply(StatusCode::OK, src.list(&q)))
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
