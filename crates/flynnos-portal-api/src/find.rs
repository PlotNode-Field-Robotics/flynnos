//! Find and capture (Portal stage 4, server side).
//!
//! Two session-gated routes for the browser:
//!
//! * `GET /api/v1/index`: the compact item index. The browser keeps its own
//!   copy (IndexedDB) so the palette answers with no round trip and offline;
//!   this route feeds that copy. A full listing is paged; after that the
//!   browser asks only for what changed since the marker it holds.
//! * `POST /api/v1/capture`: one thought in, with no kind. It is the same
//!   `capture` op the MCP `apply` tool takes, run through the same runner
//!   ([`Commands`]) with the writer made from the session alone.
//!
//! * `POST /api/v1/handoff`: Hand to Claude (stage 7). The same `capture` op,
//!   run the same way, with the item named in `about`: see "Hand-off" below.
//!
//! # The index
//!
//! Query (all optional, decimal digits only):
//!
//! | name    | meaning |
//! |---------|---------|
//! | `since` | a `head` from an earlier answer: only items changed after it (and `gone` rows for items voided after it). Must come with the `epoch` of that answer; without it, or with another, the answer is a full listing with `reset: true` |
//! | `epoch` | the `epoch` of the answer `since` came from |
//! | `after` | the `next` of the previous page: continue after that item |
//! | `limit` | rows per page, 1 to [`MAX_LIMIT`] (default [`DEFAULT_LIMIT`]) |
//!
//! Answer: `{"epoch": "...", "head": N, "rows": [...], "next": "123"|null, "reset": bool}`.
//! `epoch` says which history and model the positions belong to: it changes
//! when the daemon restarts (a restore needs one) and when the model changes
//! what a row holds, so a copy cached before either is dropped, not trusted.
//! The client keeps `epoch` and `head` together as its marker.
//! A reset walk goes on with only `after` (no `since`, no `epoch`); the client
//! drops its old copy once, on the first page that says `reset`, and adds the
//! rows of every page after it.
//! `head` is the ledger position the answer was read at. A client that walks
//! pages keeps the `head` of the FIRST page as its marker (anything that
//! changes while it walks has a later position, so the next delta brings it).
//! `next` is the cursor for the next page, or null at the end. `reset` is true
//! when the `since` sent is ahead of the server (a restored copy): the answer
//! is then a full listing and the client drops its copy first.
//!
//! Readings are never listed: they have no title and the page never shows one
//! from this copy. An asset that is not confirmed yet also carries
//! `"unconfirmed": true`.
//!
//! A row is `{"id","kind","title","status","tags","updated","v","category",
//! "priority","parent","category_label","area_label","lane","needs_you","due",
//! "start","planned"}` (the last ten when the item has them; `parent` is the parent's display
//! id, so the Tickets list can group by project; `category_label` and
//! `area_label` are the display labels of the category records for the
//! category and, for a second-level one, its area; `lane` is the ticket lane
//! the server works out; `needs_you` is `true` only when an open ticket waits on
//! the owner, and the free text of `waiting_on` is never sent; `due`, `start`
//! and `planned` are the ticket's dates as stored, e.g. `2026-12-08`), or
//! `{"id","gone":true}` for an item voided since `since`. Only those fields
//! are ever sent, whatever the item holds. A field a kind marks sensitive is
//! never used for any of them (a sensitive `status` or `waiting_on` means no
//! `lane` and no `needs_you`; a sensitive category `code` or `label` means no
//! label; a sensitive date is not sent).
//!
//! A delta also brings a ticket whose own record did not change but whose
//! derived fields did: one whose `blocks` link was added or removed, or whose
//! blocker changed (closed, reopened, voided), so its `lane` moves; and every
//! ticket of a category record that changed (its label, say).
//!
//! Caching: the answer carries an `ETag` made from the epoch, the head and the query; a
//! request with a matching `If-None-Match` gets 304 with no body and no
//! work. The page sets that header itself (the answer is `no-store`, so the
//! browser's own cache never holds it). The body is gzip when the client
//! accepts it and it is worth it.
//!
//! # Capture
//!
//! Body: `{"subject": "...", "idempotency_key": "...", "body"?: "...",
//! "tags"?: ["..."]}`; nothing else (a `kind` or `parent` is refused: capture
//! never asks for a kind, Claude files it later). The key is required.
//!
//! Replay (the offline queue, FT-268): the key is remembered with the write,
//! for ever, per writer. Sending the same request again answers 200 with
//! `"replayed": true` and writes nothing; the same key with a different
//! request answers 409 `idempotency_key_reused`. So a queued capture that was
//! sent but whose answer never arrived is safe to send again, on any later
//! day. A stale `expected_version` (a queued write that carries one) answers
//! 409 `conflict` with the problems and the current state, from the command
//! route's runner; the page shows it as "conflict" and does not retry.
//!
//! # Hand-off
//!
//! Body: `{"about": "FT-21", "note": "...", "idempotency_key": "..."}`; nothing
//! else. It runs one `capture` op, so it has exactly the rights of a capture
//! and the same replay rule: an idea whose subject is the note's first line,
//! whose body is the note, `parent` the item and tag `handoff`. The item is
//! not written to (a claimed item can be handed off). The brief lists open
//! ideas with that tag as `handed`; an agent clears one by taking the tag off
//! (or closing it). An item that cannot have children (an idea, say) is
//! refused by the runner, and the answer says so.

use crate::commands::{CommandReply, Commands};
use crate::envelope::{CommandEnvelope, EnvelopeError, Mode};
use crate::routes::{ApiState, admit, reply};
use axum::extract::{Request, State};
use axum::response::{IntoResponse, Response};
use flynnos_auth::portal_session::{Principal, Stamp};
use http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::io::Write;
use std::sync::Arc;

/// Rows per index page when the query names none.
pub const DEFAULT_LIMIT: usize = 500;
/// The most rows one index page may hold.
pub const MAX_LIMIT: usize = 1000;
/// An index page's JSON is cut off after this many bytes (the rest is the
/// next page), so a run of long titles cannot make a huge answer.
pub const MAX_PAGE_BYTES: usize = 256 * 1024;
/// A capture carries at most this many tags, each at most [`MAX_TAG_CHARS`].
pub const MAX_TAGS: usize = 16;
pub const MAX_TAG_CHARS: usize = 40;
/// The largest capture body.
pub const MAX_CAPTURE_BYTES: usize = 32 * 1024;
/// Capture text bounds, in characters.
pub const MAX_SUBJECT_CHARS: usize = 80;
pub const MAX_NOTE_CHARS: usize = 20_000;
/// A quick note's text from the Capture dialog (`"as":"note"`, FT-864).
pub const MAX_CAPTURE_NOTE_CHARS: usize = 2_000;
/// A body smaller than this is sent as it is, not gzipped.
const GZIP_MIN: usize = 1024;

/// One row of the index. Built by the daemon from its store; this crate has no
/// ledger. Fields are the whole allowlist: nothing else reaches the browser.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct IndexRow {
    /// The internal order key; the page cursor. Never sent.
    #[serde(skip)]
    pub n: u64,
    /// The display id (`FT-21`).
    pub id: String,
    /// True for an item voided after `since`; the other fields are then absent.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub gone: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// When it last changed, milliseconds since the epoch (UTC).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated: Option<i64>,
    /// The version token (`v:3`), the one `expected_version` takes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub v: Option<String>,
    /// The item's category (`flynnos`, `home`...), when it has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    /// The item's priority (`low` ... `urgent`), when it has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub priority: Option<String>,
    /// The parent's display id (`FT-540`), when it has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// The display label of the item's category (`Home Assistant` for
    /// `flynnos.ha`), from the category records, when there is one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub category_label: Option<String>,
    /// The display label of the category's area (`FlynnOS` for `flynnos.ha`),
    /// only for a second-level category.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub area_label: Option<String>,
    /// The ticket's lane, worked out by the server (`needs_flynn`,
    /// `blocked_waiting`, `ideas`, `todo`, `in_progress`, `done`); tickets only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lane: Option<String>,
    /// True when an open ticket waits on the owner (`waiting_on = owner`, lane `needs_flynn`); the
    /// free text of `waiting_on` is never sent.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub needs_you: bool,
    /// The ticket's due, start and planned dates as stored (`2026-12-08`),
    /// when set and not sensitive in its kind (FT-674).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub due: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub planned: Option<String>,
    /// The open tickets that block this one, by display id; open tickets only
    /// (FT-691). Left out when nothing blocks it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub blocked_by: Vec<String>,
    /// Open blockers that are not named in `blocked_by`: only how many.
    #[serde(skip_serializing_if = "is_zero")]
    pub other_blockers: usize,
    /// True for an asset that is not confirmed yet, so the page can say so
    /// (FT-2011). Never set for any other kind.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub unconfirmed: bool,
    /// The name the item's first write recorded (`flynn`, an agent's name),
    /// the one `find` calls `created_by` (FT-2010).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_by: Option<String>,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// What the route asks the source for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IndexQuery {
    /// Only what changed after this ledger position. The route has already
    /// checked the epoch: a `since` that reaches the source belongs to it.
    pub since: Option<u64>,
    /// Continue after this order key.
    pub after: Option<u64>,
    /// At most this many rows.
    pub limit: usize,
}

/// One page from the source.
#[derive(Clone, Debug, PartialEq)]
pub struct IndexPage {
    /// The ledger position the page was read at.
    pub head: u64,
    /// In order-key order, at most `limit`.
    pub rows: Vec<IndexRow>,
    /// More rows exist after the last one.
    pub more: bool,
    /// `since` was ahead of `head`: the page is a full listing.
    pub reset: bool,
}

/// Where the index comes from. The daemon's is over the item store; the
/// source is responsible for the allowlist (no sensitive field, no field
/// beyond [`IndexRow`]).
pub trait ItemIndex: Send + Sync + 'static {
    /// The ledger position now. Cheap: the route uses it to answer 304.
    fn head(&self) -> u64;
    /// Which history and model the positions belong to: letters and digits,
    /// 1 to 32. It changes whenever a browser's copy can no longer be trusted
    /// (the daemon restarted, which a restore needs, or the model changed what
    /// a row holds). A marker from another epoch is not a marker.
    fn epoch(&self) -> String;
    /// One page. Blocking.
    fn page(&self, q: &IndexQuery) -> IndexPage;
}

fn digits(v: &str) -> Option<u64> {
    if v.is_empty() || v.len() > 20 || !v.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    v.parse().ok()
}

/// Parse the query string: only `since`, `after` and `limit`, digits only.
/// Anything else is refused, so a typo is not silently a full listing.
fn parse_query(q: Option<&str>) -> Result<(IndexQuery, Option<String>), String> {
    let mut epoch = None;
    let mut out = IndexQuery {
        since: None,
        after: None,
        limit: DEFAULT_LIMIT,
    };
    for pair in q.unwrap_or("").split('&').filter(|p| !p.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        if k == "epoch" {
            if v.is_empty() || v.len() > 32 || !v.bytes().all(|b| b.is_ascii_alphanumeric()) {
                return Err("epoch must be 1 to 32 letters and digits".into());
            }
            epoch = Some(v.to_string());
            continue;
        }
        let n = digits(v).ok_or_else(|| format!("{k} must be digits"))?;
        match k {
            "since" => out.since = Some(n),
            "after" => out.after = Some(n),
            "limit" => {
                if n == 0 || n > MAX_LIMIT as u64 {
                    return Err(format!("limit is 1 to {MAX_LIMIT}"));
                }
                out.limit = n as usize;
            }
            _ => return Err(format!("unknown parameter {k}")),
        }
    }
    Ok((out, epoch))
}

fn etag(epoch: &str, head: u64, q: &IndexQuery) -> String {
    let f = |o: Option<u64>| o.map_or("-".to_string(), |n| n.to_string());
    format!(
        "W/\"i{epoch}.{head}.{}.{}.{}\"",
        f(q.since),
        f(q.after),
        q.limit
    )
}

fn matches_etag(headers: &HeaderMap, tag: &str) -> bool {
    headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|t| t.trim() == tag || t.trim() == "*"))
}

fn accepts_gzip(headers: &HeaderMap) -> bool {
    headers
        .get(header::ACCEPT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            v.split(',').any(|part| {
                let mut it = part.split(';');
                let name = it.next().unwrap_or("").trim();
                let refused = it.any(|p| {
                    p.trim().replace(' ', "") == "q=0" || p.trim().replace(' ', "") == "q=0.0"
                });
                name.eq_ignore_ascii_case("gzip") && !refused
            })
        })
}

fn gzip(body: &[u8]) -> Option<Vec<u8>> {
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    e.write_all(body).ok()?;
    e.finish().ok()
}

fn no_store(mut r: Response, tag: Option<&str>) -> Response {
    let h = r.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    if let Some(t) = tag
        && let Ok(v) = HeaderValue::from_str(t)
    {
        h.insert(header::ETAG, v);
    }
    r
}

/// `GET /api/v1/index`.
pub(crate) async fn index(State(s): State<ApiState>, req: Request) -> Response {
    if req.method() != Method::GET {
        return crate::routes::gated_unknown(State(s), req).await;
    }
    // the gate first: a signed-out caller learns nothing about the query
    let access = match admit(&s, req.headers()).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    let Some(source) = s.index.clone() else {
        return crate::gate::with_cookie(
            reply(
                StatusCode::NOT_IMPLEMENTED,
                json!({"error": "not_implemented"}),
            ),
            &access,
        );
    };
    let (q, supplied) = match parse_query(req.uri().query()) {
        Ok(q) => q,
        Err(m) => {
            return crate::gate::with_cookie(
                reply(
                    StatusCode::BAD_REQUEST,
                    json!({"error": "bad_query", "message": m}),
                ),
                &access,
            );
        }
    };
    let headers = req.headers().clone();
    let r = tokio::task::spawn_blocking(move || {
        let mut q = q;
        let epoch = source.epoch();
        // a marker from another epoch (restart, restore, model change) is no
        // marker: answer with everything and say so
        let stale = q.since.is_some() && supplied.as_deref() != Some(epoch.as_str());
        if stale {
            q.since = None;
        }
        let tag = etag(&epoch, source.head(), &q);
        if matches_etag(&headers, &tag) {
            return no_store(StatusCode::NOT_MODIFIED.into_response(), Some(&tag));
        }
        let mut page = source.page(&q);
        page.reset |= stale;
        index_response(&headers, &q, &epoch, page)
    })
    .await
    .unwrap_or_else(|_| {
        reply(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({"error": "internal"}),
        )
    });
    crate::gate::with_cookie(r, &access)
}

fn index_response(
    headers: &HeaderMap,
    q: &IndexQuery,
    epoch: &str,
    mut page: IndexPage,
) -> Response {
    page.rows.truncate(q.limit);
    // keep rows while the JSON stays inside the byte budget
    let mut kept = 0;
    let mut bytes = 0;
    for row in &page.rows {
        let n = serde_json::to_vec(row).map_or(0, |v| v.len() + 1);
        if kept > 0 && bytes + n > MAX_PAGE_BYTES {
            break;
        }
        bytes += n;
        kept += 1;
    }
    let trimmed = kept < page.rows.len();
    page.rows.truncate(kept);
    let next = (page.more || trimmed)
        .then(|| page.rows.last().map(|r| r.n.to_string()))
        .flatten();
    let tag = etag(epoch, page.head, q);
    let body = json!({
        "epoch": epoch,
        "head": page.head,
        "rows": page.rows,
        "next": next,
        "reset": page.reset,
    })
    .to_string()
    .into_bytes();
    let (body, gz) = match accepts_gzip(headers)
        .then(|| (body.len() >= GZIP_MIN).then(|| gzip(&body)).flatten())
        .flatten()
    {
        Some(z) => (z, true),
        None => (body, false),
    };
    let mut r = (StatusCode::OK, body).into_response();
    r.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    if gz {
        r.headers_mut()
            .insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
    }
    no_store(r, Some(&tag))
}

/// `POST /api/v1/capture` body.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CaptureBody {
    subject: String,
    idempotency_key: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    tags: Option<Vec<String>>,
    /// `"note"` makes a quick note of Flynn's instead of an idea (FT-864);
    /// nothing else is taken, so the default stays the idea ticket.
    #[serde(default, rename = "as")]
    as_kind: Option<String>,
}

fn bad(message: impl Into<String>, kind: &str) -> Response {
    reply(
        StatusCode::BAD_REQUEST,
        json!({"error": "bad_capture", "message": message.into(), "kind": kind}),
    )
}

/// The envelope a capture runs as: one inline `capture` op and the client's
/// key. Checked by the same shape rules as the command route.
fn capture_envelope(c: CaptureBody) -> Result<CommandEnvelope, Response> {
    let note = match c.as_kind.as_deref() {
        None => false,
        Some("note") => true,
        Some(_) => return Err(bad("as is \"note\" or left out", "as")),
    };
    // a note's text is its body, so it may be longer than an idea's one line;
    // it goes as the capture's subject and the capture op makes it the body
    let subject = c.subject.trim();
    let max = if note {
        MAX_CAPTURE_NOTE_CHARS
    } else {
        MAX_SUBJECT_CHARS
    };
    if subject.is_empty() || subject.chars().count() > max {
        return Err(bad(format!("subject is 1 to {max} characters"), "subject"));
    }
    if note && c.body.is_some() {
        return Err(bad("a note's text is its subject; send no body", "body"));
    }
    let mut op = json!({"op": "capture", "subject": subject});
    if note {
        op["as"] = json!("note");
    }
    if let Some(b) = c.body.as_deref().map(str::trim).filter(|b| !b.is_empty()) {
        if b.chars().count() > MAX_NOTE_CHARS {
            return Err(bad(
                format!("body is at most {MAX_NOTE_CHARS} characters"),
                "body",
            ));
        }
        op["body"] = json!(b);
    }
    if let Some(tags) = c.tags.filter(|t| !t.is_empty()) {
        if tags.len() > MAX_TAGS
            || tags
                .iter()
                .any(|t| t.is_empty() || t.chars().count() > MAX_TAG_CHARS)
        {
            return Err(bad(
                format!("tags: at most {MAX_TAGS}, each 1 to {MAX_TAG_CHARS} characters"),
                "tags",
            ));
        }
        op["tags"] = json!(tags);
    }
    let env = json!({
        "v": crate::envelope::VERSION,
        "mode": "apply",
        "ops": [op],
        "idempotency_key": c.idempotency_key,
    });
    CommandEnvelope::parse(env.to_string().as_bytes()).map_err(|e| {
        let kind = match e {
            EnvelopeError::Key => "idempotency_key",
            _ => "envelope",
        };
        bad(e.to_string(), kind)
    })
}

/// `POST /api/v1/capture`.
pub(crate) async fn capture(State(s): State<ApiState>, req: Request) -> Response {
    capture_like(s, req, |body| {
        match serde_json::from_slice::<CaptureBody>(body) {
            Err(e) => Err(bad(format!("not a capture: {e}"), "json")),
            Ok(c) => capture_envelope(c),
        }
    })
    .await
}

/// `POST /api/v1/handoff` body (Hand to Claude, the drop box).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HandoffBody {
    about: String,
    note: String,
    idempotency_key: String,
}

/// The longest hand-off note, in bytes: an idea's body holds 4 KiB, and bytes
/// are what that limit counts, so a long note in a wide script is a clean 400
/// here rather than a refusal from the runner.
pub const MAX_HANDOFF_NOTE_BYTES: usize = 3_000;
/// The idea's subject is the note's first line, cut to this many characters.
pub const MAX_HANDOFF_SUBJECT_CHARS: usize = 120;

/// An item id as the page shows it (`FT-21`): two to four capital letters, a
/// dash, then digits. Anything else is refused before it reaches the runner.
fn item_id_shape(id: &str) -> bool {
    let Some((p, n)) = id.split_once('-') else {
        return false;
    };
    (2..=4).contains(&p.len())
        && p.bytes().all(|b| b.is_ascii_uppercase())
        && (1..=9).contains(&n.len())
        && n.bytes().all(|b| b.is_ascii_digit())
}

/// The envelope a hand-off runs as: one inline `capture` op, the same op a
/// capture is, so it has the same rights. The note becomes an idea under the
/// item (`parent`), tagged [`HANDOFF_TAG`]; nothing else is written and the
/// item itself is not touched, so a claimed item can be handed off.
fn handoff_envelope(h: HandoffBody) -> Result<CommandEnvelope, Response> {
    if !item_id_shape(&h.about) {
        return Err(bad("about is an item id like FT-21", "about"));
    }
    let note = h.note.trim();
    if note.is_empty() || note.len() > MAX_HANDOFF_NOTE_BYTES {
        return Err(bad(
            format!("note is 1 to {MAX_HANDOFF_NOTE_BYTES} bytes"),
            "note",
        ));
    }
    let first = note.lines().map(str::trim).find(|l| !l.is_empty());
    let subject: String = first
        .unwrap_or(note)
        .chars()
        .take(MAX_HANDOFF_SUBJECT_CHARS)
        .collect();
    let mut op = json!({"op": "capture", "subject": subject,
        "parent": h.about, "tags": [flynnos_items::HANDOFF_TAG]});
    if note != subject {
        op["body"] = json!(note);
    }
    let env = json!({
        "v": crate::envelope::VERSION,
        "mode": "apply",
        "ops": [op],
        "idempotency_key": h.idempotency_key,
    });
    CommandEnvelope::parse(env.to_string().as_bytes()).map_err(|e| {
        let kind = match e {
            EnvelopeError::Key => "idempotency_key",
            _ => "envelope",
        };
        bad(e.to_string(), kind)
    })
}

/// `POST /api/v1/handoff`.
pub(crate) async fn handoff(State(s): State<ApiState>, req: Request) -> Response {
    capture_like(s, req, |body| {
        match serde_json::from_slice::<HandoffBody>(body) {
            Err(e) => Err(bad(format!("not a hand-off: {e}"), "json")),
            Ok(h) => handoff_envelope(h),
        }
    })
    .await
}

/// The shared body of the capture-scoped routes: the page rules ran in the
/// guard layer, the gate runs before any of the body is read, and the writer
/// is made from the session alone.
async fn capture_like(
    s: ApiState,
    req: Request,
    parse: fn(&[u8]) -> Result<CommandEnvelope, Response>,
) -> Response {
    if req.method() != Method::POST {
        return crate::routes::gated_unknown(State(s), req).await;
    }
    let access = match admit(&s, req.headers()).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    let body = match axum::body::to_bytes(req.into_body(), MAX_CAPTURE_BYTES).await {
        Ok(b) => b,
        Err(_) => {
            return crate::gate::with_cookie(
                reply(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    json!({"error": "too_large", "max_bytes": MAX_CAPTURE_BYTES}),
                ),
                &access,
            );
        }
    };
    let r = match parse(&body) {
        Err(r) => r,
        Ok(env) => {
            debug_assert_eq!(env.mode, Mode::Apply);
            // The writer comes from the session alone (M5, FT-254): the
            // body has no field that could name one.
            let stamp = Stamp::new(Principal::Portal(access.principal.clone()), None);
            let commands: Arc<dyn Commands> = Arc::clone(&s.commands);
            match tokio::task::spawn_blocking(move || -> CommandReply { commands.run(&stamp, env) })
                .await
            {
                Ok(done) => reply(done.status, done.body),
                Err(_) => reply(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    json!({"error": "internal"}),
                ),
            }
        }
    };
    crate::gate::with_cookie(r, &access)
}

/// A source over fixed rows, for the route tests: `since` compares against
/// each row's `seq`.
#[cfg(test)]
use std::sync::Mutex;

#[cfg(test)]
pub(crate) struct FixedIndex {
    pub head: u64,
    pub epoch: Mutex<String>,
    /// (row, ledger seq of its last change)
    pub rows: Vec<(IndexRow, u64)>,
}

#[cfg(test)]
impl ItemIndex for FixedIndex {
    fn head(&self) -> u64 {
        self.head
    }
    fn epoch(&self) -> String {
        self.epoch.lock().unwrap().clone()
    }
    fn page(&self, q: &IndexQuery) -> IndexPage {
        let reset = q.since.is_some_and(|s| s > self.head);
        let since = if reset { None } else { q.since };
        let mut all: Vec<&IndexRow> = self
            .rows
            .iter()
            .filter(|(r, seq)| match since {
                Some(s) => *seq > s,
                None => !r.gone,
            })
            .map(|(r, _)| r)
            .filter(|r| q.after.is_none_or(|a| r.n > a))
            .collect();
        all.sort_by_key(|r| r.n);
        let more = all.len() > q.limit;
        IndexPage {
            head: self.head,
            rows: all.into_iter().take(q.limit).cloned().collect(),
            more,
            reset,
        }
    }
}

/// The capture route's shape rules against the cases the web mock is held to
/// (`web/e2e/capture-contract.json`).
#[cfg(test)]
mod contract_tests {
    use super::*;

    #[tokio::test]
    async fn capture_takes_and_refuses_what_the_contract_says() {
        let contract: serde_json::Value =
            serde_json::from_str(include_str!("../../../web/e2e/capture-contract.json")).unwrap();
        let cases = contract["cases"].as_array().unwrap();
        assert!(!cases.is_empty());
        for c in cases {
            let name = c["name"].as_str().unwrap();
            let mut body = c["body"].clone();
            for (field, count) in c["fill"].as_object().into_iter().flatten() {
                body[field] = json!("x".repeat(count.as_u64().unwrap() as usize));
            }
            let parsed = match serde_json::from_value::<CaptureBody>(body) {
                Err(e) => Err(bad(e.to_string(), "json")),
                Ok(b) => capture_envelope(b),
            };
            let (status, kind) = match parsed {
                Ok(_) => (200, None),
                Err(r) => {
                    let status = r.status().as_u16();
                    let bytes = axum::body::to_bytes(r.into_body(), 4096).await.unwrap();
                    let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
                    assert_eq!(v["error"], "bad_capture", "{name}");
                    (status, v["kind"].as_str().map(str::to_owned))
                }
            };
            assert_eq!(u64::from(status), c["status"].as_u64().unwrap(), "{name}");
            assert_eq!(kind.as_deref(), c["kind"].as_str(), "{name}");
        }
    }
}
