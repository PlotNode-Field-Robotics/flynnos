//! Download of an attached file (Portal stage 8).
//!
//! `GET /api/v1/blob/{sha256 hex}`: the bytes of one stored blob, for a
//! signed-in person, when the blob is attached to at least one item the Portal
//! may show. Same gate as every other `/api/v1` route (an agent token is
//! refused), and the same rule for what "may show" means as the item page
//! (the daemon's [`BlobSource`] decides; this crate has no ledger).
//!
//! * The hash must be 64 lowercase hex digits: anything else is 400
//!   `bad_hash`, after the gate.
//! * A blob that does not exist, is attached to nothing, or only to items the
//!   Portal never shows (voided, hidden kinds, people records) is the same 404
//!   `not_found`, so the answer never says that a hidden file exists.
//! * Headers are strict. `Content-Type` is the stored media type only when it
//!   is on a short allowlist (PNG, JPEG, GIF, WebP, plain text); anything
//!   else is `application/octet-stream` with `Content-Disposition: attachment`.
//!   Always `X-Content-Type-Options: nosniff`, a sandboxing CSP and
//!   `Cache-Control: private, no-store`. The file name in `Content-Disposition` comes
//!   from the attachment, cut to one safe name (see [`content_disposition`]).
//! * The body is streamed from the file in small chunks, never read whole,
//!   and a file over [`MAX_BLOB_BYTES`] is refused (413). At most
//!   [`MAX_BLOB_STREAMS`] downloads run at once; the next waits a moment, then gets 503 `busy`.
//!   A client that takes no chunk for [`DOWNLOAD_STALL`] is cut off, so it
//!   does not keep a slot.
//!
//! `GET /api/v1/owner/files/{hex}` is the same download for a file that is on
//! no item ([`BlobSource::unattached`], FT-1554): same gate and headers, never
//! inline. Its one query is `?page=N&w=...`, a PDF page drawn as a PNG
//! ([`BlobSource::unattached_page`], FT-2010). The Portal shows such a file by
//! reading the bytes and drawing them itself (text as text, pictures in an
//! `img`); the headers here do not change for that.
//!
//! **Size variants (Codex C1, FT-1028).** `?w=400` or `?w=1200` (the only
//! query this route takes, see [`VARIANT_WIDTHS`]) asks for a picture scaled
//! to that width, as a PNG, for the article reader's thumbnails and figures.
//! The source makes it ([`BlobSource::variant`]: the daemon's jailed preview
//! worker and its cache); the same visibility rule applies, and only a
//! picture the browser may show inline has variants. A source without them
//! answers 503 `unavailable`, and the page falls back to the original.
//!
//! **PDF pages (Codex C7, FT-1034).** `?page=N&w=400` or `?page=N&w=1200`
//! asks for page N of a PDF drawn as a PNG ([`BlobSource::page`], the same
//! jailed worker), for the reader's page viewer and file cards. The answer
//! carries `X-Page-Count`, the document's page count. A page past the end,
//! or a file that is not a PDF, is the same 404.

use crate::routes::{ApiState, admit, reply};
use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::response::Response;
use http::{HeaderValue, Method, StatusCode, header};
use serde_json::json;
use std::fs::File;
use std::io::Read;
use std::time::Duration;
use tokio::sync::{OwnedSemaphorePermit, mpsc};
use tokio_stream::wrappers::ReceiverStream;

/// The biggest file this route will stream.
pub const MAX_BLOB_BYTES: u64 = 256 * 1024 * 1024;
/// At most this many downloads stream at once, in all.
pub const MAX_BLOB_STREAMS: usize = 8;
/// At most this many requests wait for a slot; a waiter holds a connection.
pub(crate) const MAX_BLOB_WAITERS: usize = 16;
/// How long a request waits for a slot before it is told the server is busy.
const SLOT_WAIT: Duration = Duration::from_secs(2);
/// A download whose client takes nothing for this long is cut off.
pub const DOWNLOAD_STALL: Duration = Duration::from_secs(30);
/// How much is read from the file at a time.
const CHUNK: usize = 64 * 1024;
/// The longest file name sent, in characters.
const MAX_NAME_CHARS: usize = 120;

/// An open blob file the source found visible.
#[derive(Debug)]
pub struct BlobFile {
    pub file: File,
    /// Bytes to send (the file's length).
    pub size: u64,
    /// The media type stored for the blob (sniffed from its bytes at upload).
    pub media_type: String,
    /// The name the attachment gave it. Untrusted text: this crate sanitises it.
    pub filename: String,
    /// The source's say-so that the browser may show this file: true unless any
    /// name it is attached under is markup ([`markup_name`]). The route shows a
    /// file only when this and [`served_type`] both allow it.
    pub show: bool,
}

/// What the source says about one hash.
#[derive(Debug)]
pub enum BlobAnswer {
    Found(BlobFile),
    /// Unknown, unattached, or attached only to things the Portal never shows.
    NotFound,
}

/// The widths a size variant may have, in pixels. A short fixed list, so the
/// cache holds at most this many variants of one picture.
pub const VARIANT_WIDTHS: &[u32] = &[400, 1200];
/// The biggest variant sent; a bigger answer is refused, not streamed.
pub const MAX_VARIANT_BYTES: usize = 16 * 1024 * 1024;

/// What the source says about a size variant.
#[derive(Debug)]
pub enum VariantAnswer {
    /// The picture at that width, PNG bytes (the worker made and checked them).
    Png(Vec<u8>),
    /// Unknown, hidden, or not a picture the browser may show: the same 404.
    NotFound,
    /// No worker here, it is busy, or it failed: ask again later (503).
    Unavailable,
}

/// The highest page a query may name (a sanity bound; the worker checks the
/// real page count).
pub const MAX_QUERY_PAGE: u32 = 20_000;

/// What the source says about one page of a PDF.
#[derive(Debug)]
pub enum PageAnswer {
    /// The page drawn at that width (PNG bytes) and the document's page count.
    Png { png: Vec<u8>, pages: u32 },
    /// Unknown, hidden, not a PDF, or past the last page: the same 404.
    NotFound,
    /// No worker here, it is busy, or it failed: ask again later (503).
    Unavailable,
}

/// Where a visible blob's bytes come from. Blocking.
pub trait BlobSource: Send + Sync + 'static {
    /// The blob with this hash (the route has checked it is 64 lowercase hex
    /// digits), only if it is attached to an item the Portal may show.
    fn blob(&self, hex: &str) -> BlobAnswer;

    /// The bytes of a stored file that is on no item, for the owner to look
    /// at before forgetting it (`GET /api/v1/owner/files/<hash>`, FT-1554).
    /// Always a download (`show` false); `NotFound` for every other hash.
    fn unattached(&self, _hex: &str) -> BlobAnswer {
        BlobAnswer::NotFound
    }

    /// Page `page` of a PDF that is on no item, drawn `width` wide, so the
    /// owner can look at it in the page (FT-2010). The same files as
    /// [`BlobSource::unattached`]; `NotFound` for every other hash.
    fn unattached_page(&self, _hex: &str, _page: u32, _width: u32) -> PageAnswer {
        PageAnswer::NotFound
    }

    /// The picture with this hash scaled to `width` (one of
    /// [`VARIANT_WIDTHS`]), under the same rule as [`BlobSource::blob`]. A
    /// source with no preview worker has none.
    fn variant(&self, _hex: &str, _width: u32) -> VariantAnswer {
        VariantAnswer::Unavailable
    }

    /// Page `page` (from 1) of the PDF with this hash drawn `width` pixels
    /// wide (one of [`VARIANT_WIDTHS`]), under the same rule as
    /// [`BlobSource::blob`]. A source with no preview worker has none.
    fn page(&self, _hex: &str, _page: u32, _width: u32) -> PageAnswer {
        PageAnswer::Unavailable
    }
}

/// What a query asks for: a size variant (`w=W`) or a PDF page
/// (`page=N&w=W`). Exactly those spellings, in that order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Wanted {
    Variant(u32),
    Page(u32, u32),
}

pub(crate) fn wanted(query: &str) -> Option<Wanted> {
    if let Some(w) = variant_width(query) {
        return Some(Wanted::Variant(w));
    }
    let rest = query.strip_prefix("page=")?;
    let (n, w) = rest.split_once('&')?;
    // plain decimal with no sign or leading zero, so each page has one spelling
    if n.is_empty() || n.len() > 5 || n.starts_with('0') || !n.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n: u32 = n.parse().ok()?;
    if n > MAX_QUERY_PAGE {
        return None;
    }
    Some(Wanted::Page(n, variant_width(w)?))
}

/// The width a query asks for: exactly `w=` and one of [`VARIANT_WIDTHS`].
/// `None` for any other query.
pub(crate) fn variant_width(query: &str) -> Option<u32> {
    // the exact text, so `w=0400` or `w=+400` is not another spelling of 400
    let w = query.strip_prefix("w=")?;
    VARIANT_WIDTHS.iter().copied().find(|n| n.to_string() == w)
}

/// 64 lowercase hex digits.
pub(crate) fn hash_shape_ok(h: &str) -> bool {
    h.len() == 64 && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Extensions of files that run or draw markup: a download even when the
/// bytes sniffed as plain text.
const MARKUP_EXT: &[&str] = &[
    "svg", "svgz", "html", "htm", "xhtml", "shtml", "xml", "xsl", "xslt", "js", "mjs", "cjs",
    "jsx", "ts", "wasm", "hta", "mht", "mhtml", "php", "jsp", "asp", "aspx",
];

/// Is this file name one of markup or script? Such a file is a download even
/// when its bytes sniffed as plain text.
pub fn markup_name(name: &str) -> bool {
    name.rsplit(['/', '\\'])
        .next()
        .and_then(|n| n.rsplit_once('.'))
        .is_some_and(|(_, e)| MARKUP_EXT.contains(&e.to_ascii_lowercase().as_str()))
}

/// The `Content-Type` to send for a stored media type and whether the type may
/// be shown by the browser itself (inline): PNG, JPEG, GIF, WebP and plain
/// text only. A PDF is a download (the sandbox CSP breaks the browser's PDF
/// viewer), and so is everything else. The decision depends on the stored type
/// alone, plus [`markup_name`] over the attachments' names, which the source
/// folds into [`BlobFile::show`] so the item page and this route agree.
pub fn served_type(media_type: &str) -> (&'static str, bool) {
    let mt = media_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    match mt.as_str() {
        "image/png" => ("image/png", true),
        "image/jpeg" => ("image/jpeg", true),
        "image/gif" => ("image/gif", true),
        "image/webp" => ("image/webp", true),
        "text/plain" => ("text/plain; charset=utf-8", true),
        _ => ("application/octet-stream", false),
    }
}

/// Characters that never belong in a file name sent to a browser: controls
/// (CR, LF, NUL, DEL and the rest), line and paragraph separators, the
/// zero-width and byte-order marks, and every bidirectional override.
fn bad_name_char(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{200B}'..='\u{200F}'
                | '\u{2028}'..='\u{202E}'
                | '\u{2060}'..='\u{2064}'
                | '\u{2066}'..='\u{2069}'
                | '\u{FEFF}'
        )
}

/// One safe file name: the last path part, no control or direction
/// characters, not empty, not `.` or `..`, at most 120 characters.
pub(crate) fn clean_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or("");
    let cleaned: String = last.chars().filter(|c| !bad_name_char(*c)).collect();
    let cleaned = cleaned.trim();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        return "file".to_string();
    }
    cleaned.chars().take(MAX_NAME_CHARS).collect()
}

/// A `Content-Disposition` value (RFC 6266): `inline` or `attachment`, a plain
/// ASCII `filename` for old clients and, whenever the name had anything else
/// in it, `filename*` (RFC 8187) with the real name percent-encoded as UTF-8.
/// The whole value is printable ASCII, so no name can end the header or start
/// another (CRLF), or break out of the quotes.
pub(crate) fn content_disposition(inline: bool, name: &str) -> String {
    let clean = clean_name(name);
    let ascii: String = clean
        .chars()
        .map(|c| {
            if c.is_ascii() && c != '"' && c != '\\' && c != '%' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let mut out = format!(
        "{}; filename=\"{ascii}\"",
        if inline { "inline" } else { "attachment" }
    );
    if ascii != clean {
        let mut enc = String::new();
        for b in clean.bytes() {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                enc.push(b as char);
            } else {
                enc.push_str(&format!("%{b:02X}"));
            }
        }
        out.push_str(&format!("; filename*=UTF-8''{enc}"));
    }
    out
}

/// `GET /api/v1/blob/{hex}`.
pub(crate) async fn blob(State(s): State<ApiState>, req: Request) -> Response {
    if req.method() != Method::GET {
        return crate::routes::gated_unknown(State(s), req).await;
    }
    // the gate first: a signed-out caller learns nothing
    let access = match admit(&s, req.headers()).await {
        Ok(a) => a,
        Err(r) => return r,
    };
    let Some(source) = s.blobs.clone() else {
        return crate::gate::with_cookie(
            reply(
                StatusCode::NOT_IMPLEMENTED,
                json!({"error": "not_implemented"}),
            ),
            &access,
        );
    };
    // A slot for the whole download, taken before anything is opened. A page asks
    // for more pictures at once than there are slots, so a few requests wait a
    // moment for one. The gate has answered and nothing is opened yet: a waiter
    // holds no lock and no thread.
    let permit = match s.blob_slots.clone().try_acquire_owned() {
        Ok(p) => Some(p),
        Err(_) => match s.blob_waiters.try_acquire() {
            Ok(_waiting) => {
                let free = s.blob_slots.clone().acquire_owned();
                let got = tokio::time::timeout(SLOT_WAIT, free).await;
                got.ok().and_then(Result::ok)
            }
            Err(_) => None,
        },
    };
    let Some(permit) = permit else {
        let mut r = reply(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({"error": "busy", "message": "too many downloads at once; try again"}),
        );
        r.headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from_static("2"));
        return crate::gate::with_cookie(r, &access);
    };
    let path = req.uri().path();
    let loose = path.strip_prefix("/api/v1/owner/files/");
    let (hex, loose) = match loose {
        Some(h) => (h.to_string(), true),
        None => {
            let h = path.strip_prefix("/api/v1/blob/").unwrap_or("");
            (h.to_string(), false)
        }
    };
    let r = if !hash_shape_ok(&hex) {
        reply(
            StatusCode::BAD_REQUEST,
            json!({"error": "bad_hash", "message": "a file id is 64 lowercase hex digits"}),
        )
    } else if let Some(q) = req.uri().query() {
        // a file on no item has PDF pages only, no size variants
        match wanted(q).filter(|w| !loose || matches!(w, Wanted::Page(..))) {
            None => reply(
                StatusCode::BAD_REQUEST,
                json!({"error": "bad_query", "message": "the query is w=400 or w=1200, or page=N&w=400 or page=N&w=1200"}),
            ),
            Some(Wanted::Page(n, w)) => {
                // the slot is held while the worker runs, even when the client goes away
                match tokio::task::spawn_blocking(move || {
                    let _permit = permit;
                    if loose {
                        source.unattached_page(&hex, n, w)
                    } else {
                        source.page(&hex, n, w)
                    }
                })
                .await
                {
                    Ok(PageAnswer::Png { png, pages }) => {
                        let mut r = variant_reply(png);
                        // a loose file is never kept, its page pictures included
                        if loose {
                            r.headers_mut().insert(
                                header::CACHE_CONTROL,
                                HeaderValue::from_static("private, no-store"),
                            );
                        }
                        if r.status() == StatusCode::OK
                            && let Ok(v) = HeaderValue::from_str(&pages.to_string())
                        {
                            r.headers_mut()
                                .insert(header::HeaderName::from_static("x-page-count"), v);
                        }
                        r
                    }
                    Ok(PageAnswer::NotFound) => {
                        reply(StatusCode::NOT_FOUND, json!({"error": "not_found"}))
                    }
                    Ok(PageAnswer::Unavailable) => {
                        let mut r = reply(
                            StatusCode::SERVICE_UNAVAILABLE,
                            json!({"error": "unavailable", "message": "the page cannot be drawn right now; open the file"}),
                        );
                        r.headers_mut()
                            .insert(header::RETRY_AFTER, HeaderValue::from_static("30"));
                        r
                    }
                    Err(_) => reply(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        json!({"error": "internal"}),
                    ),
                }
            }
            Some(Wanted::Variant(w)) => {
                // the slot is held while the worker runs, even when the client goes away
                match tokio::task::spawn_blocking(move || {
                    let _permit = permit;
                    source.variant(&hex, w)
                })
                .await
                {
                    Ok(VariantAnswer::Png(png)) => variant_reply(png),
                    Ok(VariantAnswer::NotFound) => {
                        reply(StatusCode::NOT_FOUND, json!({"error": "not_found"}))
                    }
                    Ok(VariantAnswer::Unavailable) => {
                        let mut r = reply(
                            StatusCode::SERVICE_UNAVAILABLE,
                            json!({"error": "unavailable", "message": "no smaller picture right now; use the original"}),
                        );
                        r.headers_mut()
                            .insert(header::RETRY_AFTER, HeaderValue::from_static("30"));
                        r
                    }
                    Err(_) => reply(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        json!({"error": "internal"}),
                    ),
                }
            }
        }
    } else {
        let found = tokio::task::spawn_blocking(move || {
            if loose {
                source.unattached(&hex)
            } else {
                source.blob(&hex)
            }
        });
        match found.await {
            Ok(BlobAnswer::Found(f)) => stream(f, permit, DOWNLOAD_STALL),
            Ok(BlobAnswer::NotFound) => reply(StatusCode::NOT_FOUND, json!({"error": "not_found"})),
            Err(_) => reply(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({"error": "internal"}),
            ),
        }
    };
    crate::gate::with_cookie(r, &access)
}

/// A size variant: a PNG the worker made, with the same strict headers as a
/// download. Content-addressed, so the bytes for one hash and width never
/// change; the browser may keep it for an hour, privately (the file may be
/// hidden later, so never longer and never in a shared cache).
fn variant_reply(png: Vec<u8>) -> Response {
    if png.len() > MAX_VARIANT_BYTES || !png.starts_with(b"\x89PNG\r\n\x1a\n") {
        return reply(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({"error": "unavailable", "message": "no smaller picture right now; use the original"}),
        );
    }
    let len = png.len();
    let mut r = Response::new(Body::from(png));
    let h = r.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("image/png"));
    if let Ok(v) = HeaderValue::from_str(&len.to_string()) {
        h.insert(header::CONTENT_LENGTH, v);
    }
    h.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_static("inline; filename=\"picture.png\""),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; sandbox"),
    );
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=3600"),
    );
    h.insert(
        header::HeaderName::from_static("cross-origin-resource-policy"),
        HeaderValue::from_static("same-origin"),
    );
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    r
}

fn stream(f: BlobFile, permit: OwnedSemaphorePermit, stall: Duration) -> Response {
    if f.size > MAX_BLOB_BYTES {
        return reply(
            StatusCode::PAYLOAD_TOO_LARGE,
            json!({"error": "too_large", "message": "this file is too big to download here"}),
        );
    }
    let (ctype, allowed) = served_type(&f.media_type);
    let inline = allowed && f.show;
    let ctype = if inline {
        ctype
    } else {
        "application/octet-stream"
    };
    let disposition = content_disposition(inline, &f.filename);
    let (tx, rx) = mpsc::channel::<Result<Bytes, std::io::Error>>(4);
    let BlobFile { file, size, .. } = f;
    // a blocking reader feeds a small channel: memory stays at a few chunks,
    // and a client that goes away (or takes nothing for `stall`) ends the read
    // at the next send
    let rt = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || {
        // the slot is held until the last byte is read, or the client is gone
        // or stalled
        let _permit = permit;
        let mut src = file.take(size);
        let mut buf = vec![0u8; CHUNK];
        loop {
            match src.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    // short of Content-Length, so a cut-off body reads as
                    // failed, never as the whole file
                    let chunk = Ok(Bytes::copy_from_slice(&buf[..n]));
                    let sent =
                        rt.block_on(async { tokio::time::timeout(stall, tx.send(chunk)).await });
                    if !matches!(sent, Ok(Ok(()))) {
                        break;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => {
                    let _ = tx.blocking_send(Err(e));
                    break;
                }
            }
        }
    });
    let mut r = Response::new(Body::from_stream(ReceiverStream::new(rx)));
    let h = r.headers_mut();
    let put = |h: &mut http::HeaderMap, k: header::HeaderName, v: &str| {
        // every value is printable ASCII by construction
        if let Ok(v) = HeaderValue::from_str(v) {
            h.insert(k, v);
        }
    };
    put(h, header::CONTENT_TYPE, ctype);
    put(h, header::CONTENT_LENGTH, &size.to_string());
    put(h, header::CONTENT_DISPOSITION, &disposition);
    put(h, header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    put(
        h,
        header::CONTENT_SECURITY_POLICY,
        "default-src 'none'; sandbox",
    );
    // the same bytes may become hidden later: never kept
    put(h, header::CACHE_CONTROL, "private, no-store");
    put(
        h,
        header::HeaderName::from_static("cross-origin-resource-policy"),
        "same-origin",
    );
    put(h, header::REFERRER_POLICY, "no-referrer");
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_download_nobody_reads_gives_its_slot_back() {
        let path = std::env::temp_dir().join(format!("portal-api-stall-{}", std::process::id()));
        // far more than the channel holds, so the reader has to wait
        std::fs::write(&path, vec![7u8; CHUNK * 32]).unwrap();
        let slots = std::sync::Arc::new(tokio::sync::Semaphore::new(1));
        let permit = slots.clone().try_acquire_owned().unwrap();
        let file = BlobFile {
            file: File::open(&path).unwrap(),
            size: (CHUNK * 32) as u64,
            media_type: "text/plain".into(),
            filename: "synthetic.txt".into(),
            show: true,
        };
        // the response is kept (the client is still there) but never read
        let _held = stream(file, permit, Duration::from_millis(100));
        let again = tokio::time::timeout(Duration::from_secs(10), slots.acquire()).await;
        let _ = std::fs::remove_file(&path);
        assert!(again.is_ok(), "the stalled download kept its slot");
    }

    #[test]
    fn the_hash_shape() {
        assert!(hash_shape_ok(&"a1".repeat(32)));
        for bad in [
            "".to_string(),
            "a".repeat(63),
            "a".repeat(65),
            "A".repeat(64),
            "g".repeat(64),
            format!("{}/", "a".repeat(63)),
        ] {
            assert!(!hash_shape_ok(&bad), "{bad}");
        }
    }

    #[test]
    fn a_page_query_has_one_spelling() {
        assert_eq!(wanted("w=400"), Some(Wanted::Variant(400)));
        assert_eq!(wanted("page=1&w=400"), Some(Wanted::Page(1, 400)));
        assert_eq!(wanted("page=12&w=1200"), Some(Wanted::Page(12, 1200)));
        assert_eq!(wanted("page=20000&w=400"), Some(Wanted::Page(20_000, 400)));
        for q in [
            "page=0&w=400",
            "page=01&w=400",
            "page=20001&w=400",
            "page=99999999999&w=400",
            "page=1",
            "page=1&w=401",
            "page=1&w=400&x=1",
            "w=400&page=1",
            "page=+1&w=400",
            "page=-1&w=400",
            "page=&w=400",
            "page=1 &w=400",
            "Page=1&w=400",
            "page=1&&w=400",
        ] {
            assert_eq!(wanted(q), None, "{q}");
        }
    }

    #[test]
    fn only_the_listed_widths_are_a_variant() {
        assert_eq!(variant_width("w=400"), Some(400));
        assert_eq!(variant_width("w=1200"), Some(1200));
        for q in [
            "",
            "w=",
            "w=401",
            "w=0",
            "w=2048",
            "w=-400",
            "w=400&w=1200",
            "w=400&x=1",
            "x=1",
            "W=400",
            "w=+400",
            "w=0400",
            "w=400 ",
            "w=99999999999999999999",
        ] {
            assert_eq!(variant_width(q), None, "{q}");
        }
    }

    #[test]
    fn only_the_allowlist_is_shown() {
        for (mt, want) in [
            ("image/png", "image/png"),
            ("image/jpeg", "image/jpeg"),
            ("image/gif", "image/gif"),
            ("image/webp", "image/webp"),
            ("text/plain", "text/plain; charset=utf-8"),
            ("TEXT/PLAIN; charset=utf-16", "text/plain; charset=utf-8"),
        ] {
            assert_eq!(served_type(mt), (want, true), "{mt}");
        }
        // a PDF is a download: the sandbox CSP breaks the inline viewer
        for mt in [
            "application/pdf",
            "image/svg+xml",
            "text/html",
            "application/xml",
            "application/javascript",
            "application/zip",
            "image/heic",
            "",
            "nonsense",
        ] {
            assert_eq!(served_type(mt), ("application/octet-stream", false), "{mt}");
        }
        // text that is really markup, by its name, is a download
        for n in ["x.svg", "x.HTML", "dir/x.js"] {
            assert!(markup_name(n), "{n}");
        }
        for n in ["x.txt", "x", "svg", "a.svg.txt", ""] {
            assert!(!markup_name(n), "{n}");
        }
    }

    #[test]
    fn names_are_one_safe_ascii_header_value() {
        assert_eq!(
            content_disposition(false, "wiring.pdf"),
            "attachment; filename=\"wiring.pdf\""
        );
        // quotes and percent signs cannot end the quoted string
        let d = content_disposition(true, "a\"b%c.txt");
        assert_eq!(
            d,
            "inline; filename=\"a_b_c.txt\"; filename*=UTF-8''a%22b%25c.txt"
        );
        // a backslash is a path separator: only the last part is kept, so it
        // never reaches the quoted string at all
        let d = content_disposition(true, "a\"b\\c.txt");
        assert_eq!(d, "inline; filename=\"c.txt\"");
        assert!(!d.contains('\\'), "{d:?}");
        // CR and LF cannot end the header or start another
        let d = content_disposition(false, "x.txt\r\nSet-Cookie: a=b");
        assert!(!d.contains('\r') && !d.contains('\n'), "{d:?}");
        assert!(
            d.starts_with("attachment; filename=\"x.txtSet-Cookie: a=b\""),
            "{d}"
        );
        assert!(HeaderValue::from_str(&d).is_ok());
        // unicode goes to filename* as UTF-8, the plain name is ASCII
        let d = content_disposition(false, "r\u{e9}sum\u{e9} \u{65e5}\u{672c}.pdf");
        assert_eq!(
            d,
            "attachment; filename=\"r_sum_ __.pdf\"; filename*=UTF-8''r%C3%A9sum%C3%A9%20%E6%97%A5%E6%9C%AC.pdf"
        );
        assert!(d.is_ascii());
        // direction overrides and zero-width marks are dropped, not sent
        let d = content_disposition(false, "evil\u{202E}fdp.exe\u{200B}");
        assert!(!d.contains("%E2%80"), "{d}");
        assert!(d.contains("filename=\"evilfdp.exe\""), "{d}");
        // path parts, dots and nothing
        assert!(content_disposition(false, "../../etc/passwd").contains("filename=\"passwd\""));
        assert!(content_disposition(false, "C:\\x\\y.txt").contains("filename=\"y.txt\""));
        for n in ["", "..", ".", "/", "\r\n"] {
            assert!(
                content_disposition(false, n).contains("filename=\"file\""),
                "{n:?}"
            );
        }
        // long names are cut by characters, never in the middle of one
        let long = "\u{e9}".repeat(500);
        let d = content_disposition(false, &long);
        assert!(d.is_ascii() && d.len() < 1000, "{}", d.len());
    }
}
