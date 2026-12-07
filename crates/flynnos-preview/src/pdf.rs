//! PDF previews with pdfium (F-024): page count, the first page rendered as
//! a PNG thumbnail, and the text of the first pages (capped). pdfium is
//! loaded and initialised before the jail closes; the document is opened
//! from memory afterwards, so the jailed worker never opens a path. JS and
//! forms are never run (pdfium-render does not enable them).

use crate::b64;
use pdfium_render::prelude::*;
use serde_json::{Value, json};
use std::fs::File;
use std::io::Read;

/// The largest PDF previewed (it is read into memory).
pub const MAX_PDF_BYTES: u64 = 128 * 1024 * 1024;
/// Longest side of the first-page thumbnail, in pixels.
pub const THUMB_MAX: i32 = 256;
/// Pages whose text is extracted, and the text cap in bytes.
pub const TEXT_PAGES: i32 = 20;
pub const TEXT_MAX: usize = 64 * 1024;

/// pdfium, bound and initialised.
pub struct Bound(Pdfium);

/// Load libpdfium from `path` and initialise it. Call before the jail.
pub fn bind(path: &str) -> Result<Bound, String> {
    let b = Pdfium::bind_to_library(path).map_err(|e| format!("cannot load pdfium: {e}"))?;
    Ok(Bound(Pdfium::new(b)))
}

fn refused(m: impl Into<String>) -> Value {
    json!({"kind": "pdf_refused", "reason": m.into()})
}

pub fn preview(b: &Bound, blob: File) -> Value {
    let mut bytes = Vec::new();
    if let Err(e) = blob.take(MAX_PDF_BYTES + 1).read_to_end(&mut bytes) {
        return refused(format!("read failed: {e}"));
    }
    if bytes.len() as u64 > MAX_PDF_BYTES {
        return refused(format!("over {MAX_PDF_BYTES} bytes"));
    }
    let doc = match b.0.load_pdf_from_byte_slice(&bytes, None) {
        Ok(d) => d,
        Err(PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::PasswordError)) => {
            return refused("encrypted (password protected)");
        }
        Err(e) => return refused(format!("not a readable PDF: {e}")),
    };
    let pages = doc.pages();
    let count = pages.len();
    let mut out = json!({"kind": "pdf", "pages": count});
    if count == 0 {
        return out;
    }
    match pages.first() {
        Ok(p) => {
            // scaled so the longer side is THUMB_MAX (small pages grow)
            let cfg = PdfRenderConfig::new()
                .set_target_width(THUMB_MAX)
                .set_maximum_width(THUMB_MAX)
                .set_maximum_height(THUMB_MAX);
            match p.render_with_config(&cfg) {
                Ok(bm) => {
                    let (w, h) = (bm.width().max(0) as u32, bm.height().max(0) as u32);
                    match image::RgbaImage::from_raw(w, h, bm.as_rgba_bytes()) {
                        Some(img) => {
                            let mut png = Vec::new();
                            if image::DynamicImage::ImageRgba8(img)
                                .write_to(
                                    &mut std::io::Cursor::new(&mut png),
                                    image::ImageFormat::Png,
                                )
                                .is_ok()
                            {
                                out["width"] = json!(w);
                                out["height"] = json!(h);
                                out["png"] = json!(b64::encode(&png));
                            }
                        }
                        None => out["render_error"] = json!("bitmap size mismatch"),
                    }
                }
                Err(e) => out["render_error"] = json!(e.to_string()),
            }
        }
        Err(e) => out["render_error"] = json!(e.to_string()),
    }
    let mut text = String::new();
    let mut truncated = count > TEXT_PAGES;
    for i in 0..count.min(TEXT_PAGES) {
        let Ok(p) = pages.get(i) else { continue };
        let Ok(t) = p.text() else { continue };
        if !text.is_empty() {
            text.push('\u{c}');
        }
        text.push_str(&lines(&t.all()));
        if text.len() > TEXT_MAX {
            let mut cut = TEXT_MAX;
            while !text.is_char_boundary(cut) {
                cut -= 1;
            }
            text.truncate(cut);
            truncated = true;
            break;
        }
    }
    out["text"] = json!(text);
    out["text_truncated"] = json!(truncated);
    out
}

/// pdfium ends lines with CR LF (or a bare CR): plain newlines, so no
/// carriage return reaches a screen as a replacement character.
fn lines(t: &str) -> String {
    t.replace("\r\n", "\n").replace('\r', "\n")
}

/// The most text the viewer's whole-document text job returns, in bytes.
pub const DOC_TEXT_MAX: usize = 1024 * 1024;
/// The most pages whose text that job reads.
pub const DOC_TEXT_PAGES: i32 = 2000;

fn load<'a>(b: &'a Bound, bytes: &'a [u8]) -> Result<PdfDocument<'a>, Value> {
    match b.0.load_pdf_from_byte_slice(bytes, None) {
        Ok(d) => Ok(d),
        Err(PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::PasswordError)) => {
            Err(refused("encrypted (password protected)"))
        }
        Err(e) => Err(refused(format!("not a readable PDF: {e}"))),
    }
}

fn read_all(blob: File) -> Result<Vec<u8>, Value> {
    let mut bytes = Vec::new();
    if let Err(e) = blob.take(MAX_PDF_BYTES + 1).read_to_end(&mut bytes) {
        return Err(refused(format!("read failed: {e}")));
    }
    if bytes.len() as u64 > MAX_PDF_BYTES {
        return Err(refused(format!("over {MAX_PDF_BYTES} bytes")));
    }
    Ok(bytes)
}

fn cut(text: &mut String, max: usize) -> bool {
    if text.len() <= max {
        return false;
    }
    let mut at = max;
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    text.truncate(at);
    true
}

/// The viewer's page job: page `n` (from 1) rendered `width` pixels wide
/// (at most [`crate::job::MAX_HEIGHT`] tall), with that page's text.
pub fn page(b: &Bound, blob: File, n: u32, width: u32) -> Value {
    let bytes = match read_all(blob) {
        Ok(x) => x,
        Err(v) => return v,
    };
    let doc = match load(b, &bytes) {
        Ok(d) => d,
        Err(v) => return v,
    };
    let pages = doc.pages();
    let count = pages.len();
    let idx = i32::try_from(n).unwrap_or(i32::MAX).saturating_sub(1);
    if n == 0 || idx >= count {
        return json!({"kind": "error", "reason": format!("page {n} of {count}")});
    }
    let p = match pages.get(idx) {
        Ok(p) => p,
        Err(e) => return refused(format!("page {n}: {e}")),
    };
    let w = i32::try_from(width.min(crate::job::MAX_WIDTH)).unwrap_or(256);
    let cfg = PdfRenderConfig::new()
        .set_target_width(w)
        .set_maximum_width(w)
        .set_maximum_height(crate::job::MAX_HEIGHT as i32);
    let mut out = json!({"kind": "page", "page": n, "pages": count});
    match p.render_with_config(&cfg) {
        Ok(bm) => {
            let (w, h) = (bm.width().max(0) as u32, bm.height().max(0) as u32);
            match image::RgbaImage::from_raw(w, h, bm.as_rgba_bytes()) {
                Some(img) => {
                    let mut png = Vec::new();
                    if image::DynamicImage::ImageRgba8(img)
                        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
                        .is_ok()
                    {
                        out["width"] = json!(w);
                        out["height"] = json!(h);
                        out["png"] = json!(b64::encode(&png));
                    }
                }
                None => out["render_error"] = json!("bitmap size mismatch"),
            }
        }
        Err(e) => out["render_error"] = json!(e.to_string()),
    }
    if let Ok(t) = p.text() {
        let mut text = lines(&t.all());
        let truncated = cut(&mut text, TEXT_MAX);
        out["text"] = json!(text);
        out["text_truncated"] = json!(truncated);
    }
    out
}

/// The viewer's text job: each page's text (for search), at most
/// [`DOC_TEXT_PAGES`] pages and [`DOC_TEXT_MAX`] bytes in all.
pub fn text(b: &Bound, blob: File) -> Value {
    let bytes = match read_all(blob) {
        Ok(x) => x,
        Err(v) => return v,
    };
    let doc = match load(b, &bytes) {
        Ok(d) => d,
        Err(v) => return v,
    };
    let pages = doc.pages();
    let count = pages.len();
    let mut texts = Vec::new();
    let mut used = 0usize;
    let mut truncated = count > DOC_TEXT_PAGES;
    for i in 0..count.min(DOC_TEXT_PAGES) {
        let mut t = match pages.get(i) {
            Ok(p) => p.text().map(|t| lines(&t.all())).unwrap_or_default(),
            Err(_) => String::new(),
        };
        if cut(&mut t, DOC_TEXT_MAX.saturating_sub(used)) {
            texts.push(t);
            truncated = true;
            break;
        }
        used += t.len();
        texts.push(t);
    }
    json!({"kind": "pdf_text", "pages": count, "texts": texts, "truncated": truncated})
}
