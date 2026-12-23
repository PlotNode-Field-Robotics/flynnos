//! The shared viewer on the MCP surface (F-024 phase 1, #209). No new tool:
//!
//! - `get {ids:["@view/sha256:<hex>"]}`: what a stored file is (format,
//!   size, pages), the items it is attached to, and its text where it has
//!   some (plain text and Markdown as they are, HTML as sanitised Markdown,
//!   a PDF's first pages);
//! - `@view/sha256:<hex>/page/N`: page N's text and the URI of its picture;
//! - `@view/sha256:<hex>/text`: all the text (a PDF page by page), for
//!   search;
//! - `resources/read flynn://view/sha256:<hex>/page/N?width=W`: page N as a
//!   PNG, W pixels wide (rounded up to 64, at most 2048);
//! - an edit is `upload` of the new version and then the plan op `revise`
//!   (tagged with the hash the edit started from; refused if it changed).
//!
//! Every page and every HTML or PDF text is made by the jailed preview
//! worker (`flynnos-preview`) and cached by (hash, page, width, deriver
//! version); plain text and Markdown are only checked to be UTF-8 and
//! cleaned. Only blobs this ledger recorded are shown, with the read scope.

use crate::blobs::ReadErr;
use crate::core::{Core, Ident};
use flynnos_items::model::{ATTACHMENT, id_of_ref};
use flynnos_preview::Outcome;
use flynnos_preview::viewer::{Format, format_of, outcome_json};
use serde_json::{Value, json};

/// The registry's name in `get`.
pub const REGISTRY: &str = "@view";

/// What one `@view` id asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    Info,
    Page(u32),
    Text,
}

/// The form of an `@view` id, for an answer to one that does not parse.
pub const FORM: &str = "an @view id is @view/sha256:<64 hex>, then nothing, /text or /page/N (N from 1); blob:sha256:<hex> and flynn://blob/sha256:<hex> work after @view/ too";

/// Parse `@view/sha256:<hex>[/page/N | /text]`. The blob id as other
/// answers name it (`blob:sha256:<hex>`, `flynn://blob/sha256:<hex>`) or the
/// bare hex work after `@view/` too, in either case (FT-650).
pub fn parse_id(id: &str) -> Option<(String, Ask)> {
    let rest = id.strip_prefix("@view/")?;
    let rest = ["flynn://blob/sha256:", "blob:sha256:", "sha256:"]
        .iter()
        .find_map(|p| rest.strip_prefix(p))
        .unwrap_or(rest);
    let (hex, tail) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let hex = hex.to_ascii_lowercase();
    let ask = match tail {
        "" => Ask::Info,
        "/text" => Ask::Text,
        t => {
            let n: u32 = t.strip_prefix("/page/")?.parse().ok()?;
            if n == 0 {
                return None;
            }
            Ask::Page(n)
        }
    };
    Some((hex, ask))
}

/// Parse `flynn://view/sha256:<hex>/page/N[?width=W]`.
pub fn parse_page_uri(uri: &str) -> Option<(String, u32, u32)> {
    let rest = uri.strip_prefix("flynn://view/")?;
    let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
    let (hex, Ask::Page(n)) = parse_id(&format!("@view/{path}"))? else {
        return None;
    };
    let mut width = 1024;
    for kv in query.split('&').filter(|s| !s.is_empty()) {
        match kv.split_once('=') {
            Some(("width", w)) => width = w.parse().ok().filter(|w| *w > 0)?,
            _ => return None,
        }
    }
    Some((hex, n, width))
}

/// The most `@view` ids one `get` reads (each may run the worker).
pub const VIEW_IDS_PER_GET: usize = 3;

/// The answer for a `@view` id over [`VIEW_IDS_PER_GET`] in one call.
pub fn busy_item(id: &str) -> Value {
    json!({"id": id, "kind": "registry", "fields": {"busy": true,
        "reason": format!("at most {VIEW_IDS_PER_GET} @view ids per get; ask again for this one")}})
}

/// The URI template of a page picture.
pub const PAGE_TEMPLATE: &str = "flynn://view/sha256:{hash}/page/{page}{?width}";

/// The URI of page `n` at `width`.
pub fn page_uri(hex: &str, n: u32, width: u32) -> String {
    format!("flynn://view/sha256:{hex}/page/{n}?width={width}")
}

/// One attachment of a blob: the item, the link and its filename.
struct Attached {
    item: String,
    lk: String,
    filename: Option<String>,
}

impl<S: disc::Store> Core<S>
where
    S::Error: std::fmt::Debug,
{
    /// The blob's record and its live attachments, if this ledger has it.
    fn view_record(&self, hex: &str) -> Option<(u64, String, Vec<Attached>)> {
        self.store.read(|v, _| {
            let b = v.blobs.get(hex)?;
            let mut on = Vec::new();
            for r in v.links.records() {
                let flynnos_links::Ref::Blob(h) = &r.to else {
                    continue;
                };
                if h != hex || r.ty != ATTACHMENT || !r.live() {
                    continue;
                }
                let item = id_of_ref(&r.from)
                    .map(|id| crate::core::id_str(self, v, id))
                    .unwrap_or_else(|| r.from.to_string());
                on.push(Attached {
                    item,
                    lk: r.display(),
                    filename: r
                        .meta
                        .as_ref()
                        .and_then(|m| m["filename"].as_str())
                        .map(str::to_owned),
                });
            }
            Some((b.size, b.mime.clone(), on))
        })
    }

    /// The stored blob's path, after checking once that its bytes still
    /// hash to its name (nothing is rendered or cached from damaged bytes).
    fn checked_blob_path(&self, hex: &str) -> Result<std::path::PathBuf, String> {
        let up = self
            .uploads
            .as_ref()
            .ok_or("this server has no blob store")?;
        let id: flynnos_blobs::BlobId = format!("sha256:{hex}")
            .parse()
            .map_err(|_| "not a blob id".to_string())?;
        let p = flynnos_blobs::BlobStore::path_in(&up.dir, &id);
        let f = crate::blobs::open_nofollow(&p).map_err(|_| "the stored bytes are missing")?;
        if !f.metadata().is_ok_and(|m| m.is_file()) {
            return Err("the stored bytes are missing".into());
        }
        let (got, _, _) = crate::blobs::digest(f, u64::MAX)
            .map_err(|e| format!("the stored bytes cannot be read: {e}"))?;
        if got != hex {
            return Err("the stored bytes do not match their hash".into());
        }
        Ok(p)
    }

    /// Run a viewer job on a recorded blob. Every caller (`get @view`,
    /// `resources/read`) takes one of the process's read slots first and
    /// gives up after [`crate::blobs::READ_WAIT`]; the worker's own gate has
    /// a deadline too, so nothing queues without end.
    fn view_outcome(
        &self,
        hex: &str,
        run: impl FnOnce(
            &flynnos_preview::viewer::Viewer,
            &dyn Fn() -> std::io::Result<std::fs::File>,
            &flynnos_blobs::BlobId,
        ) -> Outcome,
    ) -> Outcome {
        // text and page pictures alike, cached ones too
        if let Some(reason) = self.forgotten_note(hex) {
            return Outcome::Failed { reason };
        }
        let Some(viewer) = self.viewer.as_ref() else {
            return Outcome::Failed {
                reason: "this server has no viewer (no blob store)".into(),
            };
        };
        let Ok(id) = format!("sha256:{hex}").parse::<flynnos_blobs::BlobId>() else {
            return Outcome::Failed {
                reason: "not a blob id".into(),
            };
        };
        let Some(_slot) = crate::blobs::ReadSlot::acquire(crate::blobs::READ_WAIT) else {
            return Outcome::Failed {
                reason: flynnos_preview::BUSY.into(),
            };
        };
        let path = match self.checked_blob_path(hex) {
            Ok(p) => p,
            Err(m) => return Outcome::Failed { reason: m },
        };
        let open = move || crate::blobs::open_nofollow(&path);
        run(viewer, &open, &id)
    }

    /// `get @view/...`: the registry item, or None for an id that is not a
    /// blob this ledger recorded.
    pub(crate) fn view_registry(&self, id: &str, max_bytes: usize) -> Option<Value> {
        let Some((hex, ask)) = parse_id(id) else {
            // say what the form is, instead of a not_found that points at find
            return Some(json!({"id": id, "kind": "registry",
                "fields": {"view": {"kind": "error", "reason": FORM}}}));
        };
        let (size, media, on) = self.view_record(&hex)?;
        if let Some(note) = self.forgotten_note(&hex) {
            let at = self.store.read(|v, _| v.forgotten_at(&hex));
            return Some(json!({"id": id, "kind": "registry", "fields": {
                "blob": format!("blob:sha256:{hex}"),
                "forgotten": {"at": at},
                "view": {"kind": "error", "reason": note},
            }}));
        }
        let filename = on.iter().find_map(|a| a.filename.clone());
        let format = format_of(&media, filename.as_deref());
        let mut f = json!({
            "blob": format!("blob:sha256:{hex}"),
            "media": media,
            "size": size,
            "format": format.name(),
            "filename": filename,
            "attached": on.iter().map(|a| json!({"id": a.item, "lk": a.lk, "filename": a.filename})).collect::<Vec<_>>(),
            "bytes": crate::blobs::blob_uri(&hex),
        });
        if let Some(v) = &self.viewer
            && !v.no_worker.is_empty()
            && matches!(format, Format::Pdf | Format::Image | Format::Html)
        {
            f["renders"] = json!(false);
            f["renders_note"] = json!(v.no_worker);
        }
        // the text budget: what is left of max_bytes after the facts
        let budget = max_bytes
            .saturating_sub(crate::core::size_of(&f) + 400)
            .max(256);
        match (ask, format) {
            (Ask::Info, Format::Pdf) => {
                // the preview job: page count and the first pages' text
                let o = self.view_outcome(&hex, |vw, open, id| match open() {
                    Ok(file) => vw.job(file, id, &media, &flynnos_preview::Job::Preview),
                    Err(e) => Outcome::Failed {
                        reason: format!("blob unreadable: {e}"),
                    },
                });
                let r = outcome_json(&o);
                f["pages"] = r["pages"].clone();
                put_text(&mut f, &r, budget);
                // the text here is the preview of the first pages, never the
                // whole file (FT-1051)
                if f.get("text").is_some() {
                    f["text_is"] = json!("a preview of the first pages, not the whole text");
                    let budget_cut = f["text_more"]
                        .as_str()
                        .is_some_and(|m| m.contains("max_bytes"));
                    f["text_more"] = json!(format!(
                        "all the text: get @view/sha256:{hex}/text; one page: get @view/sha256:{hex}/page/N{}",
                        if budget_cut {
                            "; more of the preview: a larger max_bytes"
                        } else {
                            ""
                        }
                    ));
                }
                f["page"] = json!(page_uri(&hex, 1, 1024));
                if r["kind"] != "pdf" {
                    f["view"] = r;
                }
            }
            (Ask::Info, Format::Image) => {
                f["pages"] = json!(1);
                f["page"] = json!(page_uri(&hex, 1, 1024));
            }
            (Ask::Info | Ask::Text, Format::Text | Format::Markdown | Format::Html) => {
                let o = self.view_outcome(&hex, |vw, open, id| vw.text(open, id, &media, format));
                let r = outcome_json(&o);
                put_text(&mut f, &r, budget);
                if format.editable() {
                    let exact = r["exact"] == true;
                    f["editable"] = json!(exact);
                    f["edit"] = json!(if exact {
                        "upload the new text, then plan {\"op\":\"revise\",\"link\":LK,\"from\":blob,\"blob\":the new blob}; refused if the file changed"
                    } else {
                        "not editable here: it has characters the viewer cannot show exactly, or is over 1 MiB"
                    });
                }
                if r["kind"] != "text" {
                    f["view"] = r;
                }
            }
            (Ask::Text, Format::Pdf) => {
                let o = self.view_outcome(&hex, |vw, open, id| vw.text(open, id, &media, format));
                let mut r = outcome_json(&o);
                // page by page, cut to the budget
                // pages past the budget are left out and counted, never sent
                // as empty strings that read as blank pages (FT-1051)
                let mut last_cut = false;
                if let Some(list) = r["texts"].as_array_mut() {
                    let total = list.len();
                    let mut left = budget;
                    let mut keep = 0;
                    for t in list.iter_mut() {
                        let s = t.as_str().unwrap_or("").to_owned();
                        // as sent: quotes and escapes count
                        let sent = json!(s).to_string().len() + 1;
                        if sent <= left {
                            left -= sent;
                            keep += 1;
                            continue;
                        }
                        // the first page that does not fit: its start, if
                        // there is room for some of it
                        if left > 64 {
                            // shrink until it fits as sent (escapes grow)
                            let mut room = left - 64;
                            let mut s2 = cut_to(&s, room).0;
                            while json!(s2).to_string().len() > left - 64 && room > 0 {
                                room = room.saturating_sub((room / 4).max(1));
                                s2 = cut_to(&s, room).0;
                            }
                            *t = json!(s2);
                            keep += 1;
                            last_cut = true;
                        }
                        break;
                    }
                    list.truncate(keep);
                    if keep < total || last_cut {
                        r["truncated"] = json!(true);
                        r["pages_shown"] = json!(keep);
                        r["pages_total"] = json!(total);
                        r["more"] = json!(format!(
                            "page N whole: get @view/sha256:{hex}/page/N; or a larger max_bytes"
                        ));
                    }
                }
                if last_cut {
                    r["last_page_cut"] = json!(true);
                }
                f["view"] = r;
            }
            (Ask::Page(n), Format::Pdf | Format::Image) => {
                let o = self.view_outcome(&hex, |vw, open, id| vw.page(open, id, &media, n, 64));
                let mut r = outcome_json(&o);
                for k in ["width", "height"] {
                    if let Some(m) = r.as_object_mut() {
                        m.remove(k);
                    }
                }
                if r["kind"] == "page" {
                    f["page"] = json!(page_uri(&hex, n, 1024));
                }
                let mut t = r.clone();
                put_text(&mut t, &r, budget);
                f["view"] = t;
            }
            (Ask::Info, Format::Other) => {}
            (Ask::Page(_), _) => {
                f["view"] = json!({"kind": "error", "reason": format!("a {} file has no pages", format.name())});
            }
            (Ask::Text, _) => {
                f["view"] = json!({"kind": "error", "reason": format!("a {} file has no text", format.name())});
            }
        }
        Some(json!({"id": id, "kind": "registry", "fields": f}))
    }

    /// `resources/read` of a page picture: (`image/png`, bytes).
    pub fn read_view_page(&self, uri: &str, who: &Ident) -> Result<(String, Vec<u8>), ReadErr> {
        if who.missing_scope(false).is_some() {
            return Err(ReadErr::NotPermitted);
        }
        let (hex, n, width) = parse_page_uri(uri).ok_or(ReadErr::NotFound)?;
        let (_, media, _) = self.view_record(&hex).ok_or(ReadErr::NotFound)?;
        let o = self.view_outcome(&hex, |vw, open, id| vw.page(open, id, &media, n, width));
        match (&o, o.thumbnail_png()) {
            (Outcome::Done { result, .. }, Some(png)) if result["kind"] == "page" => {
                Ok(("image/png".into(), png))
            }
            (Outcome::Done { result, .. }, _) => Err(ReadErr::Unavailable(format!(
                "no picture of page {n}: {}",
                result["reason"]
                    .as_str()
                    .unwrap_or(result["kind"].as_str().unwrap_or("?"))
            ))),
            (Outcome::Failed { reason }, _) => Err(ReadErr::Unavailable(reason.clone())),
        }
    }
}

/// Cut `s` to at most `max` bytes on a character boundary.
fn cut_to(s: &str, max: usize) -> (String, bool) {
    if s.len() <= max {
        return (s.to_owned(), false);
    }
    let mut at = max;
    while !s.is_char_boundary(at) {
        at -= 1;
    }
    (s[..at].to_owned(), true)
}

/// Copy a result's text into `f`, cut to `budget` bytes.
fn put_text(f: &mut Value, r: &Value, budget: usize) {
    let Some(t) = r["text"].as_str() else {
        return;
    };
    let (t, cut) = cut_to(t, budget);
    let was = r["truncated"] == true || r["text_truncated"] == true;
    if let Some(m) = f.as_object_mut() {
        m.remove("truncated");
        m.remove("text_truncated");
    }
    f["text"] = json!(t);
    if cut || was {
        f["text_truncated"] = json!(true);
        f["text_more"] = json!(if cut {
            "the rest: get with a larger max_bytes, or the /text or /page/N view of this file"
        } else {
            "the viewer shows at most the first 1 MiB (for a PDF here, its first pages; /text has all)"
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_and_uris_parse_strictly() {
        let h = "a".repeat(64);
        assert_eq!(
            parse_id(&format!("@view/sha256:{h}")),
            Some((h.clone(), Ask::Info))
        );
        assert_eq!(
            parse_id(&format!("@view/sha256:{h}/page/3")),
            Some((h.clone(), Ask::Page(3)))
        );
        assert_eq!(
            parse_id(&format!("@view/sha256:{h}/text")),
            Some((h.clone(), Ask::Text))
        );
        // FT-650: the blob id as other answers name it, bare or upper-case
        for same in [
            format!("@view/blob:sha256:{h}"),
            format!("@view/flynn://blob/sha256:{h}"),
            format!("@view/{h}"),
            format!("@view/sha256:{}", "A".repeat(64)),
        ] {
            assert_eq!(parse_id(&same), Some((h.clone(), Ask::Info)), "{same}");
        }
        assert_eq!(
            parse_id(&format!("@view/blob:sha256:{h}/page/2")),
            Some((h.clone(), Ask::Page(2)))
        );
        for bad in [
            format!("@view/sha256:{h}/page/0"),
            format!("@view/sha256:{h}/page/x"),
            format!("@view/sha256:{}", "g".repeat(64)),
            format!("@view/sha256:{}", &h[..12]),
            format!("@view/sha256:{h}/other"),
            "@view".into(),
        ] {
            assert_eq!(parse_id(&bad), None, "{bad}");
        }
        assert_eq!(
            parse_page_uri(&page_uri(&h, 2, 640)),
            Some((h.clone(), 2, 640))
        );
        assert_eq!(
            parse_page_uri(&format!("flynn://view/sha256:{h}/page/1")),
            Some((h.clone(), 1, 1024))
        );
        assert_eq!(
            parse_page_uri(&format!("flynn://view/sha256:{h}/page/1?w=3")),
            None
        );
        assert_eq!(
            parse_page_uri(&format!("flynn://view/sha256:{h}/text")),
            None
        );
    }
}
