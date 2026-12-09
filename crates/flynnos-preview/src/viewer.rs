//! The viewer service (F-024, phase 1): what GRID renders on demand for the
//! shared viewer. Every decoder runs in the jailed worker; results are cached
//! by (blob hash, media type, page, width, deriver version, pdfium id), like
//! the preview cache.
//!
//! - **PDF:** page N at a width (pdfium), with that page's text; the text of
//!   every page, for search.
//! - **Images:** the image scaled to a width (EXIF and other metadata gone).
//! - **Text and Markdown:** read here without the worker: the bytes are only
//!   checked to be UTF-8 and cleaned of control, bidi and invisible
//!   characters (no decoder runs on them).
//! - **HTML:** turned into sanitised Markdown in the worker
//!   ([`crate::html`]); it is never shown live.
//!
//! **Where the worker runs.** On a box with the preview service (ARCADE:
//! `flynnos-previewd`, its own user, socket
//! [`crate::client::DEFAULT_SOCKET`]) every job goes to it through
//! [`crate::client::PreviewClient::job`], with the service's pdfium. Without
//! one (a dev box), the `flynnos-preview` worker beside this program runs
//! the job directly. Either way through [`Viewer::job`] and the cache.
//!
//! The sniffed media type decides what a file is; the attachment's filename
//! only tells plain text from Markdown and HTML (sniffing calls all three
//! `text/plain`).

use crate::{Cache, Job, Outcome, Worker, validate};
use serde_json::{Value, json};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

/// The most text the viewer shows or edits, in bytes.
pub const MAX_TEXT: usize = 1024 * 1024;
/// Widths are rounded up to a multiple of this (so the cache stays small).
pub const WIDTH_STEP: u32 = 64;

/// What the viewer makes of a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Pdf,
    Image,
    Text,
    Markdown,
    Html,
    /// Nothing to show but the facts (size, type).
    Other,
}

impl Format {
    pub fn name(self) -> &'static str {
        match self {
            Format::Pdf => "pdf",
            Format::Image => "image",
            Format::Text => "text",
            Format::Markdown => "markdown",
            Format::Html => "html",
            Format::Other => "other",
        }
    }

    /// Whether the viewer can save an edit of it (phase 1: text only).
    pub fn editable(self) -> bool {
        matches!(self, Format::Text | Format::Markdown)
    }
}

/// The format of a blob of sniffed type `media`, attached as `filename`.
pub fn format_of(media: &str, filename: Option<&str>) -> Format {
    match media {
        "application/pdf" => Format::Pdf,
        "image/jpeg" | "image/png" | "image/gif" | "image/webp" => Format::Image,
        "text/plain" => {
            let ext = filename
                .and_then(|f| f.rsplit_once('.'))
                .map(|(_, e)| e.to_ascii_lowercase());
            match ext.as_deref() {
                Some("md" | "markdown" | "mdown" | "mkd") => Format::Markdown,
                Some("html" | "htm" | "xhtml") => Format::Html,
                _ => Format::Text,
            }
        }
        _ => Format::Other,
    }
}

/// A requested width rounded up to [`WIDTH_STEP`], within
/// 1..=[`crate::job::MAX_WIDTH`].
pub fn bucket_width(w: u32) -> u32 {
    w.clamp(1, crate::job::MAX_WIDTH)
        .div_ceil(WIDTH_STEP)
        .saturating_mul(WIDTH_STEP)
        .min(crate::job::MAX_WIDTH)
}

/// The viewer service: the worker (when this box has one that can run) and
/// the cache.
#[derive(Debug, Clone)]
pub struct Viewer {
    /// The preview service, and the pdfium build it last said it runs
    /// (asked again on every cache miss). When set, it is the only way jobs
    /// run: never the local worker.
    pub service: Option<(
        crate::client::PreviewClient,
        std::sync::Arc<std::sync::Mutex<Option<String>>>,
    )>,
    pub worker: Option<Worker>,
    /// Why there is no worker, for the "can't render here" message.
    pub no_worker: String,
    pub cache: Cache,
}

fn failed(m: impl Into<String>) -> Outcome {
    Outcome::Failed { reason: m.into() }
}

impl Viewer {
    /// A viewer with this worker (or none) caching under `cache_dir`.
    pub fn new(worker: Option<Worker>, cache_dir: impl Into<PathBuf>) -> Viewer {
        Viewer {
            no_worker: if worker.is_some() {
                String::new()
            } else {
                "no preview worker is installed beside this server".into()
            },
            worker,
            service: None,
            cache: Cache::new(cache_dir),
        }
    }

    /// Run every job through this preview service (it says which pdfium it
    /// runs). Refused, changing nothing, when the service does not answer.
    pub fn use_service(&mut self, client: crate::client::PreviewClient) -> Result<(), String> {
        let info = client.hello()?;
        self.service = Some((
            client,
            std::sync::Arc::new(std::sync::Mutex::new(info.pdfium_id)),
        ));
        self.no_worker.clear();
        Ok(())
    }

    /// Use this service; if it does not answer now, keep it anyway (each
    /// job asks it again) and run nothing else.
    pub fn service_or_closed(&mut self, client: crate::client::PreviewClient) {
        if let Err(e) = self.use_service(client.clone()) {
            self.service = Some((client, std::sync::Arc::new(std::sync::Mutex::new(None))));
            self.no_worker = format!("the preview service is not answering ({e})");
        }
        self.worker = None;
    }

    /// Can this viewer run jobs at all?
    pub fn can_run(&self) -> bool {
        self.service.is_some() || self.worker.is_some()
    }

    /// The cached result of `job` on `file` (the open blob), or have it made
    /// (by the service, else the local worker) and cache a final result.
    pub fn job(&self, file: File, blob: &flynnos_blobs::BlobId, media: &str, job: &Job) -> Outcome {
        if let Some((c, pid)) = &self.service {
            let known = pid.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if let Some(o) = self.cache.get_job(blob, media, known.as_deref(), job) {
                return o;
            }
            // a miss: ask the service which pdfium it runs now (it may have
            // restarted with another), so the answer is cached under it
            let now = match c.hello() {
                Ok(i) => i.pdfium_id,
                Err(m) => return failed(m),
            };
            *pid.lock().unwrap_or_else(|e| e.into_inner()) = now.clone();
            return self
                .cache
                .job_or_with(blob, media, now.as_deref(), job, || {
                    c.job(&file, media, job)
                });
        }
        match &self.worker {
            Some(w) => self.cache.job_or_run(w, file, blob, media, job),
            None => failed(self.no_worker.clone()),
        }
    }

    /// The installed viewer: the `flynnos-preview` worker beside the running
    /// program, and pdfium from `FLYNNOS_PDFIUM_LIB` or beside the program
    /// (`libpdfium.so`, `libpdfium.dylib`). Off on an OS where the worker
    /// cannot jail itself (it fails closed there): pages are then not
    /// rendered on this box, and say so.
    pub fn discover(cache_dir: impl Into<PathBuf>) -> Viewer {
        let mut v = Viewer::new(None, cache_dir);
        // the preview service, when this box runs one (ARCADE): then it is
        // the only way, even when it does not answer now (fail closed: never
        // the local, unpinned worker as flynnosd's own user)
        if cfg!(target_os = "linux") && Path::new(crate::client::DEFAULT_SOCKET).exists() {
            v.service_or_closed(crate::client::PreviewClient::system());
            return v;
        }
        if !cfg!(target_os = "linux") {
            v.no_worker =
                "pages are rendered on Linux only for now (the worker's jail); open it on ARCADE"
                    .into();
            return v;
        }
        let Some(mut w) = Worker::beside_current_exe() else {
            return v;
        };
        let lib = std::env::var_os("FLYNNOS_PDFIUM_LIB")
            .map(PathBuf::from)
            .or_else(|| {
                let exe = std::env::current_exe().ok()?;
                ["libpdfium.so", "libpdfium.dylib"]
                    .iter()
                    .map(|n| exe.with_file_name(n))
                    .find(|p| p.is_file())
            });
        if let Some(l) = lib {
            w.pdfium_id = pdfium_id(&l);
            w.pdfium = Some(l);
        }
        v.worker = Some(w);
        v.no_worker.clear();
        v
    }

    /// How many pages the file has, from the cached preview of a PDF (the
    /// worker runs once per file for it), 1 for an image.
    fn page_count(
        &self,
        open: &dyn Fn() -> std::io::Result<File>,
        blob: &flynnos_blobs::BlobId,
        media: &str,
    ) -> Result<u32, Outcome> {
        if format_of(media, None) == Format::Image {
            return Ok(1);
        }
        let file = open().map_err(|e| failed(format!("blob unreadable: {e}")))?;
        match self.job(file, blob, media, &Job::Preview) {
            Outcome::Done { result, .. } if result["kind"] == "pdf" => Ok(result["pages"]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(0)),
            o => Err(o),
        }
    }

    /// Page `page` (from 1) of a PDF or image, `width` pixels wide (rounded
    /// up to [`WIDTH_STEP`]). The page number is checked against the file's
    /// page count before a worker runs for it. `open` opens the stored blob
    /// (it is opened once per worker run).
    pub fn page(
        &self,
        open: &dyn Fn() -> std::io::Result<File>,
        blob: &flynnos_blobs::BlobId,
        media: &str,
        page: u32,
        width: u32,
    ) -> Outcome {
        if !matches!(format_of(media, None), Format::Pdf | Format::Image) {
            return failed(format!("{media} has no pages to render"));
        }
        if !self.can_run() {
            return failed(self.no_worker.clone());
        }
        let pages = match self.page_count(open, blob, media) {
            Ok(n) => n,
            Err(o) => return o,
        };
        if page == 0 || page > pages {
            return Outcome::Done {
                result: json!({"kind": "error", "reason": format!("page {page} of {pages}")}),
                jail: json!({"checked_before_render": true}),
            };
        }
        let job = Job::Page {
            page,
            width: bucket_width(width),
        };
        match open() {
            Ok(file) => self.job(file, blob, media, &job),
            Err(e) => failed(format!("blob unreadable: {e}")),
        }
    }

    /// The text: a PDF's pages (worker), HTML as sanitised Markdown
    /// (worker), plain text and Markdown as they are (here).
    pub fn text(
        &self,
        open: &dyn Fn() -> std::io::Result<File>,
        blob: &flynnos_blobs::BlobId,
        media: &str,
        format: Format,
    ) -> Outcome {
        let file = match open() {
            Ok(f) => f,
            Err(e) => return failed(format!("blob unreadable: {e}")),
        };
        match format {
            Format::Text | Format::Markdown => read_text(file, format),
            Format::Pdf | Format::Html => {
                if !self.can_run() {
                    return failed(self.no_worker.clone());
                }
                let job = Job::Text {
                    format: if format == Format::Html {
                        "html".into()
                    } else {
                        "plain".into()
                    },
                };
                self.job(file, blob, media, &job)
            }
            _ => failed(format!("{media} has no text to show")),
        }
    }
}

/// A text file as the viewer shows and edits it: UTF-8 (anything else is
/// refused, so a save never mangles it), cleaned for display, at most
/// [`MAX_TEXT`] bytes. `exact` says whether the text shown is byte for byte
/// the file (no character was replaced, nothing was cut): only then may it
/// be edited and saved.
pub fn read_text(file: File, format: Format) -> Outcome {
    let mut b = Vec::new();
    if let Err(e) = file.take(MAX_TEXT as u64 + 1).read_to_end(&mut b) {
        return failed(format!("read failed: {e}"));
    }
    let over = b.len() > MAX_TEXT;
    b.truncate(MAX_TEXT);
    let s = match std::str::from_utf8(&b) {
        Ok(s) => s,
        // a cut in the middle of a character is the cap's fault, not the file's
        Err(e) if over && e.error_len().is_none() => {
            std::str::from_utf8(&b[..e.valid_up_to()]).unwrap_or("")
        }
        Err(_) => {
            return Outcome::Done {
                result: json!({"kind": "error", "reason": "not UTF-8 text"}),
                jail: json!({"in_process": true}),
            };
        }
    };
    let (text, cut) = validate::clean_body(s, MAX_TEXT);
    let exact = !over && !cut && text == s;
    Outcome::Done {
        result: json!({"kind": "text", "format": format.name(), "text": text,
            "truncated": over || cut, "exact": exact}),
        jail: json!({"in_process": true}),
    }
}

/// What identifies a pdfium build in the cache key: the first 16 hex digits
/// of the library's SHA-256.
pub fn pdfium_id(lib: &Path) -> Option<String> {
    let b = std::fs::read(lib).ok()?;
    Some(format!(
        "pdfium-{}",
        &flynnos_blobs::BlobId::of(&b).hex()[..16]
    ))
}

/// The JSON a client sees for an outcome: the result, or `failed` with the
/// reason. Never the jail report (it is the server's business).
pub fn outcome_json(o: &Outcome) -> Value {
    match o {
        Outcome::Done { result, .. } => {
            let mut r = result.clone();
            if let Some(m) = r.as_object_mut() {
                m.remove("png");
            }
            r
        }
        Outcome::Failed { reason } => json!({"kind": "failed", "reason": reason}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_come_from_the_sniffed_type_and_the_name_only_splits_text() {
        assert_eq!(format_of("application/pdf", Some("x.md")), Format::Pdf);
        assert_eq!(format_of("text/plain", Some("Notes.MD")), Format::Markdown);
        assert_eq!(format_of("text/plain", Some("page.htm")), Format::Html);
        assert_eq!(format_of("text/plain", Some("log")), Format::Text);
        assert_eq!(format_of("application/zip", Some("a.md")), Format::Other);
        assert_eq!(format_of("image/webp", None), Format::Image);
    }

    #[test]
    fn widths_are_bucketed_and_capped() {
        assert_eq!(bucket_width(0), 64);
        assert_eq!(bucket_width(65), 128);
        assert_eq!(bucket_width(128), 128);
        assert_eq!(bucket_width(99_999), crate::job::MAX_WIDTH);
    }

    fn file(bytes: &[u8]) -> File {
        let d = std::env::temp_dir().join(format!(
            "flynnos-view-test-{}-{}",
            std::process::id(),
            bytes.len()
        ));
        std::fs::write(&d, bytes).unwrap();
        let f = File::open(&d).unwrap();
        let _ = std::fs::remove_file(&d);
        f
    }

    #[test]
    fn text_is_shown_cleaned_and_only_exact_text_is_editable() {
        let o = read_text(file(b"# Pump\n\nTurn it.\n"), Format::Markdown);
        let r = outcome_json(&o);
        assert_eq!(r["text"], "# Pump\n\nTurn it.\n");
        assert_eq!(r["exact"], true);
        let r = outcome_json(&read_text(
            file("a\u{202e}b\x1b[31m".as_bytes()),
            Format::Text,
        ));
        assert_eq!(r["text"], "a\u{fffd}b\u{fffd}[31m");
        assert_eq!(r["exact"], false);
        let r = outcome_json(&read_text(file(b"\xff\xfe bad"), Format::Text));
        assert_eq!(r["kind"], "error");
    }
}
