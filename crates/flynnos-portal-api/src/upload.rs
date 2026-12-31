//! Upload of one file (FT-676).
//!
//! `POST /api/v1/upload`: the raw bytes of one file as the body, for a
//! signed-in person. Same door as every other write: the page rules (Host,
//! `Sec-Fetch-Site`, `Origin`) run in the guard layer and the session gate
//! runs before any of the body is read; an agent token is refused.
//!
//! * [`NAME_HEADER`] carries the file's name, percent-encoded UTF-8, and
//!   [`KEY_HEADER`] the idempotency key. They are headers, not a query, so a
//!   file name never lands in an access log's URL, and a page on another site
//!   cannot send them without a CORS preflight this API never answers.
//! * [`EXPECT_HEADER`] is optional. `picture` asks for the file to be stored
//!   only if its bytes start as a JPEG, PNG, GIF or WebP does (415
//!   otherwise), whatever its name says.
//! * The body is counted as it arrives and dropped at [`MAX_UPLOAD_BYTES`]
//!   (413). `Content-Length` is only used to refuse early, never to allow or
//!   to reserve memory. A body that stalls for [`UPLOAD_STALL`] is cut off.
//! * At most [`MAX_UPLOADS`] uploads run at once (each is held in memory until
//!   it is stored); the next gets 503 `busy`.
//! * Storing is the daemon's ([`UploadSink`]): the same blob store, quota and
//!   ledger record as the MCP `upload` tool, written under the person.
//!
//! The file is attached to nothing yet, so the download route answers 404 for
//! it until an `attach` op (through `POST /api/v1/command`) links it to an item.

use crate::commands::CommandReply;
use crate::envelope::key_ok;
use crate::routes::{ApiState, admit, reply};
use axum::body::Body;
use axum::extract::{Request, State};
use axum::response::Response;
use flynnos_auth::portal_session::{Principal, Stamp};
use http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use serde_json::json;
use std::time::Duration;
use tokio_stream::StreamExt;

/// The route's path (the accept loop gives it a longer time limit).
pub(crate) const UPLOAD_PATH: &str = "/api/v1/upload";
/// The largest file this route takes.
pub const MAX_UPLOAD_BYTES: usize = 25 * 1024 * 1024;
/// At most this many uploads at once, in all.
pub const MAX_UPLOADS: usize = 2;
/// The longest wait for the next piece of a body.
pub const UPLOAD_STALL: Duration = Duration::from_secs(30);
/// The header with the file's name (percent-encoded UTF-8).
pub const NAME_HEADER: &str = "x-flynn-filename";
/// The header with the idempotency key (8 to 128 visible characters).
pub const KEY_HEADER: &str = "x-flynn-key";
/// The header that says what the file must be; only `picture` is known.
pub const EXPECT_HEADER: &str = "x-flynn-expect";
/// The longest encoded name read: 255 characters of 4 bytes, each `%XX`.
const MAX_NAME_HEADER: usize = 255 * 4 * 3;

/// Stores an uploaded file. Blocking.
pub trait UploadSink: Send + Sync + 'static {
    /// The name to keep for a file sent as `raw`, or why it cannot have one
    /// (a plain sentence). Asked before the body is read.
    fn clean_name(&self, raw: &str) -> Result<String, String>;

    /// Store `bytes` and record them as written by `who`. `name` is what
    /// [`Self::clean_name`] gave.
    fn store(&self, who: &Stamp, name: &str, bytes: Vec<u8>, key: &str) -> CommandReply;
}

/// Decode `%XX`. `None`: not visible ASCII, a broken escape, or not UTF-8.
pub(crate) fn percent_decode(v: &str) -> Option<String> {
    let hex = |b: u8| char::from(b).to_digit(16).map(|d| d as u8);
    let mut out = Vec::with_capacity(v.len());
    let mut it = v.bytes();
    while let Some(b) = it.next() {
        match b {
            b'%' => out.push(hex(it.next()?)? << 4 | hex(it.next()?)?),
            b if b.is_ascii_graphic() => out.push(b),
            _ => return None,
        }
    }
    String::from_utf8(out).ok()
}

/// The one value of header `k`, as text. A header sent twice is no value.
fn one<'a>(h: &'a HeaderMap, k: &str) -> Option<&'a str> {
    let mut all = h.get_all(k).iter();
    let v = all.next()?.to_str().ok()?;
    all.next().is_none().then_some(v)
}

fn bad(code: &str, message: impl Into<String>) -> Response {
    reply(
        StatusCode::BAD_REQUEST,
        json!({"error": code, "message": message.into()}),
    )
}

/// The four picture types a page shows, by their first bytes.
fn is_picture(b: &[u8]) -> bool {
    b.starts_with(b"\x89PNG\r\n\x1a\n")
        || b.starts_with(&[0xff, 0xd8, 0xff])
        || b.starts_with(b"GIF87a")
        || b.starts_with(b"GIF89a")
        || (b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WEBP".as_slice()))
}

fn too_large() -> Response {
    reply(
        StatusCode::PAYLOAD_TOO_LARGE,
        json!({"error": "too_large", "max_bytes": MAX_UPLOAD_BYTES,
               "message": format!("a file is at most {} MB", MAX_UPLOAD_BYTES / (1024 * 1024))}),
    )
}

/// The whole body, at most `max` bytes of it, each piece within `stall`.
async fn read_body(body: Body, max: usize, stall: Duration) -> Result<Vec<u8>, Response> {
    let mut pieces = body.into_data_stream();
    let mut out = Vec::new();
    loop {
        match tokio::time::timeout(stall, pieces.next()).await {
            Err(_) => {
                return Err(reply(
                    StatusCode::REQUEST_TIMEOUT,
                    json!({"error": "stalled", "message": "the upload stopped; nothing was stored"}),
                ));
            }
            Ok(None) => return Ok(out),
            Ok(Some(Err(_))) => {
                return Err(bad("cut_off", "the upload was cut off; nothing was stored"));
            }
            Ok(Some(Ok(b))) => {
                if b.len() > max - out.len() {
                    return Err(too_large());
                }
                out.extend_from_slice(&b);
            }
        }
    }
}

/// `POST /api/v1/upload`.
pub(crate) async fn upload(State(s): State<ApiState>, req: Request) -> Response {
    if req.method() != Method::POST {
        return crate::routes::gated_unknown(State(s), req).await;
    }
    // the page rules ran in the guard layer; the gate is next, before any of
    // the body is read
    let access = match admit(&s, req.headers()).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    let r = run(&s, &access, req).await.unwrap_or_else(|r| r);
    crate::gate::with_cookie(r, &access)
}

async fn run(
    s: &ApiState,
    access: &crate::gate::Access,
    req: Request,
) -> Result<Response, Response> {
    let sink = s.uploads.clone().ok_or_else(|| {
        reply(
            StatusCode::NOT_IMPLEMENTED,
            json!({"error": "not_implemented"}),
        )
    })?;
    if req.uri().query().is_some() {
        return Err(bad("bad_query", "this route takes no query"));
    }
    let key = one(req.headers(), KEY_HEADER)
        .filter(|k| key_ok(k))
        .ok_or_else(|| {
            bad(
                "bad_key",
                format!("{KEY_HEADER} must be 8 to 128 visible characters"),
            )
        })?
        .to_owned();
    let raw = one(req.headers(), NAME_HEADER)
        .filter(|v| v.len() <= MAX_NAME_HEADER)
        .and_then(percent_decode)
        .ok_or_else(|| {
            bad(
                "bad_name",
                format!("{NAME_HEADER} is the file's name, percent-encoded"),
            )
        })?;
    let name = sink.clean_name(&raw).map_err(|m| bad("bad_name", m))?;
    let picture = match req.headers().get(EXPECT_HEADER) {
        None => false,
        Some(_) if one(req.headers(), EXPECT_HEADER) == Some("picture") => true,
        Some(_) => return Err(bad("bad_expect", format!("{EXPECT_HEADER} is picture"))),
    };
    // a length that is already too big is refused without reading it; a small
    // or missing one proves nothing, the bytes are counted below
    let said = one(req.headers(), header::CONTENT_LENGTH.as_str());
    if said
        .and_then(|v| v.parse::<u64>().ok())
        .is_some_and(|n| n > MAX_UPLOAD_BYTES as u64)
    {
        return Err(too_large());
    }
    // a slot for the whole upload, taken before the body is read
    let Ok(permit) = s.upload_slots.clone().try_acquire_owned() else {
        let mut r = reply(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({"error": "busy", "message": "too many uploads at once; try again"}),
        );
        r.headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from_static("2"));
        return Err(r);
    };
    let bytes = read_body(req.into_body(), MAX_UPLOAD_BYTES, UPLOAD_STALL).await?;
    if bytes.is_empty() {
        return Err(bad("empty", "the file is empty; nothing was stored"));
    }
    if picture && !is_picture(&bytes) {
        return Err(reply(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            json!({"error": "not_a_picture",
                   "message": "not a JPEG, PNG, GIF or WebP picture; nothing was stored"}),
        ));
    }
    // The writer comes from the session alone (M5, FT-254): nothing in the
    // request can name one.
    let stamp = Stamp::new(Principal::Portal(access.principal.clone()), None);
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        sink.store(&stamp, &name, bytes, &key)
    })
    .await
    .map(|done| reply(done.status, done.body))
    .map_err(|_| {
        reply(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({"error": "internal"}),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_decoded_strictly() {
        assert_eq!(percent_decode("chat.md").as_deref(), Some("chat.md"));
        assert_eq!(
            percent_decode("r%C3%A9sum%C3%A9%20100%25.md").as_deref(),
            Some("r\u{e9}sum\u{e9} 100%.md")
        );
        for bad in ["a b", "a%", "a%4", "a%zz", "%ff", "r\u{e9}"] {
            assert_eq!(percent_decode(bad), None, "{bad}");
        }
    }

    #[tokio::test]
    async fn a_body_is_counted_as_it_arrives() {
        let s = Duration::from_secs(5);
        assert_eq!(
            read_body(Body::from("12345"), 5, s).await.unwrap(),
            b"12345"
        );
        // pieces that only pass the limit together, with no length named
        let pieces = tokio_stream::iter(["123", "456"].map(Ok::<_, std::io::Error>));
        let r = read_body(Body::from_stream(pieces), 5, s).await;
        assert_eq!(r.unwrap_err().status(), StatusCode::PAYLOAD_TOO_LARGE);
    }

    #[tokio::test]
    async fn a_stalled_or_broken_body_is_refused() {
        let quiet = tokio_stream::pending::<Result<&str, std::io::Error>>();
        let r = read_body(Body::from_stream(quiet), 5, Duration::from_millis(20)).await;
        assert_eq!(r.unwrap_err().status(), StatusCode::REQUEST_TIMEOUT);
        let broken = tokio_stream::iter([Ok("12"), Err(std::io::Error::other("gone"))]);
        let r = read_body(Body::from_stream(broken), 5, Duration::from_secs(5)).await;
        assert_eq!(r.unwrap_err().status(), StatusCode::BAD_REQUEST);
    }
}
