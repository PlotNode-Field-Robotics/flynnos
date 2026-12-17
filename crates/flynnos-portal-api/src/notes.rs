//! Notes (FT-862, Notes N3, F-085): two read-only, session-gated routes.
//!
//! * `GET /api/v1/notes`: the list. Query (all optional):
//!   - `who`: one of [`WHO`]. `all` (the default) is every note; `mine` the
//!     notes Flynn wrote; `agents` the notes an agent wrote; `for_me` the
//!     agent notes written for him (`for: flynn`).
//!   - `tag`: only notes with this tag.
//!   - `about`: only notes with an `about` link to this item (`FT-12`): the
//!     "Notes about this" section of an item page.
//!   - `q`: words to look for (every word, any case) in the title, body and
//!     tags, at most [`MAX_Q_CHARS`] characters.
//!   - `archived`: `1` lists only archived notes; without it they are left
//!     out.
//!
//!   Anything else, a repeated name or a bad value is a 400.
//! * `GET /api/v1/notes/{id}`: one note (`NT-12`) with its whole body, its
//!   photos and files, what it is about, and how many versions it has. No
//!   query. A bad id is a 400; an id with no live note is 404.
//!
//! Writes go through `POST /api/v1/command` like every other write: create,
//! update (title, body, tags, `archived`, `pinned`), link (`about`) and attach
//! (a photo uploaded with `POST /api/v1/upload`). The rules are the ledger's,
//! never this route's: `author` is worked out by the server from who wrote
//! the note, only Flynn pins, and nobody but Flynn changes his words (RL-18).
//! An agent's bearer token never gets past the gate.
//!
//! The data comes from a [`NoteSource`] the daemon supplies (its
//! `portal_notes`); without one both routes answer 501 after the gate.

use crate::routes::{ApiState, admit, reply};
use axum::extract::{Request, State};
use axum::response::Response;
use http::{Method, StatusCode};
use serde_json::{Value, json};
use std::sync::Arc;

/// The longest search text, in characters.
pub const MAX_Q_CHARS: usize = 100;
/// The longest tag, in characters.
pub const MAX_TAG_CHARS: usize = 60;
/// The most notes in one list answer; `truncated` says there were more.
pub const MAX_NOTES: usize = 500;
/// Whose notes the list shows.
pub const WHO: [&str; 4] = ["all", "mine", "agents", "for_me"];

/// What the list route asks for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NoteQuery {
    /// One of [`WHO`]; `None` is `all`.
    pub who: Option<String>,
    pub tag: Option<String>,
    /// An item id (`FT-12`).
    pub about: Option<String>,
    /// Every word must appear (any case).
    pub q: Option<String>,
    /// Only archived notes (otherwise archived ones are left out).
    pub archived: bool,
}

/// Where the notes come from. Blocking.
pub trait NoteSource: Send + Sync + 'static {
    /// `{count, notes: [...], truncated, tags: [{tag, count}]}`, pinned ones
    /// first, then the most recently changed.
    fn list(&self, q: &NoteQuery) -> Value;
    /// One note, or `None` when there is no live note by that id.
    fn note(&self, id: &str) -> Option<Value>;
}

/// `NT-12`: one to twelve digits.
fn note_id_ok(id: &str) -> bool {
    id.strip_prefix("NT-")
        .is_some_and(|n| (1..=12).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit()))
}

fn text(k: &str, v: &str, max: usize) -> Result<String, String> {
    let t = crate::decisions::decode(v).ok_or_else(|| format!("{k} is not valid text"))?;
    let t = t.trim();
    if t.is_empty() {
        return Err(format!("{k} is empty"));
    }
    if t.chars().count() > max {
        return Err(format!("{k} is at most {max} characters"));
    }
    if t.chars().any(char::is_control) {
        return Err(format!("{k} has no control characters"));
    }
    Ok(t.to_string())
}

fn parse_query(q: Option<&str>) -> Result<NoteQuery, String> {
    let mut out = NoteQuery::default();
    let mut seen_archived = false;
    for pair in q.unwrap_or("").split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        let slot = match k {
            "who" => {
                if !WHO.contains(&v) {
                    return Err(format!("who is one of {}", WHO.join(", ")));
                }
                (&mut out.who, v.to_string())
            }
            "tag" => (&mut out.tag, text(k, v, MAX_TAG_CHARS)?),
            "q" => (&mut out.q, text(k, v, MAX_Q_CHARS)?),
            "about" => {
                if !crate::item::id_shape_ok(v) {
                    return Err("about is an item id like FT-12".into());
                }
                (&mut out.about, v.to_string())
            }
            "archived" => {
                if v != "1" {
                    return Err("archived is 1 or left out".into());
                }
                if seen_archived {
                    return Err("archived is given twice".into());
                }
                seen_archived = true;
                out.archived = true;
                continue;
            }
            _ => return Err("the parameters are who, tag, about, q and archived".into()),
        };
        if slot.0.replace(slot.1).is_some() {
            return Err(format!("{k} is given twice"));
        }
    }
    Ok(out)
}

fn bad(code: &str, message: impl Into<String>) -> Response {
    reply(
        StatusCode::BAD_REQUEST,
        json!({"error": code, "message": message.into()}),
    )
}

async fn blocking(f: impl FnOnce() -> Response + Send + 'static) -> Response {
    tokio::task::spawn_blocking(f).await.unwrap_or_else(|_| {
        reply(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({"error": "internal"}),
        )
    })
}

/// The gate, then the source. `Err` is the response to send as it is.
async fn gated(
    s: &ApiState,
    headers: &http::HeaderMap,
) -> Result<(crate::gate::Access, Arc<dyn NoteSource>), Response> {
    let access = admit(s, headers).await?;
    match s.notes.clone() {
        Some(n) => Ok((access, n)),
        None => Err(crate::gate::with_cookie(
            reply(
                StatusCode::NOT_IMPLEMENTED,
                json!({"error": "not_implemented"}),
            ),
            &access,
        )),
    }
}

/// `GET /api/v1/notes`.
pub(crate) async fn list(State(s): State<ApiState>, req: Request) -> Response {
    if req.method() != Method::GET {
        return crate::routes::gated_unknown(State(s), req).await;
    }
    // the gate first: a signed-out caller learns nothing, not even a 400
    let (access, src) = match gated(&s, req.headers()).await {
        Ok(x) => x,
        Err(r) => return r,
    };
    let r = match parse_query(req.uri().query()) {
        Err(m) => bad("bad_query", m),
        Ok(q) => blocking(move || reply(StatusCode::OK, src.list(&q))).await,
    };
    crate::gate::with_cookie(r, &access)
}

/// `GET /api/v1/notes/{id}`.
pub(crate) async fn note(State(s): State<ApiState>, req: Request) -> Response {
    if req.method() != Method::GET {
        return crate::routes::gated_unknown(State(s), req).await;
    }
    let (access, src) = match gated(&s, req.headers()).await {
        Ok(x) => x,
        Err(r) => return r,
    };
    // the id is read from the path only after the gate, so a signed-out
    // caller gets 401 for any path, even one that is not valid text
    let id = req
        .uri()
        .path()
        .strip_prefix("/api/v1/notes/")
        .unwrap_or("")
        .to_string();
    let r = if req.uri().query().is_some_and(|q| !q.is_empty()) {
        bad("bad_query", "this route takes no parameters")
    } else if !note_id_ok(&id) {
        bad("bad_id", "a note id looks like NT-12")
    } else {
        blocking(move || match src.note(&id) {
            Some(v) => reply(StatusCode::OK, v),
            None => reply(StatusCode::NOT_FOUND, json!({"error": "not_found"})),
        })
        .await
    };
    crate::gate::with_cookie(r, &access)
}
