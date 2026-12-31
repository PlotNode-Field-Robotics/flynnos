//! `GET /api/v1/search?q=...`: one search over what is written in the record
//! (FT-2011): titles, bodies and comments, answered in groups.
//!
//! | name    | meaning |
//! |---------|---------|
//! | `q`     | the text, at most 200 characters |
//! | `types` | only these groups, comma separated (`tickets`, `codex`, ...) |
//! | `state` | `open`, `closed` or `any` (the default) |
//!
//! Answer: `{"jump": {id, kind, title, status}|null, "groups": [{"type",
//! "count", "hits": [{"id", "kind", "title", "status", "open", "updated",
//! "where", "anchor", "snippet", "marks"}]}]}`. `snippet` is plain text,
//! never HTML; `marks` are the found words in it as `[from, to]`.
//!
//! The same gate as every other `/api/v1` read (a signed-in person), GET
//! only, `no-store`. The text searched for is never logged.

use crate::routes::{ApiState, admit, reply};
use axum::extract::{Request, State};
use axum::response::Response;
use http::{Method, StatusCode};
use serde_json::{Value, json};
use tokio::sync::Semaphore;

/// Where the answers come from. Blocking is allowed.
pub trait SearchSource: Send + Sync + 'static {
    /// `types` empty means every group; `open` None means open and closed.
    fn search(&self, q: &str, types: &[String], open: Option<bool>) -> Value;
}

/// One search runs at a time: they share one index, and each is a pass over
/// all of it. One that waits and is given up (the box typed on) never runs.
static TURN: Semaphore = Semaphore::const_new(1);

const MAX_QUERY: usize = 200;
const MAX_TYPES: usize = 12;

#[derive(Debug, PartialEq)]
struct Asked {
    q: String,
    types: Vec<String>,
    open: Option<bool>,
}

/// Only `q`, `types` and `state`, each once.
fn parse(query: Option<&str>) -> Option<Asked> {
    let (mut q, mut types, mut open) = (None, None, None);
    for pair in query?.split('&') {
        let (k, v) = pair.split_once('=')?;
        match k {
            "q" if q.is_none() && !v.contains(['=', '+']) => {
                let text = crate::upload::percent_decode(v)?;
                let ok = !text.trim().is_empty()
                    && text.chars().count() <= MAX_QUERY
                    && !text.chars().any(char::is_control);
                q = Some(ok.then_some(text)?);
            }
            "types" if types.is_none() => {
                let list = crate::upload::percent_decode(v)?;
                let list: Vec<String> = list.split(',').map(str::to_owned).collect();
                let ok = list.len() <= MAX_TYPES
                    && list.iter().all(|t| {
                        !t.is_empty() && t.len() <= 20 && t.bytes().all(|b| b.is_ascii_lowercase())
                    });
                types = Some(ok.then_some(list)?);
            }
            "state" if open.is_none() => {
                open = Some(match v {
                    "open" => Some(true),
                    "closed" => Some(false),
                    "any" => None,
                    _ => return None,
                });
            }
            _ => return None,
        }
    }
    Some(Asked {
        q: q?,
        types: types.unwrap_or_default(),
        open: open.flatten(),
    })
}

/// `GET /api/v1/search`.
pub(crate) async fn search(State(s): State<ApiState>, req: Request) -> Response {
    if req.method() != Method::GET {
        return crate::routes::gated_unknown(State(s), req).await;
    }
    let access = match admit(&s, req.headers()).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    let r = match (s.search.clone(), parse(req.uri().query())) {
        (None, _) => reply(
            StatusCode::NOT_IMPLEMENTED,
            json!({"error": "not_implemented"}),
        ),
        (_, None) => reply(
            StatusCode::BAD_REQUEST,
            json!({"error": "bad_query", "message": "send q, at most 200 characters; types and state are optional"}),
        ),
        (Some(src), Some(a)) => {
            // the first search builds the index: off the async threads
            // the semaphore is never closed
            let turn = TURN.acquire().await;
            let found = tokio::task::spawn_blocking(move || {
                let _turn = turn;
                src.search(&a.q, &a.types, a.open)
            });
            match found.await {
                Ok(v) => reply(StatusCode::OK, v),
                Err(_) => reply(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    json!({"error": "internal"}),
                ),
            }
        }
    };
    crate::gate::with_cookie(r, &access)
}
