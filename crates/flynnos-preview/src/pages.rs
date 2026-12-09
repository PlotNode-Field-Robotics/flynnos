//! PDF page images for the Portal (FT-289): a typed front over
//! [`Viewer::page`], which already does the work through the jailed worker
//! (or the preview service) and caches each answer by (blob hash, media type,
//! page, width bucket, deriver version, pdfium id), with the viewer cache
//! trimmed to its size cap. No parser runs here: this module only checks the
//! request, calls the viewer, base64-decodes the PNG the viewer already
//! validated and carries the untrusted-content label.
//!
//! The worker protocol is unchanged (the `page` job and its cache key are the
//! same as before), so old cache entries and old callers keep working.

use crate::viewer::{Format, Viewer, bucket_width, format_of};
use crate::{Outcome, b64};
use flynnos_blobs::{BlobId, Origin};
use std::fs::File;

/// The most pages a request may name (a sanity bound before any worker runs;
/// the worker checks the real page count).
pub const MAX_PAGE: u32 = 20_000;

/// A page request, already bounded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageRequest {
    /// From 1.
    pub page: u32,
    /// Pixels, in `1..=MAX_WIDTH` and a multiple of the width step.
    pub width: u32,
}

impl PageRequest {
    /// Check `page` and round `width` up to the cache's step (so nearby
    /// widths share one cache entry).
    pub fn new(page: u32, width: u32) -> Result<PageRequest, PageError> {
        if page == 0 || page > MAX_PAGE {
            return Err(PageError::BadRequest(format!(
                "page must be 1 to {MAX_PAGE}"
            )));
        }
        if width == 0 {
            return Err(PageError::BadRequest("width must be at least 1".into()));
        }
        Ok(PageRequest {
            page,
            width: bucket_width(width),
        })
    }
}

/// One rendered page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageImage {
    pub png: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub page: u32,
    /// The document's page count.
    pub pages: u32,
    /// The page's text (PDF only), cut by the worker.
    pub text: Option<String>,
    /// Label of the image: the blob's own origin.
    pub origin: Origin,
    /// Label of `text`: PDF text is outside data unless the blob is `Own`.
    pub text_origin: Origin,
}

/// Why no page image came back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PageError {
    BadRequest(String),
    /// This type has no pages.
    NotPaged(String),
    /// No worker here, or it did not answer (not cached; ask again later).
    Unavailable(String),
    /// Page beyond the document.
    OutOfRange(String),
    /// The worker refused the file (encrypted, unreadable, too big).
    Refused(String),
}

impl std::fmt::Display for PageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PageError::BadRequest(m)
            | PageError::NotPaged(m)
            | PageError::Unavailable(m)
            | PageError::OutOfRange(m)
            | PageError::Refused(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for PageError {}

/// Page `req.page` of the PDF or image `blob` (sniffed type `media`), through
/// the viewer's jail and cache. `open` opens the stored blob.
pub fn render_page(
    viewer: &Viewer,
    open: &dyn Fn() -> std::io::Result<File>,
    blob: &BlobId,
    media: &str,
    req: PageRequest,
    origin: Origin,
) -> Result<PageImage, PageError> {
    if !matches!(format_of(media, None), Format::Pdf | Format::Image) {
        return Err(PageError::NotPaged(format!(
            "{media} has no pages to render"
        )));
    }
    let o = viewer.page(open, blob, media, req.page, req.width);
    from_outcome(o, req, origin)
}

/// Turn a viewer answer into a [`PageImage`] (split out so it can be tested
/// without a worker).
pub fn from_outcome(o: Outcome, req: PageRequest, origin: Origin) -> Result<PageImage, PageError> {
    let (result, jail) = match o {
        Outcome::Failed { reason } => return Err(PageError::Unavailable(reason)),
        Outcome::Done { result, jail } => (result, jail),
    };
    match result["kind"].as_str().unwrap_or("") {
        "page" | "image" => {}
        "error" => {
            let reason = result["reason"].as_str().unwrap_or("error").to_string();
            // Out of range only when the viewer's own page-count check said
            // so; any other worker error may be a passing fault (not cached).
            return Err(if jail["checked_before_render"] == true {
                PageError::OutOfRange(reason)
            } else {
                PageError::Unavailable(reason)
            });
        }
        "pdf_refused" | "image_refused" => {
            return Err(PageError::Refused(
                result["reason"].as_str().unwrap_or("refused").to_string(),
            ));
        }
        k => return Err(PageError::Unavailable(format!("no page image ({k})"))),
    }
    let num = |k: &str| result[k].as_u64().and_then(|n| u32::try_from(n).ok());
    let png = result["png"]
        .as_str()
        .and_then(b64::decode)
        .ok_or_else(|| PageError::Unavailable("the worker sent no image".into()))?;
    let (Some(width), Some(height)) = (num("width"), num("height")) else {
        return Err(PageError::Unavailable("the worker sent no size".into()));
    };
    let text = result["text"].as_str().map(str::to_string);
    let text_origin = if origin == Origin::Own {
        Origin::Own
    } else {
        Origin::PdfText
    };
    Ok(PageImage {
        png,
        width,
        height,
        page: num("page").unwrap_or(req.page),
        pages: num("pages").unwrap_or(1),
        text,
        origin,
        text_origin,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn done(v: serde_json::Value) -> Outcome {
        Outcome::Done {
            result: v,
            jail: json!({}),
        }
    }

    #[test]
    fn requests_are_bounded_and_widths_bucketed() {
        assert!(matches!(
            PageRequest::new(0, 800),
            Err(PageError::BadRequest(_))
        ));
        assert!(matches!(
            PageRequest::new(MAX_PAGE + 1, 800),
            Err(PageError::BadRequest(_))
        ));
        assert!(matches!(
            PageRequest::new(1, 0),
            Err(PageError::BadRequest(_))
        ));
        let r = PageRequest::new(3, 801).unwrap();
        assert_eq!((r.page, r.width), (3, 832));
        assert_eq!(
            PageRequest::new(1, 1_000_000).unwrap().width,
            crate::job::MAX_WIDTH
        );
        // widths in one step share one cache key
        assert_eq!(
            PageRequest::new(1, 770).unwrap(),
            PageRequest::new(1, 832).unwrap()
        );
    }

    #[test]
    fn a_page_answer_becomes_an_image_with_labels() {
        let req = PageRequest::new(2, 640).unwrap();
        let png = vec![1u8, 2, 3, 4];
        let o = done(
            json!({"kind":"page","page":2,"pages":200,"width":640,"height":900,
            "png": b64::encode(&png), "text":"hello"}),
        );
        let p = from_outcome(o, req, Origin::Outside).unwrap();
        assert_eq!((p.page, p.pages, p.width, p.height), (2, 200, 640, 900));
        assert_eq!(p.png, png);
        assert_eq!(p.text.as_deref(), Some("hello"));
        assert_eq!(
            (p.origin, p.text_origin),
            (Origin::Outside, Origin::PdfText)
        );
        let o = done(json!({"kind":"page","page":1,"pages":1,"width":1,"height":1,"png":"AAAA"}));
        let p = from_outcome(o, req, Origin::Own).unwrap();
        assert_eq!(p.text_origin, Origin::Own);
    }

    #[test]
    fn failures_map_to_typed_errors() {
        let req = PageRequest::new(9, 640).unwrap();
        let e = from_outcome(
            Outcome::Failed {
                reason: "busy".into(),
            },
            req,
            Origin::Outside,
        );
        assert_eq!(e, Err(PageError::Unavailable("busy".into())));
        // the viewer's own page-count check: out of range
        let e = from_outcome(
            Outcome::Done {
                result: json!({"kind":"error","reason":"page 9 of 3"}),
                jail: json!({"checked_before_render": true}),
            },
            req,
            Origin::Outside,
        );
        assert_eq!(e, Err(PageError::OutOfRange("page 9 of 3".into())));
        // any other worker error is not a range answer
        let e = from_outcome(
            done(json!({"kind":"error","reason":"decoder fault"})),
            req,
            Origin::Outside,
        );
        assert_eq!(e, Err(PageError::Unavailable("decoder fault".into())));
        let e = from_outcome(
            done(json!({"kind":"pdf_refused","reason":"encrypted (password protected)"})),
            req,
            Origin::Outside,
        );
        assert!(matches!(e, Err(PageError::Refused(_))));
        let e = from_outcome(
            done(json!({"kind":"page","page":9,"pages":9})),
            req,
            Origin::Outside,
        );
        assert!(matches!(e, Err(PageError::Unavailable(_))));
    }

    #[test]
    fn no_worker_and_non_paged_types_are_refused_before_any_run() {
        let dir = std::env::temp_dir().join(format!("flynnos-pages-{}", std::process::id()));
        let v = Viewer::new(None, &dir);
        let blob = BlobId::of(b"x");
        let open = || -> std::io::Result<File> { panic!("must not open") };
        let req = PageRequest::new(1, 640).unwrap();
        let e = render_page(&v, &open, &blob, "application/zip", req, Origin::Outside);
        assert!(matches!(e, Err(PageError::NotPaged(_))));
        let e = render_page(&v, &open, &blob, "application/pdf", req, Origin::Outside);
        assert!(matches!(e, Err(PageError::Unavailable(_))));
    }
}
